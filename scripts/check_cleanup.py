from base64 import b64encode
from collections import defaultdict
import ctypes
import os
import subprocess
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


def macos_processes():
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
    info = ProcBsdInfo()
    info_size = ctypes.sizeof(info)
    children = defaultdict(list)
    matched = []
    skip = {os.getpid(), os.getppid()}
    for i in range(max(n, 0)):
        pid = pids[i]
        if pid <= 0 or pid in skip:
            continue
        if libc.proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, ctypes.byref(info), info_size) != info_size:
            continue
        if info.pbi_status == SZOMB:
            continue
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
            if parts[idx] in (marker, test_marker):
                matched.append(pid)
                break
            idx += 1
    # Include descendants of matched processes so SIP-restricted children (whose env KERN_PROCARGS2 hides) are cleaned up too.
    seen = set(matched)
    queue = list(matched)
    while queue:
        parent = queue.pop()
        for child in children.get(parent, ()):
            if child not in seen and child not in skip:
                seen.add(child)
                queue.append(child)
    return list(seen)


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


def cleanup_windows():
    # Detached holders retain the test's data directory in their command line.
    script = r"""
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$root = $env:STAMPEDE_CLEANUP_ROOT.Replace('/', '\')
function Stop-TestProcesses {
    $all = @(Get-CimInstance Win32_Process)
    $owned = @{}
    foreach ($p in $all) {
        $stampede = $p.Name -eq 'stampede.exe' -and $p.CommandLine -and
            $p.CommandLine.Replace('/', '\').IndexOf($root + '\', [StringComparison]::OrdinalIgnoreCase) -ge 0
        $fake = $p.ExecutablePath -and $p.ExecutablePath.StartsWith($root + '\fake-bin\', [StringComparison]::OrdinalIgnoreCase)
        if ($stampede -or $fake) {
            $owned[$p.ProcessId] = $p.CreationDate
        }
    }
    $records = Join-Path $root 'agent-pids'
    if (Test-Path -LiteralPath $records) {
        foreach ($file in Get-ChildItem -LiteralPath $records -File -Recurse) {
            foreach ($agentPid in Get-Content -LiteralPath $file.FullName) {
                $p = $all | Where-Object { $_.ProcessId -eq $agentPid }
                if ($p.Name -eq 'python.exe' -and $p.CommandLine -match 'tests[\\/]fake[\\/]' -and
                    $p.CreationDate -le $file.LastWriteTime -and $p.CreationDate -ge $file.CreationTime.AddSeconds(-5)) {
                    $owned[$p.ProcessId] = $p.CreationDate
                }
            }
        }
    }
    do {
        $count = $owned.Count
        foreach ($p in $all) {
            if ($owned.ContainsKey($p.ParentProcessId) -and $p.CreationDate -ge $owned[$p.ParentProcessId]) {
                $owned[$p.ProcessId] = $p.CreationDate
            }
        }
    } while ($count -ne $owned.Count)
    $live = 0
    foreach ($pidToStop in $owned.Keys) {
        $process = Get-Process -Id $pidToStop -ErrorAction SilentlyContinue
        if (!$process) { continue }
        try {
            if ($process.HasExited) { continue }
            $live++
            if ([Math]::Abs(($process.StartTime - $owned[$pidToStop]).TotalSeconds) -lt 1) {
                $process.Kill()
                if (!$process.WaitForExit(2000)) {
                    [Console]::Error.WriteLine("Process $pidToStop ($($process.ProcessName)) has not exited")
                }
            } else {
                [Console]::Error.WriteLine("Process $pidToStop ($($process.ProcessName)) start time differs from CIM: $($process.StartTime) vs $($owned[$pidToStop])")
            }
        } catch {
            if (!$process.HasExited) { throw }
        } finally {
            $process.Dispose()
        }
    }
    return $live
}
# Catch Agents launched between the first snapshot and stopping the server.
$deadline = [DateTime]::UtcNow.AddSeconds(15)
do {
    if ((Stop-TestProcesses) -eq 0) { exit 0 }
    Start-Sleep -Milliseconds 200
} while ([DateTime]::UtcNow -lt $deadline)
throw "Test processes are still running under $root"
"""
    encoded = b64encode(script.encode("utf-16le")).decode("ascii")
    subprocess.run(["powershell.exe", "-NoProfile", "-NonInteractive", "-EncodedCommand", encoded],
                   env={**os.environ, "STAMPEDE_CLEANUP_ROOT": sys.argv[1]}, check=True)


if os.name == "nt":
    cleanup_windows()
    sys.exit(0)

stop(processes(), signal.SIGTERM)
deadline = time.monotonic() + 2
while processes() and time.monotonic() < deadline:
    time.sleep(0.05)
stop(processes(), signal.SIGKILL)
