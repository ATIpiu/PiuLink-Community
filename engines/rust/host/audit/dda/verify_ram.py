"""Replay the pinned Windows RAM image and DXGI update branches on synthetic frames."""
import argparse
import itertools
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
for name in ("source", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument("--" + name, type=Path, required=True)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
args.output.mkdir(exist_ok=True, parents=True)
work = Path(tempfile.mkdtemp(prefix="capture-ram-", dir=args.output))
revision = "14ffa6fdaa53f7b51512be2b3d24f3939695403c"
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])

def run(*cmd, **kw):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kw)

def original(path):
    return run("git", "-C", args.source.resolve(), "show", revision + ":src/platform/windows/" + path,
               capture_output=True, encoding="utf8").stdout

def block(text, signature):
    start = text.index(signature)
    close = text.index("\n  }", start) + len("\n  }")
    return text[start:close]

ram = original("display_ram.cpp")
functions = ("std::shared_ptr<platf::img_t> display_ram_t::alloc_img()",
             "int display_ram_t::complete_img(", "int display_ram_t::dummy_img(")
(work/"ram.inc").write_text("\n".join(block(ram, fn) for fn in functions))
header = original("display.h")
start = header.index("int get_pixel_pitch()")
(work/"pitch.inc").write_text(header[start:header.index("\n    }",start)+6])
(work/"updated.inc").write_text(next(line for line in ram.splitlines() if "const bool frame_update_flag =" in line))
src = audit.parent.parent/"src/dxgi_sdr"
capture = (src/"capture.rs").read_text()
start = capture.index("fn desktop_updated(")
(work/"updated.rs").write_text(capture[start:capture.index("\n}",start)+2])
shutil.copy2(src/"image_rows.rs",work/"image_rows.rs")
shutil.copy2(audit/"ram_candidate.rs",work/"main.rs")
run(args.cxx.resolve(), "-std=c++20","-O2","-static","-iquote",work,audit/"ram_reference.cpp","-o","original.exe")
run(args.rustc.resolve(),"--edition=2021","-O",work/"main.rs","-o","candidate.exe")

rows = [{"name":f"image-{w}-{h}-{fmt}-{i}","args":list(map(str,(w,h,fmt,pitches)))}
        for (w,h),fmt,(i,pitches) in itertools.product(((1,1),(3,2),(17,5)),(1,2),enumerate(("0","7","9,0,11","1,8,1")))]
rows.extend({"name":f"update-{i}","args":["update",str(count),str(qpc)]}
            for i,(count,qpc) in enumerate(itertools.product((0,1,2,4294967295),(0,1,199999))))
(work/"inputs.jsonl").write_text("".join(json.dumps(row)+"\n" for row in rows))
tool=args.rust_anything.resolve()
run(tool,"app","record",".","--no-traps","--name","capture-ram","--inputs","inputs.jsonl","--","./original.exe")
with (work/"replay.json").open("w") as f:
    run(tool,"app","replay",".","--build","./candidate.exe","--json",stdout=f)
r=json.loads((work/"replay.json").read_text())
assert (r["passed"],r["total"],r["skipped"])==(len(rows),len(rows),0)
# The Rust worker waits for a real desktop before emitting. Record the original
# blank behavior separately, including reuse of previously nonzero padding.
for fmt,width,height,ops,expected in (
    (0,3,2,"dummy", "3x2 zero=1/12"),
    (0,3,2,"0", "3x2 rejected"),
    (1,3,2,"7,dummy", "zero=1/19"),
    (2,3,2,"7,dummy", "zero=1/31"),
):
    observed=run(work/"original.exe",*map(str,(width,height,fmt,ops)),capture_output=True,text=True).stdout.strip()
    assert observed.endswith(expected),observed
print(f"{len(rows)} matched, four pinned dummy/unknown-format assertions; {work/'replay.json'}")
