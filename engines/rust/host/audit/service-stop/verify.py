"""Record the original Windows service stop/console-switch grace period and fallback decision."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

p = argparse.ArgumentParser()
for name in ("source", "cxx", "rustc", "rust-anything", "output"):
    p.add_argument("--"+name, type=Path, required=True)
a = p.parse_args()
audit = Path(__file__).resolve().parent
a.output.mkdir(parents=True, exist_ok=True)
scratch = Path(tempfile.mkdtemp(prefix="service-stop-", dir=a.output)).resolve()
original = (a.source/"tools/sunshinesvc.cpp").read_text(encoding="utf8")
start = original.index("if (!RunTerminationHelper(")
(scratch/"graceful.inc").write_text(original[start:original.index("still_running = false;",start)])
candidate = (audit.parents[1]/"src/bin/piulink-stream-service.rs").read_text()
start = candidate.index("const GRACEFUL_STOP_MS:")
(scratch/"graceful.rs").write_text(candidate[start:candidate.index("struct Worker {",start)])
(scratch/"main.rs").write_bytes((audit/"candidate.rs").read_bytes())

def run(*args, **kw):
    env = dict(os.environ, PATH=str(a.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])
    return subprocess.run(args, cwd=scratch, env=env, check=True, **kw)

run(a.cxx.resolve(), "-std=c++20", "-static", "-iquote", scratch, audit/"original.cpp", "-o", "original.exe")
run(a.rustc.resolve(), "--edition=2021", "main.rs", "-o", "candidate.exe")
cases = [("signal-failed",0,0), ("already-exited",1,0), ("drain",1,150), ("just-before-deadline",1,19999),
         ("at-deadline",1,20000), ("hung",1,20001), ("wait-failed",1,-1)]
(scratch/"inputs.jsonl").write_text("".join(json.dumps({"name":name,"args":[str(ok),str(delay)]})+"\n" for name,ok,delay in cases))
for exe in ("original.exe","candidate.exe"):
    assert run(scratch/exe,"0","0",capture_output=True,text=True).stdout.splitlines()==["signal","force","done"]
    assert run(scratch/exe,"1","20001",capture_output=True,text=True).stdout.splitlines()==["signal","wait 20000","force","done"]
tool=a.rust_anything.resolve()
run(tool,"app","record",".","--no-traps","--name","service-stop","--inputs","inputs.jsonl","--","./original.exe")
with (scratch/"replay.json").open("w") as result:
    run(tool,"app","replay",".","--build","./candidate.exe","--json",stdout=result)
report=json.loads((scratch/"replay.json").read_text())
assert (report["passed"],report["total"],report["skipped"])==(len(cases),len(cases),0)
print(scratch/"replay.json")
