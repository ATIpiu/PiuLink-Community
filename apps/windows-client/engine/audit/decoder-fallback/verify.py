"""Compare the original and Windows shipping FFmpeg fallback loop via the real Rust C ABI."""
import argparse
import itertools
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
for key in ("source", "rustc", "rust-anything", "output"):
    parser.add_argument("--" + key, type=Path, required=True)
parser.add_argument("--msvc", type=Path, default=Path(r"C:\BuildTools\VC\Tools\MSVC\14.44.35207"))
parser.add_argument("--sdk", type=Path, default=Path(r"C:\Program Files (x86)\Windows Kits\10"))
parser.add_argument("--sdk-version", default="10.0.26100.0")
args = parser.parse_args()
here = Path(__file__).resolve().parent
repo = here.parents[4]
portable = repo/"engines/rust/integration/portable"
args.output.mkdir(exist_ok=True, parents=True)
work = Path(tempfile.mkdtemp(prefix="decoder-choice-", dir=args.output)).resolve()
bin_dir = args.msvc.resolve()/"bin/Hostx64/x64"
sdk = args.sdk.resolve()
includes = [args.msvc/"include"] + [sdk/"Include"/args.sdk_version/d for d in ("shared","ucrt","um")]
libs = [args.msvc/"lib/x64"] + [sdk/"Lib"/args.sdk_version/d/"x64" for d in ("um","ucrt")]
env = dict(os.environ, PATH=str(bin_dir) + os.pathsep + os.environ["PATH"], LIB=os.pathsep.join(map(str,libs)))
def run(*argv, **kw):
    return subprocess.run(argv,cwd=work,env=env,check=True,**kw)
path = "app/streaming/video/ffmpeg.cpp"
pin = "f786e94c7b2f943e24e65d7d74deb539b827fc84"
def pristine(path):
    return run("git","-C",args.source.resolve(),"show",pin+":"+path,capture_output=True,encoding="utf8").stdout
def logic(source, marker):
    start=source.index(marker, source.index("bool FFmpegVideoDecoder::initialize("))
    end=source.index('    SDL_LogError(SDL_LOG_CATEGORY_APPLICATION,\n                 "Unable to find working decoder',start)
    return source[start:end]

source = pristine(path)
(work/"passes.inc").write_text(re.search(r'^#define MAX_DECODER_PASS \d+',source,re.M).group()+"\n")
(work/"original.inc").write_text(logic(source,'    const AVCodec* decoder;'))
# All changes to this function prior to our patch leave its fallback tree intact.
cpp=work/path
cpp.parent.mkdir(parents=True)
cpp.write_text(source)
run("git","init","-q")
run("git","apply","--ignore-space-change",here.parents[1]/"patches/0027-rust-decoder-fallback.patch")
(work/"candidate.inc").write_text(logic(cpp.read_text(),'    QSet<const AVCodec*> failedHardwareDecoders;'))
shutil.copy2(portable/"piulink_client_decoder.h",work)
run(args.rustc.resolve(),"--edition=2021","--crate-type=staticlib","-C","panic=abort","-O",
    portable/"client_decoder.rs","-o","decoder.lib")
cl=[bin_dir/"cl.exe","/nologo","/EHsc","/std:c++17","/MT","/O2",f"/I{work}",*[f"/I{p}" for p in includes]]
run(*cl,here/"driver.cpp","/Fe:original.exe")
run(*cl,"/DRUST_POLICY",here/"driver.cpp","decoder.lib","advapi32.lib","bcrypt.lib","ntdll.lib","userenv.lib",
    "ws2_32.lib","synchronization.lib","/Fe:candidate.exe")
cases=[{"name":f"pref-{pref}-success-{mask}-terminal-{terminal}","args":list(map(str,(pref,mask,terminal)))}
       for pref,mask,terminal in itertools.product(range(3),range(64),range(2))]
(work/"inputs.jsonl").write_text("".join(json.dumps(case)+"\n" for case in cases))
tool=args.rust_anything.resolve()
run(tool,"app","record",".","--no-traps","--name","decoder-choice","--inputs","inputs.jsonl","--","./original.exe")
with (work/"replay.json").open("w") as f:
    run(tool,"app","replay",".","--build","./candidate.exe","--json",stdout=f)
report=json.loads((work/"replay.json").read_text())
assert (report["passed"],report["total"],report["skipped"])==(len(cases),len(cases),0)
print(f"{len(cases)} matching C++/Rust decoder fallback traces; {work/'replay.json'}")
