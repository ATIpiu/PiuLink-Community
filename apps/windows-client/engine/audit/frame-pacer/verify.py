"""Record the pinned Windows client's actual queue and pacing decisions."""
import argparse
from itertools import product
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

p = argparse.ArgumentParser()
for arg in ("source", "cxx", "rustc", "rust-anything", "output"):
    p.add_argument("--" + arg, type=Path, required=True)
args = p.parse_args()
audit = Path(__file__).resolve().parent
source = args.source.resolve()
expected = json.loads((audit.parents[1] / "upstream.json").read_text())["upstreamCommit"]
actual = subprocess.check_output(["git", "-C", source, "rev-parse", "HEAD"], text=True).strip()
if actual != expected:
    raise ValueError(f"Expected patched client baseline {expected}, found {actual}")
original = subprocess.check_output(
    ["git", "-C", source, "show", "HEAD:app/streaming/video/ffmpeg-renderers/pacer/pacer.cpp"],
    text=True,
)
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="client-pacer-", dir=args.output)).resolve()
(work / "constants.inc").write_text("\n".join(
    re.findall(r"^#define (?:MAX_QUEUED_FRAMES|TIMER_SLACK_MS) \d+", original, re.M)
))
for first, last, output in (
    ("int frameDropTarget = 1;", "// Catch up", "vsync.inc"),
    ("int frameDropTarget;", "// Catch up", "render.inc"),
    ("SDL_assert(queue.size()", "\n}", "enqueue.inc"),
):
    begin = original.index(first)
    (work / output).write_text(original[begin:original.index(last, begin)])
wait = re.search(r"SDL_max\(timeUntilNextVsyncMillis, TIMER_SLACK_MS\) - TIMER_SLACK_MS", original)
(work / "wait.inc").write_text(wait[0] + "\n")
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])

def run(*cmd, **kwargs):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kwargs)

run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work, audit / "original.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-O", audit / "candidate.rs", "-o", "candidate.exe")
traces = {
    "startup": "=-=+++=+-==+-",
    "overflow-and-drain": "+++++++++---=+++=---++++---",
    "sustained-pressure": "=-" + "++++=-" * 85 + "----=++++=",
    "intermittent-pressure": ("+--=+++==-++++=-+--=" * 16) + "++++",
}
rows = [
    {"name": f"{stream}-{display}-{mode}-{name}", "args": [str(stream), str(display), mode, trace]}
    for stream, display, mode, (name, trace) in product(
        (24, 60, 120), (50, 60, 120, 144), ("vsync", "render", "no-buffer"), traces.items()
    )
]
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "client-pacer", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text())
if result["passed"] != len(rows) or result["total"] != len(rows) or result["skipped"]:
    raise RuntimeError(f"incomplete Windows client pacer replay: {work / 'replay.json'}")
print(f"{len(rows)} matching Windows client pacing traces; {work / 'replay.json'}")
