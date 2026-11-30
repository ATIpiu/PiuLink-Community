"""Replay continuous audio capture against the shipping Windows DLL and the Rust worker's frame reader."""
import argparse
import itertools
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

p = argparse.ArgumentParser()
for name in ("shipping-dll", "cxx", "cargo", "rust-anything", "output"):
    p.add_argument("--"+name, type=Path, required=True)
a = p.parse_args()
audit = Path(__file__).resolve().parent
host = audit.parents[1]
shared = host.parent / "integration/sunshine"
a.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="audio-capture-",dir=a.output)).resolve()
env = dict(os.environ, PATH=str(a.cxx.resolve().parent)+os.pathsep+os.environ["PATH"])
def run(*cmd, **kwargs):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kwargs)

manifest = (host/"Cargo.toml").read_text().replace('default-run = "piulink-stream-host"', '')
manifest = manifest.replace('path = ".."',f'path = {json.dumps(host.parent.as_posix())}')
(work/"Cargo.toml").write_text(manifest+'\n[workspace]\n[lib]\nname="capture_audit"\ncrate-type=["cdylib"]\n')
shutil.copy(host/"Cargo.lock",work)
(work/"src").mkdir()
shutil.copy(audit/"candidate.rs",work/"src/lib.rs")
shutil.copy(shared/"wasapi.rs",work/"src")
build = run(a.cargo.resolve(),"build","--locked","--lib","--message-format=json",capture_output=True,text=True)
dll = next(Path(name) for artifact in map(json.loads,build.stdout.splitlines())
           for name in artifact.get("filenames",[]) if name.endswith("capture_audit.dll"))
shutil.copy(dll,work/"capture-audit.dll")
for name,library,symbol in [("original",a.shipping_dll.resolve(),"pl_wasapi_sample"),
                            ("candidate",work/"capture-audit.dll","audit_frame")]:
    run(a.cxx.resolve(),"-std=c++20","-O2","-static","-iquote",shared,
        f'-DLIBRARY_PATH=L"{library.as_posix()}"',f'-DREAD_SYMBOL="{symbol}"',
        audit/"driver.cpp","-o",name+".exe")
    driver = work/(name+".exe")
    assert run(driver,"2","1","ok","2","1",capture_output=True,text=True).stdout.strip() == "0 0 -1 -2 1 2 3 4 0 0"
    assert run(driver,"2","1","ok","2","0",capture_output=True,text=True).stdout.strip() == "2 6 -100 -100 -100 -100 -100 -100 -100 -100 -1 -2 1 2 3 4"
    assert run(driver,"2","1","invalidated","2","1",capture_output=True,text=True).stdout.split()[0] == "1"
cases=[]
for ch,queued,(event,frames),continuous in itertools.product((2,6,8),(0,1,5),(
        ("ok",0),("ok",2),("ok",6),("silent",6),("empty",3),("invalidated",1),
        ("query-error",1),("read-error",1),("release-error",1),
        ("unsignaled",4),("wait-error",4)), (0,1)):
    cases.append({"name":f"{ch}-{queued}-{event}-{frames}-{continuous}",
                  "args":list(map(str,(ch,queued,event,frames,continuous)))})
(work/"inputs.jsonl").write_text("".join(json.dumps(row)+"\n" for row in cases))
tool=a.rust_anything.resolve()
run(tool,"app","record",".","--no-traps","--name","audio-capture","--inputs","inputs.jsonl","--","./original.exe")
with (work/"replay.json").open("w") as f:
    run(tool,"app","replay",".","--build","./candidate.exe","--json",stdout=f)
report=json.loads((work/"replay.json").read_text())
assert (report["passed"],report["total"],report["skipped"]) == (len(cases),len(cases),0)
print(work/"replay.json")
