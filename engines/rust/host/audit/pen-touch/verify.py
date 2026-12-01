"""Replay Sunshine's Windows pointer transitions and polar pen conversion."""
import argparse
import itertools
import json
import os
from pathlib import Path
import subprocess
import tempfile

parser = argparse.ArgumentParser()
for option in ("source", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument(f"--{option}", type=Path, required=True)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="pen-touch-", dir=args.output)).resolve()
revision = "14ffa6fdaa53f7b51512be2b3d24f3939695403c"
source = subprocess.check_output(
    ["git", "-C", args.source, "show", f"{revision}:src/platform/windows/input.cpp"], encoding="utf-8"
)
start = source.index("  bool inject_synthetic_pointer_input(")
end = source.index("\n  }", start) + len("\n  }")
(work / "retry.inc").write_text(source[start:end])
start = source.index("  void populate_common_pointer_info(")
end = source.index("\n  // Active pointer interactions", start)
(work / "pointer.inc").write_text(source[start:end])
start = source.index("    if (pen.tilt != LI_TILT_UNKNOWN")
end = source.index("    if (!inject_synthetic_pointer_input", start)
(work / "tilt.inc").write_text(source[start:end])
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])

def run(*cmd, **kwargs):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kwargs)

run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work, audit / "original.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-A", "dead_code", "-O", audit / "candidate.rs", "-o", "candidate.exe")
rows = [
    {"name": "edges-" + tape, "args": ["events", tape]}
    for tape in ("132", "06", "0006", "00133320", "135332", "134", "04", "137", "007", "1340132", "132015334")
]
rows.extend(
    {"name": f"tilt-{tilt}-{rotation}", "args": ["tilt", str(tilt), str(rotation)]}
    for tilt, rotation in itertools.product((0, 1, 5, 30, 35, 45, 60, 75, 89, 90), (0, 1, 15, 45, 89, 90, 105, 135, 180, 225, 270, 315, 359))
)
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "pen-touch", "--inputs", "inputs.jsonl", "--", str(work / "original.exe"))
with (work / "replay.json").open("w", encoding="utf-8") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text())
if result["passed"] != len(rows) or result["total"] != len(rows) or result["skipped"]:
    raise RuntimeError(f"incomplete pen/touch replay: {work / 'replay.json'}")
print(f"{len(rows)} pointer transitions and tilt cases; {work / 'replay.json'}")

# Isolate the original retry routine using only scripted injection results and desktop IDs.
# The original desktop is 'a'; the resulting triplet is success, calls, synchronizations.
retry_results = {}
for injections, desktops, expected in (
    ("1", "", "1 1 0"),
    ("0", "a", "0 1 1"),
    ("01", "b", "1 2 1"),
    ("00", "bb", "0 2 2"),
    ("001", "bc", "1 3 2"),
):
    observed = run(work / "original.exe", "retry", injections, desktops, text=True, capture_output=True).stdout.strip()
    assert observed == expected, (injections, desktops, observed, expected)
    retry_results[f"{injections}:{desktops}"] = observed
(work / "native-retry.json").write_text(json.dumps(retry_results, indent=2))
print("Five pinned Windows injection retry traces; API calls are simulated.")
