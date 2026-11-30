"""Record the original Windows running/retention decisions and replay them with production Rust."""
import argparse
import itertools
import json
import os
from pathlib import Path
import subprocess
import tempfile

p = argparse.ArgumentParser()
for key in ("source","cxx","rustc","rust-anything","output"):
    p.add_argument("--"+key,type=Path,required=True)
a = p.parse_args()
audit = Path(__file__).resolve().parent
a.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="app-lifecycle-",dir=a.output)).resolve()
src = (a.source/"src/process.cpp").read_text(encoding="utf8")
begin = src.index("if (placebo)",src.index("int proc_t::running()"))
end = src.index("return 0;",begin)+len("return 0;")
body = src[begin:end]
assert body.count("std::chrono::steady_clock::now()") == 1
(work/"running.inc").write_text(body.replace("std::chrono::steady_clock::now()", "sample"))
env = dict(os.environ, PATH=str(a.cxx.resolve().parent)+os.pathsep+os.environ["PATH"])
def run(*cmd, **kwargs):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kwargs)
run(a.cxx.resolve(), "-std=c++20","-O2","-static","-iquote",work,audit/"original.cpp","-o","original.exe")
run(a.rustc.resolve(), "--edition=2021","-O",audit/"candidate.rs","-o","candidate.exe")
cases = list(itertools.product((0,1),(0,1),(0,1),(-1,0,7),(0,1),(4999,5000)))
rows = [{"name":"state-"+"-".join(map(str,case)),"args":list(map(str,case))} for case in cases]
for exe in ("original.exe","candidate.exe"):
    assert run(work/exe,"0","0","0","0","1","4999",capture_output=True).stdout.strip() == b"detached 42"
    assert run(work/exe,"0","0","0","0","1","5000",capture_output=True).stdout.strip() == b"exited 0"
(work/"inputs.jsonl").write_text("".join(json.dumps(row)+"\n" for row in rows))
tool = a.rust_anything.resolve()
run(tool,"app","record",".","--no-traps","--name","app-lifecycle","--inputs","inputs.jsonl","--","./original.exe")
with (work/"replay.json").open("w") as report:
    run(tool,"app","replay",".","--build","./candidate.exe","--json",stdout=report)
r = json.loads((work/"replay.json").read_text())
assert (r["passed"],r["total"],r["skipped"]) == (len(rows),len(rows),0)
print(work/"replay.json")
