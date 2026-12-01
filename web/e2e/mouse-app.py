import ctypes
from ctypes import wintypes
import sys


class MouseEvent(ctypes.Structure):
    _fields_ = [
        ("x", ctypes.c_short), ("y", ctypes.c_short),
        ("buttons", wintypes.DWORD), ("keys", wintypes.DWORD), ("flags", wintypes.DWORD),
    ]


class KeyEvent(ctypes.Structure):
    _fields_ = [
        ("down", wintypes.BOOL), ("repeat", wintypes.WORD), ("key", wintypes.WORD),
        ("scan", wintypes.WORD), ("char", wintypes.WCHAR), ("state", wintypes.DWORD),
    ]


class Event(ctypes.Union):
    _fields_ = [("mouse", MouseEvent), ("key", KeyEvent)]


class InputRecord(ctypes.Structure):
    _fields_ = [("kind", wintypes.WORD), ("event", Event)]


kernel = ctypes.windll.kernel32
kernel.GetStdHandle.restype = ctypes.c_void_p
handle = ctypes.c_void_p(kernel.GetStdHandle(-10))
mode = wintypes.DWORD()
if not kernel.GetConsoleMode(handle, ctypes.byref(mode)):
    raise ctypes.WinError()
# Ask ConPTY for native mouse events, with line editing and Quick Edit disabled.
if not kernel.SetConsoleMode(handle, (mode.value & ~0x246) | 0x90):
    raise ctypes.WinError()
sys.stdout.write("\x1b[?1049h\x1b[?1000h\x1b[?1006h")
sys.stdout.flush()
record = InputRecord()
read = wintypes.DWORD()
try:
    while kernel.ReadConsoleInputW(handle, ctypes.byref(record), 1, ctypes.byref(read)):
        if record.kind == 2 and record.event.mouse.flags == 4:
            mouse = record.event.mouse
            wheel_up = ctypes.c_short(mouse.buttons >> 16).value > 0
            print(f"^[[<{64 if wheel_up else 65};{mouse.x + 1};{mouse.y + 1}M", flush=True)
        elif record.kind == 1 and record.event.key.down and record.event.key.key == 0x26:
            print("^[[A", flush=True)
finally:
    kernel.SetConsoleMode(handle, mode)
