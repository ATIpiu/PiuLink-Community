"""Replay the shipped reference-range policy, then decode deliberately incomplete GPU streams."""
import argparse
import ctypes as C
import json
from pathlib import Path
import struct
import subprocess
import sys
import tempfile


def original(dll, args):
    first, last, encoded, dpb, fail = map(int, args)
    callback = C.WINFUNCTYPE(C.c_int32, C.c_void_p, C.c_uint64)
    api = C.CDLL(dll).pl_nv_invalidate
    api.restype = C.c_bool
    api.argtypes = [C.c_void_p, callback, C.c_uint64, C.c_uint64, C.c_uint64, C.c_uint32,
                    C.POINTER(C.c_uint64), C.POINTER(C.c_uint64), C.POINTER(C.c_bool)]
    a, b, pending = C.c_uint64(), C.c_uint64(), C.c_bool()
    for attempt in range(3):
        calls = []
        def submit(_, i):
            calls.append(i)
            return int(attempt == 0 and i == fail)
        ok = api(1, callback(submit), first, last, encoded, dpb, C.byref(a), C.byref(b), C.byref(pending))
        print(int(ok), a.value, b.value, int(pending.value), calls)
        pending.value = False


def hardware(work, binary, ffmpeg):
    results = []
    for codec, demuxer in enumerate(("h264", "hevc", "obu")):
        for refs in (1, 0, 4):
            data = subprocess.check_output([binary, str(codec), "8000", "invalidate", str(refs)])
            pos = 0
            units, flags = [], []
            while pos < len(data):
                size, key, recovered = struct.unpack_from("<IBB", data, pos)
                assert size and pos + 6 + size <= len(data)
                units.append(data[pos + 6: pos + 6 + size])
                flags.append((key, recovered))
                pos += 6 + size
            assert len(units) == 22 and flags[0][0] and flags[17][0]
            assert flags[10] in ((1, 0), (0, 1), (1, 1))
            assert refs != 1 or flags[10] == (1, 0)
            def decode(seq):
                stream = subprocess.run([ffmpeg, "-hide_banner", "-loglevel", "error", "-f", demuxer,
                    "-i", "pipe:0", "-fps_mode", "passthrough", "-f", "framehash", "pipe:1"],
                    input=b"".join(seq), capture_output=True, check=True)
                return [line.split(b",")[-1].strip() for line in stream.stdout.splitlines() if line.startswith(b"0,")]
            full, lost = decode(units), decode(units[:8] + units[10:])
            assert len(full) == 22 and len(lost) == 20, (codec, refs, len(full), len(lost))
            assert full[:8] == lost[:8] and full[10:] == lost[8:], (codec, refs, flags[10], "decoder mismatch")
            assert len(set(full)) == len(full), "motion fixture did not change"
            results.append(dict(codec=demuxer, refs=refs, driverConfirmed=bool(flags[10][1]),
                                firstRecoveryIsKey=bool(flags[10][0]), equalRecoveryPictures=12))
    (work / "hardware.json").write_text(json.dumps(results, indent=2))
    print(json.dumps(results))


def verify():
    parser = argparse.ArgumentParser()
    for arg in ("dll", "rustc", "rust-anything", "candidate", "ffmpeg", "output"):
        parser.add_argument("--" + arg, type=Path, required=True)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="reference-loss-", dir=args.output)).resolve()
    here = Path(__file__).resolve()
    subprocess.run([args.rustc.resolve(), "--edition=2021", "-O", here.with_name("invalidate.rs"),
                    "-o", work / "candidate.exe"], check=True)
    cases = [(f, l, 30, dpb, fail) for dpb in (1, 3, 5, 8) for f, l, fail in
             [(30,30,0),(29,30,0),(28,29,0),(26,28,0),(24,30,0),(21,30,0),
              (31,31,0),(29,28,0),(30,31,0),(29,30,29),(28,29,29),(28,30,30)]]
    (work / "inputs.jsonl").write_text("".join(json.dumps(dict(name=f"rfi-{i}",args=list(map(str,c))))+"\n"
                                               for i,c in enumerate(cases)))
    tool = args.rust_anything.resolve()
    subprocess.run([tool,"app","record",".","--name","nvenc-invalidate","--no-traps","--inputs","inputs.jsonl",
                    "--",sys.executable,here,"original",args.dll.resolve()],cwd=work,check=True)
    with (work / "replay.json").open("w") as out:
        subprocess.run([tool,"app","replay",".","--build","./candidate.exe","--json"],cwd=work,check=True,stdout=out)
    replay = json.loads((work / "replay.json").read_text())
    assert replay["total"] == replay["passed"] == len(cases) and not replay["skipped"]
    print(work, flush=True)
    hardware(work, args.candidate.resolve(), args.ffmpeg.resolve())


if __name__ == "__main__":
    if sys.argv[1:2] == ["original"]:
        original(sys.argv[2], sys.argv[3:])
    else:
        verify()
