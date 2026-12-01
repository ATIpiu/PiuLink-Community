"""Compare the original patched reconfigure callback with actual Windows NVENC submissions."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

p = argparse.ArgumentParser()
for arg in ("source", "headers", "cxx", "cargo", "rust-anything", "output"):
    p.add_argument("--" + arg, type=Path, required=True)
args = p.parse_args()
audit = Path(__file__).resolve().parent
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="native-rate-", dir=args.output)).resolve()
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])
src = (args.source / "src/nvenc/nvenc_base.cpp").read_text(encoding="utf-8")
i = src.index("bool nvenc_base::apply_bitrate(uint32_t kbps)")
(work / "apply.inc").write_text(src[i:src.index("bool nvenc_base::create_encoder(", i)])
def run(*cmd, **kw):
    return subprocess.run(cmd, check=True, cwd=work, env=env, **kw)
run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", args.headers.resolve(), "-I", work,
    audit / "original.cpp", "-o", "original.exe")
build = run(args.cargo.resolve(), "build", "--locked", "--manifest-path", audit.parents[1] / "Cargo.toml",
            "--release", "--example", "nvenc-rate-replay", "--message-format=json", capture_output=True, text=True)
exe = next(d["executable"] for row in build.stdout.splitlines() if (d := json.loads(row)).get("executable")
           and d["target"]["name"] == "nvenc-rate-replay")
shutil.copyfile(exe, work / "candidate.exe")
# Compare SDK result and retained state. Driver diagnostic strings vary by adapter.
(work/"observe.py").write_text("import subprocess,sys\nr=subprocess.run(sys.argv[1:],capture_output=True)\n"
                              "sys.stdout.buffer.write(r.stdout)\n"
                              "if r.returncode: sys.stderr.buffer.write(r.stderr)\nsys.exit(r.returncode)\n")
cases = [(c,b,t,f) for c in range(3) for b,t,f in
         [(13000, 499, 0), (13000, 500, 0), (13000, 5300, 0), (13000, 5300, 1),
          (5300, 13000, 0), (13000, 13000, 0), (13000, 150000, 0), (13000, 150001, 0)]]
(work / "inputs.jsonl").write_text("".join(json.dumps(dict(name=f"native-{i}",args=list(map(str,c))))+"\n"
                                           for i,c in enumerate(cases)))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--name", "nvenc-rate", "--no-traps", "--inputs", "inputs.jsonl",
    "--", sys.executable, "observe.py", "./original.exe")
build_command = subprocess.list2cmdline([sys.executable, "observe.py", "./candidate.exe"])
with (work / "replay.json").open("w", encoding="utf-8") as out:
    run(tool, "app", "replay", ".", "--build", build_command, "--json", stdout=out)
result = json.loads((work / "replay.json").read_text())
assert result["total"] == result["passed"] == len(cases) and not result["skipped"]
print(work / "replay.json")
