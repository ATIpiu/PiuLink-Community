"""Replay the pinned encodeThread loop and the Rust Host worker with a real Opus DLL."""
import argparse
import itertools
import json
import os
from pathlib import Path
import subprocess
import tempfile

parser = argparse.ArgumentParser()
for name in ("reference", "ffmpeg", "cxx", "cargo", "rustc", "rust-anything", "output"):
    parser.add_argument("--"+name, type=Path, required=True)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
host = audit.parents[1]
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="opus-stop-", dir=args.output)).resolve()
ffmpeg = args.ffmpeg.resolve(strict=True)
opus = ffmpeg.with_name("opus.dll").resolve(strict=True)
env = dict(os.environ, PIULINK_FFMPEG=str(ffmpeg),
           PATH=str(args.cxx.resolve().parent)+os.pathsep+os.environ["PATH"])

def run(*command, **kwargs):
    return subprocess.run(command, cwd=work, check=True, env=env, **kwargs)

commit = "14ffa6fdaa53f7b51512be2b3d24f3939695403c"
original = run("git","-C",args.reference.resolve(),"show",commit+":src/audio.cpp",
               capture_output=True, encoding="utf-8").stdout
start = original.index("while (auto sample = samples->pop())", original.index("void encodeThread("))
end = original.index("\n    }", original.index("packets->raise(channel_data,", start)) + 6
(work/"reference.cpp").write_text((audit/"reference.cpp.in").read_text().replace("@original_loop@", original[start:end]))
run(args.cxx.resolve(), "-std=c++20", "-static", "-O2", f'-DOPUS_PATH=L"{opus.as_posix()}"',
    "reference.cpp", "-o", "original.exe")
build = run(args.cargo.resolve(), "test", "--locked", "--no-run", "--manifest-path", host/"Cargo.toml",
            "--bin", "piulink-stream-host", "--message-format=json", capture_output=True, text=True)
env["OPUS_WORKER_TEST"] = next(line["executable"] for line in map(json.loads,build.stdout.splitlines())
    if line.get("executable") and line["target"]["name"] == "piulink-stream-host" and line["profile"]["test"])
run(args.rustc.resolve(), "--edition=2021", audit/"probe.rs", "-o", "candidate.exe")
cases = []
for channels, ms in itertools.product((2,6,8),(5,10,20,40,60)):
    faults = [(0,"none"), (1,"frame"), (4,"frame"), (5,"frame")]
    if channels > 2:
        faults.append((5, "small"))
    for fault_at, mode in faults:
        case = list(map(str,(channels,ms,fault_at,mode)))
        cases.append({"name":"-".join(case),"args":case})
for binary in ("original.exe","candidate.exe"):
    assert run(work/binary,"2","5","4","frame", capture_output=True,text=True).stdout.strip() == "4 3 1 -1 1"
    assert run(work/binary,"6","5","5","small", capture_output=True,text=True).stdout.strip() == "5 4 1 -2 1"
(work/"inputs.jsonl").write_text("".join(json.dumps(row)+"\n" for row in cases))
tool = args.rust_anything.resolve()
run(tool,"app","record",".","--name","opus-encode-error","--no-traps","--inputs","inputs.jsonl","--","./original.exe")
with (work/"replay.json").open("w") as f:
    run(tool,"app","replay",".","--build","./candidate.exe","--json",stdout=f)
result = json.loads((work/"replay.json").read_text())
assert (result["passed"],result["total"],result["skipped"]) == (len(cases),len(cases),0)
print(work/"replay.json")
