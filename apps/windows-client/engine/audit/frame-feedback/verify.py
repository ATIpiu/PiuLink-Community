import argparse
from pathlib import Path
import json
import shutil
import subprocess as sp
import tempfile

parser = argparse.ArgumentParser(description="Compare Rust frame feedback with the pinned Moonlight C workflow.")
parser.add_argument("--source", type=Path, required=True, help="Pinned Moonlight Qt source directory")
parser.add_argument("--stage", type=Path, required=True, help="Built piulink-core staging directory")
parser.add_argument("--rust-anything", type=Path, required=True)
parser.add_argument("--output", type=Path, required=True)
args = parser.parse_args()
here = Path(__file__).resolve().parent
common = args.source.resolve() / "moonlight-common-c/moonlight-common-c"
manifest = json.loads((here.parents[1] / "upstream.json").read_text(encoding="utf-8"))
revision = manifest["moonlightCommonCommit"]
args.output.mkdir(parents=True, exist_ok=True)
report_dir = Path(tempfile.mkdtemp(prefix="windows-frame-feedback-", dir=args.output)).resolve()
core = args.stage.resolve()
tool = args.rust_anything.resolve()
cl = shutil.which("cl.exe")
if not cl:
    parser.error("Run from an x64 MSVC developer command prompt.")

def run(*cmd, **options):
    return sp.run([str(arg) for arg in cmd], cwd=report_dir, check=True, **options)

def read_original(filename):
    return run("git", "-C", common, "show", f"{revision}:src/{filename}",
               capture_output=True, text=True).stdout

native = read_original("ControlStream.c")
begin = native.index("static void lossStatsThreadFunc(")
end = native.index("static void invalidateRefFramesFunc(", begin)
(report_dir / "original.inc").write_text(native[begin:end])
for name in ("ByteBuffer.h", "ByteBuffer.c"):
    (report_dir / name).write_text(read_original(name))
(report_dir / "Platform.h").write_text(
    "#include <stdbool.h>\n#include <stdint.h>\n#include <stdlib.h>\n#include <string.h>\n"
    "#define BE16 _byteswap_ushort\n#define BE32 _byteswap_ulong\n#define BE64 _byteswap_uint64\n"
    "#define LE16(v) (v)\n#define LE32(v) (v)\n#define LE64(v) (v)\n")

flags = ["/nologo", "/TC", "/W3", "/MD", "/I", report_dir, "/I", core / "src"]
driver = here / "driver.c"
run(cl, *flags, "/c", "/FoByteBuffer.obj", "ByteBuffer.c")
run(cl, *flags, "/Fooriginal.obj", "/Feoriginal.exe", driver, "/link", "ByteBuffer.obj")
rust_link = [core / "target/release/piulink_stream_core.lib", "ntdll.lib", "ws2_32.lib",
             "userenv.lib", "bcrypt.lib", "advapi32.lib", "dbghelp.lib", "synchronization.lib"]
run(cl, *flags, "/DPORTED", "/Focandidate.obj", "/Fecandidate.exe", driver,
    "/link", *rust_link)

cases = []
def add(*args):
    cases.append({"name": f"feedback-{len(cases)}", "args": [str(arg) for arg in args]})
for modern, sunshine in [(0, 0), (1, 0), (1, 1)]:
    for count, failure in [(0, 0), (1, 0), (3, 0), (3, 1), (3, 2), (3, 3), (3, 4), (3, 5)]:
        for frame in [0, 31, 32, 0xffff_fffe]:
            add(0, modern, sunshine, count, 3, failure, 0, frame, 0)
for explicit in range(2):
    for first in [0, 1, 31, 32, 33, 0x8000_0000, 0xffff_ffff]:
        for fail in range(2):
            add(1, 0, 0, 0, 0, fail, explicit, first, 0)
for first, last in [(0, 0), (0, 31), (1, 32), (0x8000_0000, 0xffff_ffff), (0xffff_ffff, 0xffff_ffff)]:
    for fail in range(2):
        add(2, 0, 0, 0, 0, fail, 0, first, last)

(report_dir / "inputs.jsonl").write_text("".join(json.dumps(case) + "\n" for case in cases))
run(tool, "app", "record", ".", "--no-traps", "--name", "windows-frame-feedback",
    "--inputs", "inputs.jsonl", "--", "./original.exe")
output_path = report_dir / "replay.json"
with output_path.open("w", encoding="utf-8") as output:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
result = json.loads(output_path.read_text(encoding="utf-8"))
assert (result["passed"], result["total"], result["skipped"]) == (len(cases), len(cases), 0), result
print(f"{len(cases)} matching Windows loss/FEC/IDR/RFI traces: {output_path}")
