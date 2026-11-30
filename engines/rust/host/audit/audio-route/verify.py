"""Compare the shipping Windows sink-selection branch and every negotiated format byte."""
import argparse
import itertools
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

p = argparse.ArgumentParser()
for name in ("source", "cxx", "cargo", "rust-anything", "output"):
    p.add_argument("--" + name, type=Path, required=True)
a = p.parse_args()
audit = Path(__file__).resolve().parent
host = audit.parents[1]
a.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="audio-route-", dir=a.output)).resolve()
env = dict(os.environ, PATH=str(a.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])
def run(*cmd, **kwargs):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kwargs)

audio = (a.source / "src/audio.cpp").read_text(encoding="utf8")
windows = (a.source / "src/platform/windows/audio.cpp").read_text(encoding="utf8")
(work/"selection.inc").write_text(audio[audio.index("std::string *sink ="):audio.index("// Only the first to start a session")])
(work/"formats.inc").write_text("constexpr int SAMPLE_RATE=48000;\n" + windows[windows.index("constexpr auto waveformat_mask_stereo"):windows.index("std::string waveformat_to_pretty_string")])
run(a.cxx.resolve(), "-std=c++20", "-O1", "-static", "-iquote", work, audit/"original.cpp",
    "-lksuser", "-o", "original.exe")
manifest = (host/"Cargo.toml").read_text().replace('default-run = "piulink-stream-host"', 'default-run = "route-audit"')
manifest = manifest.replace('path = ".."', 'path = ' + json.dumps(host.parent.as_posix()))
(work/"Cargo.toml").write_text(manifest+'\n[workspace]\n[[bin]]\nname="route-audit"\npath="src/main.rs"\n')
shutil.copy(host/"Cargo.lock",work)
(work/"src").mkdir()
shutil.copy(audit/"candidate.rs",work/"src/main.rs")
for name in ("audio_route","engine_config","audio_format","display_remap"):
    shutil.copy(host/f"src/{name}.rs",work/"src")
build = run(a.cargo.resolve(),"build","--locked","--bin","route-audit","--message-format=json",capture_output=True,text=True)
exe = next(row["executable"] for row in map(json.loads,build.stdout.splitlines())
           if row.get("executable") and row.get("target",{}).get("name")=="route-audit")
shutil.copy(exe,work/"candidate.exe")
cases = []
for combo in itertools.product(("-", "current"), ("-", "configured"), ("0","1"), ("0","1"), ("2","6","8"), ("16","24","32","20")):
    cases.append({"name":"_".join(combo),"args":list(combo)})
(work/"inputs.jsonl").write_text("".join(json.dumps(row)+"\n" for row in cases))
for exe in ("original.exe","candidate.exe"):
    sample=run(work/exe,"current","-","1","0","6","24",capture_output=True,text=True).stdout.splitlines()
    assert sample[0]=="sink=virtual" and len(sample)==5 and all(len(fmt)==80 for fmt in sample[1:])
tool=a.rust_anything.resolve()
run(tool,"app","record",".","--no-traps","--name","audio-route","--inputs","inputs.jsonl","--","./original.exe")
with (work/"replay.json").open("w") as f:
    run(tool,"app","replay",".","--build","./candidate.exe","--json",stdout=f)
report=json.loads((work/"replay.json").read_text())
assert (report["passed"],report["total"],report["skipped"])==(len(cases),len(cases),0)
print(work/"replay.json")
