"""Reject test firmware that depends on files outside the desktop bundle."""
import ctypes
import os
from pathlib import Path
import subprocess
import sys


def inspect_firmware(path: Path, architecture: str):
    """Run only in a child process: a malformed native library can abort."""
    path = path.resolve(strict=True)
    firmware = ctypes.CDLL(str(path))
    version = firmware.krunfw_get_version
    version.argtypes = []
    version.restype = ctypes.c_int
    if version() != 5:
        raise ValueError('Firmware must implement the bundled runtime\'s ABI 5.')
    kernel = firmware.krunfw_get_kernel
    kernel.argtypes = [ctypes.POINTER(ctypes.c_uint64),
                       ctypes.POINTER(ctypes.c_uint64), ctypes.POINTER(ctypes.c_size_t)]
    kernel.restype = ctypes.c_void_p
    load, entry, size = ctypes.c_uint64(), ctypes.c_uint64(), ctypes.c_size_t()
    address = kernel(ctypes.byref(load), ctypes.byref(entry), ctypes.byref(size))
    # dyld's ASLR slide preserves host page alignment (16 KiB on Apple
    # Silicon), not the generator's 64 KiB section alignment in the file.
    if not address or address % os.sysconf('SC_PAGE_SIZE') or not 65536 <= size.value <= 1024 ** 3:
        raise ValueError('Firmware returned an invalid kernel size or alignment.')

    class DlInfo(ctypes.Structure):
        _fields_ = [('filename', ctypes.c_char_p), ('base', ctypes.c_void_p),
                    ('symbol', ctypes.c_char_p), ('symbol_address', ctypes.c_void_p)]

    dladdr = ctypes.CDLL(None).dladdr
    dladdr.argtypes = [ctypes.c_void_p, ctypes.POINTER(DlInfo)]
    dladdr.restype = ctypes.c_int
    for pointer in (address, address + size.value - 1):
        info = DlInfo()
        if (not dladdr(pointer, ctypes.byref(info)) or not info.filename or
                not os.path.samefile(os.fsdecode(info.filename), path)):
            raise ValueError('Kernel must be embedded in its firmware library, not loaded from a test-machine file.')
    if architecture == 'arm64':
        if (ctypes.string_at(address + 56, 4) != b'ARM\x64' or
                load.value != 0x80000000 or entry.value != 0x80000000):
            raise ValueError('Firmware does not contain the expected ARM64 kernel image.')


def validate_firmware(runtime: Path, architecture: str):
    """Bound native inspection independently of packaging and user workloads."""
    environment = {key: value for key, value in os.environ.items()
                   if not key.startswith(('SMOL', 'DYLD_'))}
    try:
        result = subprocess.run(
            [sys.executable, str(Path(__file__).resolve()),
             str(runtime / 'lib/libkrunfw.5.dylib'), architecture],
            env=environment, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE, timeout=15, check=False, text=True)
    except (OSError, subprocess.TimeoutExpired) as error:
        raise ValueError('Cannot verify embedded runtime firmware.') from error
    if result.returncode:
        raise ValueError('Runtime firmware is not distributable: ' + result.stderr[-2048:])


if __name__ == '__main__':
    inspect_firmware(Path(sys.argv[1]), sys.argv[2])
