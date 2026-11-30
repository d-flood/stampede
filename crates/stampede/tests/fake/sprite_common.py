import ctypes
import json
import os
import signal
import struct
import subprocess
import sys
import time
from pathlib import Path

CTL_KERN = 1
KERN_ARGMAX = 8
KERN_PROCARGS2 = 49


def fail(message):
    print(message, file=sys.stderr)
    sys.exit(1)


def root():
    return Path(os.environ.get('STAMPEDE_TEST_ROOT') or os.environ['STAMPEDE_E2E_ROOT'])


def option(args, name, default=None):
    return args[args.index(name) + 1] if name in args else default


def environment(home, values=''):
    env = dict(os.environ, HOME=str(home), CODEX_HOME=str(home / '.codex'), STAMPEDE_FAKE_SPRITE=str(home),
               STAMPEDE_SPRITE_API=str(home / '.sprite/api.sock'))
    if values:
        env.update(pair.split('=', 1) for pair in values.split(','))
    return env


def state_and_started(pid):
    if Path('/proc').is_dir():
        try:
            fields = Path(f'/proc/{pid}/stat').read_text().rsplit(') ', 1)[1].split()
            return fields[0], fields[19]
        except FileNotFoundError:
            return None, None
    out = subprocess.run(['ps', '-o', 'state=,lstart=', '-p', str(pid)], capture_output=True, text=True)
    if out.returncode != 0 or not out.stdout.strip():
        return None, None
    parts = out.stdout.strip().split(None, 1)
    return (parts[0], parts[1]) if len(parts) == 2 else (None, None)


def started(pid):
    return state_and_started(pid)[1]


def stop(record, group=False):
    pid = record['pid']
    if record['started'] is not None and started(pid) == record['started']:
        try:
            (os.killpg if group else os.kill)(pid, signal.SIGKILL)
        except ProcessLookupError:
            return
        deadline = time.monotonic() + 2
        while time.monotonic() < deadline:
            state, stamp = state_and_started(pid)
            if state is None or state.startswith('Z') or stamp != record['started']:
                break
            time.sleep(0.01)


def macos_descendants(marker):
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
    for i in range(max(n, 0)):
        pid = pids[i]
        if pid <= 0:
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
            if parts[idx] == marker:
                found.append(pid)
                break
            idx += 1
    return found


def stop_descendants(home):
    marker = b'STAMPEDE_FAKE_SPRITE=' + os.fsencode(home)
    if not Path('/proc').is_dir():
        for pid in macos_descendants(marker):
            stamp = started(pid)
            if stamp is not None:
                stop({'pid': pid, 'started': stamp})
        return
    for entry in Path('/proc').iterdir():
        if not entry.name.isdigit():
            continue
        pid = int(entry.name)
        try:
            stamp = started(pid)
            if marker in (entry / 'environ').read_bytes().split(b'\0'):
                stop({'pid': pid, 'started': stamp})
        except (FileNotFoundError, PermissionError, ProcessLookupError):
            pass


def inject(root, *verbs):
    failure = root / 'sprite-fail'
    if failure.exists():
        lines = failure.read_text().splitlines()
        if lines[0] in verbs:
            fail(lines[1])
