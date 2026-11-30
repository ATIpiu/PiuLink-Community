"""Record the unmodified Sunshine color functions and replay the production Rust port."""
import argparse
import itertools
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

parser = argparse.ArgumentParser()
for arg in ("source", "ffmpeg-include", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument("--" + arg, type=Path, required=True)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="color-", dir=args.output)).resolve()
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])

for name in ("video_colorspace.cpp", "video_colorspace.h"):
    shutil.copy2(args.source / "src" / name, work / name)
# Only these two config values and the text of error diagnostics are observable
# at this boundary. Keep the actual Sunshine functions and FFmpeg enum headers.
(work / "video.h").write_text("namespace video { struct config_t { int encoderCscMode, dynamicRange; }; }\n")
(work / "logging.h").write_text(
    '#include <cassert>\n#include <iostream>\n'
    'struct log_line { ~log_line() { std::cerr << "\\n"; } };\n'
    '#define BOOST_LOG(level) (log_line{}, std::cerr)\n'
)

def run(*command, **kwargs):
    return subprocess.run(command, env=env, cwd=work, check=True, **kwargs)

run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work, "-I", args.ffmpeg_include.resolve(),
    audit / "original.cpp", work / "video_colorspace.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-O", audit / "candidate.rs", "-o", "candidate.exe")
cases = [
    {"name": f"csc{c}-dynamic{d}-display{h}", "args": list(map(str, (c, d, h)))}
    for c, d, h in itertools.product(range(-2, 10), (-1, 0, 1, 2), (0, 1))
]
inputs = work / "inputs.jsonl"
inputs.write_text("".join(json.dumps(case) + "\n" for case in cases))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "colorspace",
    "--inputs", inputs, "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text(encoding="utf-8"))
if result["passed"] != len(cases) or result["total"] != len(cases) or result["skipped"]:
    raise RuntimeError("incomplete colorspace replay")
print(work / "replay.json")
