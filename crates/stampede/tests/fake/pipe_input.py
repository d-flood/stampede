import os
import select

if os.name == 'nt':
    import ctypes
    import msvcrt
    from ctypes import wintypes

    peek = ctypes.WinDLL('kernel32', use_last_error=True).PeekNamedPipe
    peek.argtypes = [wintypes.HANDLE, wintypes.LPVOID, wintypes.DWORD,
                     wintypes.LPDWORD, wintypes.LPDWORD, wintypes.LPDWORD]
    peek.restype = wintypes.BOOL

    def ready(stream):
        available = wintypes.DWORD()
        handle = msvcrt.get_osfhandle(stream if isinstance(stream, int) else stream.fileno())
        return not peek(handle, None, 0, None, ctypes.byref(available), None) or available.value > 0
else:
    def ready(stream):
        return bool(select.select([stream], [], [], 0)[0])
