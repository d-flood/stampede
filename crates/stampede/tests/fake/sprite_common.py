from collections import defaultdict
import ctypes
import json
import os
import signal
import struct
import sys
import time
from pathlib import Path

CTL_KERN = 1
KERN_ARGMAX = 8
KERN_PROCARGS2 = 49
PROC_PIDTBSDINFO = 3
SZOMB = 5


class ProcBsdInfo(ctypes.Structure):
    _fields_ = [
        ("pbi_flags", ctypes.c_uint32),
        ("pbi_status", ctypes.c_uint32),
        ("pbi_xstatus", ctypes.c_uint32),
        ("pbi_pid", ctypes.c_uint32),
        ("pbi_ppid", ctypes.c_uint32),
        ("pbi_uid", ctypes.c_uint32),
        ("pbi_gid", ctypes.c_uint32),
        ("pbi_ruid", ctypes.c_uint32),
        ("pbi_rgid", ctypes.c_uint32),
        ("pbi_svuid", ctypes.c_uint32),
        ("pbi_svgid", ctypes.c_uint32),
        ("rfu_1", ctypes.c_uint32),
        ("pbi_comm", ctypes.c_char * 16),
        ("pbi_name", ctypes.c_char * 32),
        ("pbi_nfiles", ctypes.c_uint32),
        ("pbi_pgid", ctypes.c_uint32),
        ("pbi_pjobc", ctypes.c_uint32),
        ("e_tdev", ctypes.c_uint32),
        ("e_tpgid", ctypes.c_uint32),
        ("pbi_nice", ctypes.c_int32),
        ("pbi_start_tvsec", ctypes.c_uint64),
        ("pbi_start_tvusec", ctypes.c_uint64),
    ]


_MACOS_LIBC = None


def _macos_libc():
    global _MACOS_LIBC
    if _MACOS_LIBC is None:
        libc = ctypes.CDLL(None)
        libc.proc_listallpids.argtypes = [ctypes.c_void_p, ctypes.c_int]
        libc.proc_listallpids.restype = ctypes.c_int
        libc.proc_pidinfo.argtypes = [ctypes.c_int, ctypes.c_int, ctypes.c_uint64, ctypes.c_void_p, ctypes.c_int]
        libc.proc_pidinfo.restype = ctypes.c_int
        libc.sysctl.argtypes = [
            ctypes.POINTER(ctypes.c_int), ctypes.c_uint,
            ctypes.c_void_p, ctypes.POINTER(ctypes.c_size_t),
            ctypes.c_void_p, ctypes.c_size_t,
        ]
        libc.sysctl.restype = ctypes.c_int
        _MACOS_LIBC = libc
    return _MACOS_LIBC


def _macos_bsdinfo(pid):
    libc = _macos_libc()
    info = ProcBsdInfo()
    if libc.proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, ctypes.byref(info), ctypes.sizeof(info)) != ctypes.sizeof(info):
        return None
    return info


def fail(message):
    print(message, file=sys.stderr)
    sys.exit(1)


def root():
    return Path(os.environ.get('STAMPEDE_TEST_ROOT') or os.environ['STAMPEDE_E2E_ROOT'])


def reach(address):
    """The Sprites of the organization `address` names, and the one it enters, if any."""
    user, _, host = address.partition('@')
    name, _, organization = user.rpartition('--default--')
    approved = root() / 'sprite.json'
    if host != 'sprites.dev' or not approved.exists() or json.loads(approved.read_text())['organization'] != organization:
        print('Connection to sprites.dev closed by remote host.', file=sys.stderr)
        sys.exit(255)
    if name and Path(name).name != name:
        fail(f'Invalid Sprite name: {name}')
    sprites = root() / 'sprites'
    sprites.mkdir(exist_ok=True)
    return sprites, name or None


def environment(home):
    return dict(os.environ, HOME=str(home), CODEX_HOME=str(home / '.codex'), STAMPEDE_FAKE_SPRITE=str(home))


def state_and_started(pid):
    if Path('/proc').is_dir():
        try:
            fields = Path(f'/proc/{pid}/stat').read_text().rsplit(') ', 1)[1].split()
            return fields[0], fields[19]
        except FileNotFoundError:
            return None, None
    info = _macos_bsdinfo(pid)
    if info is None:
        return None, None
    state = 'Z' if info.pbi_status == SZOMB else 'R'
    return state, f'{info.pbi_start_tvsec}.{info.pbi_start_tvusec:06d}'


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
    libc = _macos_libc()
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
    children = defaultdict(list)
    stamps = {}
    matched = []
    for i in range(max(n, 0)):
        pid = pids[i]
        if pid <= 0:
            continue
        info = _macos_bsdinfo(pid)
        if info is None or info.pbi_status == SZOMB:
            continue
        stamp = f'{info.pbi_start_tvsec}.{info.pbi_start_tvusec:06d}'
        stamps[pid] = stamp
        children[info.pbi_ppid].append(pid)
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
                matched.append(pid)
                break
            idx += 1
    seen = set(matched)
    queue = list(matched)
    while queue:
        parent = queue.pop()
        for child in children.get(parent, ()):
            if child not in seen:
                seen.add(child)
                queue.append(child)
    return [(pid, stamps[pid]) for pid in seen if pid in stamps]


def stop_descendants(home):
    marker = b'STAMPEDE_FAKE_SPRITE=' + os.fsencode(home)
    if not Path('/proc').is_dir():
        for pid, stamp in macos_descendants(marker):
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


def inject(verb):
    """The failure a test asks `verb` for."""
    failure = root() / 'sprite-fail'
    if failure.exists():
        wanted, message = failure.read_text().splitlines()
        if wanted == verb:
            return message
