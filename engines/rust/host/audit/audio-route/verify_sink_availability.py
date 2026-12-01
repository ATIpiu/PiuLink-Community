"""Replay Sunshine's pinned Windows sink lookup with 16 distinct active inventories."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
for key in ("source", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument("--" + key, type=Path, required=True)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="active-render-", dir=args.output)).resolve()
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])

def run(*command, **options):
    return subprocess.run(command, cwd=work, env=env, check=True, **options)

pin = "14ffa6fdaa53f7b51512be2b3d24f3939695403c"
source = run("git", "-C", args.source.resolve(), "show", pin + ":src/platform/windows/audio.cpp",
             capture_output=True, encoding="utf-8").stdout
start = source.index("enum class match_field_e {")
end = source.index("\n    }", source.index("return std::nullopt;", source.index("return matched_field_t(", start))) + 6
methods = source[start:end]
start = source.index("bool is_sink_available(")
end = source.index("\n    }", start) + 6
methods += "\n" + source[start:end].replace(" override {", " {")
(work/"original.cpp").write_text((audit/"sink-availability.cpp.in").read_text().replace("@methods@", methods))
rust = (audit.parents[1]/"src/audio_route.rs").read_text()
start = rust.index("fn matched<'a>(")
end = rust.index("\n}", start) + 2
(work/"candidate.rs").write_text((audit/"sink-availability.rs.in").read_text().replace("@matched@", rust[start:end]))
run(args.cxx.resolve(), "-std=c++20", "-static", "original.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "candidate.rs", "-o", "candidate.exe")
cases = [{"name": f"active-mask-{mask}", "args": [str(mask)]} for mask in range(16)]
(work/"inputs.jsonl").write_text("".join(json.dumps(row)+"\n" for row in cases))
for binary in ["original.exe", "candidate.exe"]:
    full = run(work/binary, "15", capture_output=True, text=True).stdout.splitlines()
    assert full == ["1:D1","1:D2","1:D3","1:D4","1:D1","1:D1","1:D3","1:D3","1:D1","0:-","0:-","0:-","steam:D1"]
    assert run(work/binary, "0", capture_output=True, text=True).stdout.splitlines() == ["0:-"]*12 + ["steam:-"]
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--name", "active-render-sinks", "--no-traps", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work/"replay.json").open("w") as output:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
report = json.loads((work/"replay.json").read_text())
assert (report["passed"], report["total"], report["skipped"]) == (16,16,0)
print(work/"replay.json")
