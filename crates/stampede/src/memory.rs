use std::{alloc::{GlobalAlloc, Layout, System}, ptr, sync::atomic::{AtomicUsize, Ordering}};

use monty_types::{BASELINE_MEMORY, LIVE_MEMORY};
use tokio::{sync::watch, time::Instant};

/// Caps the heap of a child process that called `cap`; elsewhere it stays zero and each allocation costs one relaxed load.
static BUDGET: AtomicUsize = AtomicUsize::new(0);
/// More than a child holds before it calls `cap`, since freeing that later must not take the count below zero.
const UNCOUNTED: usize = 64 * 1024 * 1024;

#[global_allocator]
static ALLOCATOR: Budgeted = Budgeted;

struct Budgeted;

/// Refuses this process any more than `heap` bytes from now on, which ends it unless it handles that. Call it before starting threads.
pub(crate) fn cap(heap: usize) {
    // Counts in Monty's own statics, which its softer limit reads.
    LIVE_MEMORY.store(UNCOUNTED, Ordering::Relaxed);
    BASELINE_MEMORY.store(UNCOUNTED, Ordering::Relaxed);
    BUDGET.store(UNCOUNTED + heap, Ordering::Relaxed);
}

fn admit(size: usize) -> bool {
    let budget = BUDGET.load(Ordering::Relaxed);
    if budget == 0 || LIVE_MEMORY.fetch_add(size, Ordering::Relaxed).saturating_add(size) <= budget { return true; }
    LIVE_MEMORY.fetch_sub(size, Ordering::Relaxed);
    false
}

fn release(size: usize) {
    if BUDGET.load(Ordering::Relaxed) != 0 { LIVE_MEMORY.fetch_sub(size, Ordering::Relaxed); }
}

unsafe impl GlobalAlloc for Budgeted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if admit(layout.size()) { unsafe { System.alloc(layout) } } else { ptr::null_mut() }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if admit(layout.size()) { unsafe { System.alloc_zeroed(layout) } } else { ptr::null_mut() }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        release(layout.size());
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if !admit(new_size) { return ptr::null_mut(); }
        let moved = unsafe { System.realloc(ptr, layout, new_size) };
        release(if moved.is_null() { new_size } else { layout.size() });
        moved
    }
}

/// Cap glibc malloc arenas and disable dynamic mmap threshold escalation so multi-threaded bursts
/// don't pin dozens of fragmented 64 MiB arenas. Must run early in `main` before spawning threads.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn configure() {
    const M_TRIM_THRESHOLD: std::ffi::c_int = -1;
    const M_MMAP_THRESHOLD: std::ffi::c_int = -3;
    const M_ARENA_MAX: std::ffi::c_int = -8;
    unsafe extern "C" {
        fn mallopt(param: std::ffi::c_int, value: std::ffi::c_int) -> std::ffi::c_int;
    }
    unsafe {
        mallopt(M_ARENA_MAX, 2);
        mallopt(M_MMAP_THRESHOLD, 64 * 1024);
        mallopt(M_TRIM_THRESHOLD, 64 * 1024);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn configure() {}

#[cfg(not(target_os = "linux"))]
pub(crate) fn trim_periodically(_: watch::Receiver<usize>, _: watch::Receiver<bool>, _: watch::Receiver<Option<Instant>>) {}

#[cfg(target_os = "linux")]
pub(crate) fn trim_periodically(
    devices: watch::Receiver<usize>,
    busy: watch::Receiver<bool>,
    printed: watch::Receiver<Option<Instant>>,
) {
    use std::{sync::mpsc::{self, RecvTimeoutError}, time::Duration};

    const TRIM_EVERY: Duration = Duration::from_secs(30);
    // Let the runtime retire its idle blocking threads before trimming.
    const SETTLE: Duration = Duration::from_secs(6);
    let (wake, events) = mpsc::sync_channel(1);
    let mut clients = devices.clone();
    let mut working = busy.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                Ok(()) = clients.changed() => {}
                Ok(()) = working.changed() => {}
                else => return,
            }
            if *clients.borrow() == 0 && !*working.borrow() {
                let _ = wake.try_send(());
            }
        }
    });

    // Returning through the async scheduler would fault its code straight back in.
    let _ = std::thread::Builder::new().name("memory".into()).spawn(move || {
        let mut delay = SETTLE;
        loop {
            match events.recv_timeout(delay) {
                Ok(()) => delay = SETTLE,
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {
                    delay = TRIM_EVERY;
                    trim();
                    if *devices.borrow() == 0 && !*busy.borrow()
                        && printed.borrow().is_none_or(|at| at.elapsed() > crate::holder::PRINTED_EVERY) {
                        release_image();
                    }
                }
            }
        }
    });
}

#[cfg(target_os = "linux")]
fn release_image() {
    use nix::libc;

    unsafe extern "C" fn visit(info: *mut libc::dl_phdr_info, _: usize, _: *mut libc::c_void) -> libc::c_int {
        // The loader supplies the live image and its program headers for this callback.
        let info = unsafe { &*info };
        if info.dlpi_phdr as usize != unsafe { libc::getauxval(libc::AT_PHDR) } as usize { return 0; }
        let headers = unsafe { std::slice::from_raw_parts(info.dlpi_phdr, info.dlpi_phnum as usize) };
        let page = unsafe { libc::getauxval(libc::AT_PAGESZ) } as usize;
        if page == 0 { return 1; }
        for header in headers {
            // Writable segments can hold relocations even after the loader makes them read-only.
            if header.p_type != libc::PT_LOAD || header.p_flags & libc::PF_W != 0 { continue; }
            let base = info.dlpi_addr as usize + header.p_vaddr as usize;
            let start = base.next_multiple_of(page);
            let end = (base + header.p_filesz as usize) / page * page;
            if start < end {
                // Only discard whole immutable file-backed pages. Linux faults them back on access.
                unsafe { libc::madvise(start as *mut libc::c_void, end - start, libc::MADV_DONTNEED); }
            }
        }
        1
    }

    unsafe { libc::dl_iterate_phdr(Some(visit), std::ptr::null_mut()); }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn trim() {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }
    unsafe { malloc_trim(0) };
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn trim() {}
