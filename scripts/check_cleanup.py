import ctypes
import os
from pathlib import Path
import signal
import struct
import sys
import time


root = sys.argv[1].encode()
marker = b"STAMPEDE_E2E_ROOT=" + root
test_marker = b"STAMPEDE_TEST_ROOT=" + root
CTL_KERN = 1
KERN_ARGMAX = 8
KERN_PROCARGS2 = 49


def macos_processes():
    libc = ctypes.CDLL(None)
    libc.proc_listallpids.argtypes = [ctypes.c_void_p, ctypes.c_int]
    libc.proc_listallpids.restype = ctypes.c_int
    libc.sysctl.argtypes = [
        ctypes.POINTER(ctypes.c_int), ctypes.c_uint,
        ctypes.c_void_p, ctypes.POINTER(ctypes.c_size_t),
        ctypes.c_void_p, ctypes.c_size_t,
    ]
    libc.sysctl.restype = ctypes.c_int
    argmax = ctypes.c_int(0)
    size = ctypes.c_size_t(ctypes.sizeof(argmax))
    if libc.sysctl((ctypes.c_int * 2)(CTL_KERN, KERN_ARGMAX), 2, ctypes.byref(argmax), ctypes.byref(size), None, 0) != 0 or argmax.value <= 0:
        return []
    count = libc.proc_listallpids(None, 0)
    if count <= 0:
        return []
    pids = (ctypes.c_int * (count + 32))()
    n = libc.proc_listallpids(pids, ctypes.sizeof(pids))
    buf = ctypes.create_string_buffer(argmax.value)
    found = []
    skip = (os.getpid(), os.getppid())
    for i in range(max(n, 0)):
        pid = pids[i]
        if pid <= 0 or pid in skip:
            continue
        size = ctypes.c_size_t(argmax.value)
        if libc.sysctl((ctypes.c_int * 3)(CTL_KERN, KERN_PROCARGS2, pid), 3, buf, ctypes.byref(size), None, 0) != 0 or size.value < 4:
            continue
        raw = buf.raw[:size.value]
        argc = max(struct.unpack_from('=i', raw, 0)[0], 0)
        parts = raw[4:].split(b'\0')
        idx = 1
        while idx < len(parts) and not parts[idx]:
            idx += 1
        idx += argc
        while idx < len(parts) and parts[idx]:
            if parts[idx] in (marker, test_marker):
                found.append(pid)
                break
            idx += 1
    return found


def processes():
    if not Path('/proc').is_dir():
        return macos_processes()
    found = []
    for entry in Path('/proc').iterdir():
        if not entry.name.isdigit() or int(entry.name) in (os.getpid(), os.getppid()):
            continue
        try:
            environment = (entry / 'environ').read_bytes().split(b'\0')
            if marker in environment or test_marker in environment:
                found.append(int(entry.name))
        except (FileNotFoundError, PermissionError, ProcessLookupError):
            pass
    return found


def stop(pids, sig):
    for pid in pids:
        try:
            os.kill(pid, sig)
        except ProcessLookupError:
            pass


stop(processes(), signal.SIGTERM)
deadline = time.monotonic() + 2
while processes() and time.monotonic() < deadline:
    time.sleep(0.05)
stop(processes(), signal.SIGKILL)
