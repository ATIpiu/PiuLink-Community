"""Replay continuous audio capture against the shipping Windows DLL and the Rust worker's frame reader."""
import argparse
import itertools
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import tempfile

p = argparse.ArgumentParser()
for name in ("shipping-dll", "cxx", "cargo", "rust-anything", "output"):
    p.add_argument("--"+name, type=Path, required=True)
p.add_argument("--source", type=Path, help="Git checkout containing the pinned Sunshine revision")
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
    assert run(driver,"2","1","ok","2","1",capture_output=True,text=True).stdout.strip() == "0 0 -1 -2 1 2 3 4 0 0 events 0 0 released 2"
    assert run(driver,"2","1","ok","2","0",capture_output=True,text=True).stdout.strip() == "2 6 -100 -100 -100 -100 -100 -100 -100 -100 -1 -2 1 2 3 4 events 0 0 released 2"
    assert run(driver,"2","1","discontinuity","8","1",capture_output=True,text=True).stdout.strip() == "0 8 -1 -2 1 2 3 4 5 6 7 8 9 10 11 12 13 14 events 1 1 released 8"
    assert run(driver,"2","1","invalidated","2","1",capture_output=True,text=True).stdout.split()[0] == "1"
cases=[]
for ch,queued,(event,frames),continuous in itertools.product((2,6,8),(0,1,5),(
        ("ok",0),("ok",2),("ok",6),("silent",6),("empty",3),("invalidated",1),
        ("query-error",1),("read-error",1),("release-error",1),
        ("unsignaled",4),("wait-error",4),("discontinuity",6),("discontinuity",8),
        ("ok",9),("silent",9)), (0,1)):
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

if a.source:
    revision = "14ffa6fdaa53f7b51512be2b3d24f3939695403c"
    source = subprocess.check_output(
        ["git", "-C", a.source.resolve(), "show", revision + ":src/platform/windows/audio.cpp"],
        text=True, encoding="utf-8")
    def excerpt(start, end):
        i = source.index(start)
        return source[i:source.index(end, i) + len(end)]

    template = (audit/"pinned-packets.cpp.in").read_text()
    capacity = re.search(r"sample_buf = util::buffer_t<float> \{([^{}]+)\};", source).group(1)
    copy_packet = excerpt("if (buffer_flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY)",
                          "audio_capture->ReleaseBuffer(block_aligned.audio_sample_size);")
    consume = excerpt("// Fill the output buffer with samples", "sample_buf_pos -= sample_size;")
    pinned = work/"pinned"
    pinned.mkdir()
    (pinned/"pinned-packets.inc").write_text(template.replace("@capacity@", capacity)
        .replace("@copy_packet@", copy_packet).replace("@consume@", consume))
    run(a.cxx.resolve(), "-std=c++20", "-O2", "-static", "-DPINNED_PACKETS",
        "-iquote", shared, "-iquote", pinned, audit/"driver.cpp", "-o", pinned/"original.exe")
    shutil.copy(work/"candidate.exe", pinned)
    full = [row for row in cases if row["args"][2] in ("ok", "silent", "discontinuity")
            and int(row["args"][3]) >= 6]
    for device, packet, channels in itertools.product(
            (120, 480, 960, 2880), (240, 480, 960, 1920, 2880), (2, 6, 8)):
        full.append({"name":f"capacity-{device}-{packet}-{channels}",
                     "args":["capacity", *map(str, (device, packet, channels))]})
    (pinned/"inputs.jsonl").write_text("".join(json.dumps(row)+"\n" for row in full))
    subprocess.run([tool,"app","record",".","--no-traps","--name","pinned-wasapi-packets",
                    "--inputs","inputs.jsonl","--","./original.exe"], cwd=pinned, env=env, check=True)
    with (pinned/"replay.json").open("w") as f:
        subprocess.run([tool,"app","replay",".","--build","./candidate.exe","--json"],
                       cwd=pinned, env=env, stdout=f, check=True)
    result = json.loads((pinned/"replay.json").read_text())
    assert (result["passed"], result["total"], result["skipped"]) == (len(full), len(full), 0)
    print(pinned/"replay.json")
