import ctypes
import msvcrt
import sys

kernel = ctypes.windll.kernel32
kernel.GetStdHandle.restype = ctypes.c_void_p
handle = ctypes.c_void_p(kernel.GetStdHandle(-10))
mode = ctypes.c_ulong()
if not kernel.GetConsoleMode(handle, ctypes.byref(mode)):
    raise ctypes.WinError()
# Read VT mouse reports without line editing or console echo.
if not kernel.SetConsoleMode(handle, (mode.value & ~6) | 0x200):
    raise ctypes.WinError()
sys.stdout.write("\x1b[?1049h\x1b[?1000h\x1b[?1006h")
sys.stdout.flush()
try:
    while True:
        char = msvcrt.getwch()
        print("^[" if char == "\x1b" else char, end="", flush=True)
finally:
    kernel.SetConsoleMode(handle, mode)
