"""Compare the shipped NVENC reference plan with the Rust Host's actual H.264 SPS."""
import argparse
import ctypes
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


class Plan(ctypes.Structure):
    _fields_ = [(field, ctypes.c_uint32) for field in ("bitrate", "vbv", "refs", "rows", "cols")]
    _fields_.append(("rfi", ctypes.c_bool))


def original(limit):
    lib = ctypes.CDLL(os.environ["PIULINK_REFERENCE_DLL"])
    plan = Plan()
    fn = lib.pl_nv_plan
    fn.argtypes = [ctypes.c_int32] * 5 + [ctypes.c_bool] * 2 + [ctypes.c_int32, ctypes.POINTER(Plan)]
    fn.restype = ctypes.c_bool
    assert fn(0, 8000, 30, 0, limit, True, False, 1, ctypes.byref(plan))
    print(plan.refs)


def candidate(limit):
    log = Path(os.environ["PIULINK_REFERENCE_LOG"]).read_text(encoding="utf8")
    match = re.search(rf"^H264_REFERENCE_LIMIT {limit} max_num_ref_frames (\d+)$", log, re.M)
    assert match
    print(match[1])


def compare():
    parser = argparse.ArgumentParser()
    for name in ("shipping-dll", "rust-anything", "ffmpeg", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    args.output.mkdir(exist_ok=True, parents=True)
    work = Path(tempfile.mkdtemp(prefix="reference-buffers-", dir=args.output)).resolve()
    env = dict(os.environ, PIULINK_REFERENCE_DLL=str(args.shipping_dll.resolve()),
               PIULINK_REFERENCE_LOG=str(work / "hardware.log"), PIULINK_FFMPEG=str(args.ffmpeg.resolve()))
    cargo = os.environ.get("CARGO", "cargo")
    with (work / "hardware.log").open("wb") as log:
        subprocess.run([cargo, "test", "--release", "--locked", "--manifest-path",
                        Path(__file__).resolve().parents[2] / "Cargo.toml",
                        "h264_sequence_respects_announced_reference_limit", "--", "--ignored", "--nocapture"],
                       env=env, cwd=work, stdout=log, check=True)
    rows = [{"name": f"refs-{limit}", "args": [str(limit)]} for limit in (1, 3)]
    (work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
    base = [str(args.rust_anything.resolve()), "app"]
    script = str(Path(__file__).resolve())
    subprocess.run(base + ["record", ".", "--no-traps", "--name", "h264-reference-limit",
                           "--inputs", "inputs.jsonl", "--", sys.executable, script, "original"],
                   cwd=work, env=env, check=True)
    build = subprocess.list2cmdline([sys.executable, script, "candidate"])
    result = subprocess.run(base + ["replay", ".", "--build", build, "--json"],
                            cwd=work, env=env, capture_output=True, check=True)
    (work / "replay.json").write_bytes(result.stdout)
    replay = json.loads(result.stdout)
    assert replay["total"] == replay["passed"] == len(rows) and not replay["skipped"]
    print(work / "replay.json")


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] in ("original", "candidate"):
        (original if sys.argv[1] == "original" else candidate)(int(sys.argv[2]))
    else:
        compare()
