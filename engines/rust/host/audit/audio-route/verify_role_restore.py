"""Compare independent Windows endpoint role writes with the pinned Sunshine set_sink."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

parser = argparse.ArgumentParser()
for key in ("source", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument("--" + key, type=Path, required=True)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="wasapi-role-restore-", dir=args.output)).resolve()
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])

def run(*cmd, **kwargs):
    return subprocess.run(cmd, check=True, cwd=work, env=env, **kwargs)

pin = "14ffa6fdaa53f7b51512be2b3d24f3939695403c"
original = run("git", "-C", args.source.resolve(), "show", pin + ":src/platform/windows/audio.cpp",
               capture_output=True, encoding="utf-8").stdout
start = original.index("int set_sink(const std::string &sink) override")
end = original.index("\n    }", original.index("return failure;", start)) + 6
method = original[start:end].replace(" override {", " {", 1)
(work/"original.cpp").write_text((audit/"role-restore.cpp.in").read_text().replace("@set_sink@", method))
rust = (audit.parents[1]/"src/audio_route.rs").read_text()
start = rust.index("fn restore_roles(")
end = rust.index("\n}\n", start) + 2
(work/"candidate.rs").write_text((audit/"role-restore.rs.in").read_text().replace("@restore_roles@", rust[start:end]))
run(args.cxx.resolve(), "-std=c++20", "-static", "original.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "candidate.rs", "-o", "candidate.exe")
cases = [{"name":f"role-errors-{i}", "args":[str(i)]} for i in range(64)]
(work/"inputs.jsonl").write_text("".join(json.dumps(c)+"\n" for c in cases))
for exe in ["original", "candidate"]:
    assert run(work/(exe+".exe"), "0", capture_output=True, text=True).stdout.strip() == "1 7 7"
    assert run(work/(exe+".exe"), "1", capture_output=True, text=True).stdout.strip() == "0 7 6"
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--name", "windows-audio-role-restore", "--no-traps",
    "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work/"replay.json").open("w") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
report = json.loads((work/"replay.json").read_text())
assert (report["passed"], report["total"], report["skipped"]) == (64, 64, 0)
print(work/"replay.json")
