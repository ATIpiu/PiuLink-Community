"""Replay decisions from the pinned Windows Qt decoder against the Rust state."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
for field in ("source", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument("--" + field, type=Path, required=True)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
engine = audit.parents[1]
source = args.source.resolve()
pin = json.loads((engine / "upstream.json").read_text())["upstreamCommit"]
actual = subprocess.check_output(["git", "-C", source, "rev-parse", "HEAD"], text=True).strip()
if actual != pin:
    raise ValueError(f"Expected Qt source {pin}, found {actual}")

original = subprocess.check_output(
    ["git", "-C", source, "show", f"{pin}:app/streaming/video/ffmpeg.cpp"], text=True,
)
resize_patch = (engine / "patches/0007-live-decoder-size.patch").read_text()
resize_source = "\n".join(line[1:] for line in resize_patch.splitlines() if line.startswith("+") and not line.startswith("+++"))
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="client-decoder-", dir=args.output)).resolve()


def extract(name, code, first, last):
    start = code.index(first)
    end = code.index(last, start)
    (work / f"{name}.inc").write_text(code[start:end] + "\n")


extract("observe", original, "    if (m_FramesIn == 0", "    // Flip stats windows")
extract("submit", original, "    m_FrameInfoQueue.enqueue(*du);", "    return DR_OK;")
extract("clear", original, "    m_FramesIn = m_FramesOut = 0;", "    delete m_Pacer;")
extract("resize", resize_source, "    if (width < 1", "    SDL_Event event")
extract("threshold", original, "#define FAILED_DECODES_RESET_THRESHOLD", "\n")
for name, pattern in (
    ("pending", r"if \((m_FramesIn != m_FramesOut)\)"),
    ("failure", r"if \((\+\+m_ConsecutiveFailedDecodes == FAILED_DECODES_RESET_THRESHOLD)\)"),
    ("frame_out", r"(m_FramesOut\+\+;)"),
    ("decode_success", r"(m_ConsecutiveFailedDecodes = 0;)"),
    ("dequeue", r"(DECODE_UNIT du = m_FrameInfoQueue\.dequeue\(\);)"),
):
    (work / f"{name}.inc").write_text(re.search(pattern, original).group(1) + "\n")
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])


def run(*command, **kwargs):
    return subprocess.run(command, cwd=work, env=env, check=True, **kwargs)


run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work, audit / "original.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-O", audit / "candidate.rs", "-o", "candidate.exe")
traces = {
    "startup": "p a 2 9 2 1 p i 3 10100000111 4 1 p d p a 4 10100000130 20 1 d p",
    "first-idr-fails": "i 11 101 0 0 f p a 12 102 16 1 p i 13 103 32 1 p d f p",
    "clear-and-reinitialize": "i 1 51 3 1 a 2 52 20 1 p c p a 3 53 38 1 i 4 54 55 1 p d p",
    "consecutive-failures": "i 1 5 12 1 p " + "f " * 21 + "p d p " + "f " * 21,
    "nonconsecutive-failures": "i 1 25 3 1 a 4 58 35 1 " + "f " * 19 + "d p " + "f " * 19 + "d p f",
}
for size in ((1280, 720), (1920, 1080), (3840, 2160), (8192, 8192), (2560, 1440)):
    dimensions = ((0, 720), (1280, -1), (8193, 1080), (4096, 8193), (1, 1), (8192, 8192), size, (1920, 1080))
    traces[f"resize-{size[0]}-{size[1]}"] = f"s {size[0]} {size[1]} " + " ".join(
        f"r {width} {height} {hardware}" for width, height in dimensions for hardware in (0, 1)
    )
for backlog in (1, 2, 4, 8, 32):
    for gap in (0, 1, 2, 13):
        trace = ["i 1 41 2 1", "d"]
        for slot in range(backlog):
            number = 1 + (slot + 1) * (gap + 1)
            trace += [f"a {number} {1_000_000 + slot * 18} {16 + slot * 17} 1", "p"]
        trace += ["d p"] * backlog
        traces[f"backlog-{backlog}-gap-{gap}"] = " ".join(trace)

(work / "inputs.jsonl").write_text("".join(
    json.dumps({"name": name, "args": [trace]}) + "\n" for name, trace in traces.items()
))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "windows-client-decoder", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text())
if result["passed"] != len(traces) or result["total"] != len(traces) or result["skipped"]:
    raise RuntimeError(f"Incomplete decoder replay: {work / 'replay.json'}")
print(f"{len(traces)} matching Windows decoder traces; {work / 'replay.json'}")
