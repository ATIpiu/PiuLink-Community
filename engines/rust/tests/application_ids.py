"""Compare the Windows Rust sender DLL's GameStream IDs with zlib CRC-32."""
import argparse
import ctypes
from pathlib import Path
import random
import zlib


def signed_id(data):
    crc = ctypes.c_int32(zlib.crc32(data)).value
    return ctypes.c_int32(abs(crc)).value


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dll", type=Path)
    args = parser.parse_args()
    function = ctypes.CDLL(str(args.dll.resolve())).pl_application_ids
    pair = ctypes.c_int32 * 2
    function.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_int32, ctypes.POINTER(pair)]
    function.restype = None
    rng = random.Random(267)
    inputs = [b"", b"Desktop", "共享桌面".encode(), b"app" + b"8" * 64, bytes(range(256)), bytes(8192)]
    inputs.extend(rng.randbytes(rng.randrange(230)) for _ in range(768))
    comparisons = 0
    for data in inputs:
        for index in (0, 1, 2, 9, 10, 99, 100, 2147483647):
            out = pair()
            function(data, len(data), index, ctypes.byref(out))
            expected = [signed_id(data), signed_id(data + str(index).encode())]
            if list(out) != expected:
                raise AssertionError((data, index, list(out), expected))
            comparisons += 1
    print(f"{comparisons} application ID comparisons passed")


if __name__ == "__main__":
    main()
