use tokio::{sync::watch, time::Instant};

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
