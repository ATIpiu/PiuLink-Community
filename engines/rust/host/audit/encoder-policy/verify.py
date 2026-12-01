"""Replay the original Windows encoder selection with supplied probe outcomes."""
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
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="encoder-policy-", dir=args.output)).resolve()
video = (args.source / "src/video.cpp").read_text(encoding="utf-8")
first = video.index("static const std::vector<encoder_t *> encoders")
last = video.index("  };", first)
order = re.findall(r"^\s*&([a-z_]+),?\s*$", video[first:last], re.M)
order = [name for name in order if name in ("nvenc", "quicksync", "amdvce", "mediafoundation", "software")]
(work / "windows_order.inc").write_text("\n".join(
    f'for (auto &encoder : encoders) if (encoder.name == "{name}") encoder_list.push_back(&encoder);'
    for name in order
))
first = video.index("auto adjust_encoder_constraints =")
last = video.index("      const auto output_name", first)
(work / "selection.inc").write_text(video[first:video.rindex("    if (chosen_encoder == nullptr)", first, last)])
first = video.index("    if (active_hevc_mode == 0) {", last)
(work / "active_modes.inc").write_text(video[first:video.index("    return 0;", first)])
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])

def run(*cmd, **kwargs):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kwargs)

run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work, audit / "original.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-A", "dead_code", "-O", audit / "candidate.rs", "-o", "candidate.exe")
profiles = [
    ("none", "011" * 5),
    ("nvenc-first", "133" "133" "132" "121" "131"),
    ("qsv-first", "011" "132" "133" "121" "131"),
    ("available-explicit", "111" "121" "133" "132" "131"),
    ("mf-only", "011" "011" "011" "122" "011"),
    ("software-only", "011" "011" "011" "011" "131"),
    ("sdr-and-hdr-split", "113" "131" "112" "121" "131"),
]
rows = [
    {"name": f"{profile}-{name}-hevc{hevc}-av1{av1}", "args": [name, str(hevc), str(av1), probes]}
    for (profile, probes), name, hevc, av1 in product(profiles, ["auto", *order], range(4), range(4))
]
assert len(order) == 5
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "encoder-policy", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text())
if result["passed"] != len(rows) or result["total"] != len(rows) or result["skipped"]:
    raise RuntimeError(f"incomplete encoder policy replay: {work / 'replay.json'}")
print(f"{len(rows)} encoder selection cases; {work / 'replay.json'}")
