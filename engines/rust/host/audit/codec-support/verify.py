"""Record the actual discovery and DESCRIBE branches using synthetic encoder probe results."""
import argparse
import itertools
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

p = argparse.ArgumentParser()
for arg in ("source", "limelight-header", "cxx", "rustc", "rust-anything", "output"):
    p.add_argument("--" + arg, type=Path, required=True)
args = p.parse_args()
audit = Path(__file__).resolve().parent
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="codec-support-", dir=args.output)).resolve()
nv = (args.source / "src/nvhttp.cpp").read_text(encoding="utf-8")
rtsp = (args.source / "src/rtsp.cpp").read_text(encoding="utf-8")
headers = args.limelight_header.read_text(encoding="utf-8")
(work / "flags.inc").write_text("\n".join(re.findall(r"^#define SCM_\w+\s+0x[0-9a-fA-F]+", headers, re.M)))
(work / "max_luma.inc").write_text(next(line for line in nv.splitlines() if 'tree.put("root.MaxLumaPixelsHEVC"' in line))
first = nv.index("uint32_t codec_mode_flags =")
last = nv.index('tree.put("root.ServerCodecModeSupport", codec_mode_flags);', first)
(work / "codec_mode.inc").write_text(nv[first:nv.index(";", last) + 1])
first = rtsp.index("if (video::last_encoder_probe_supported_ref_frames_invalidation)")
(work / "describe.inc").write_text(rtsp[first:rtsp.index("if (!session.surround_params.empty())", first)])
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])
def run(*cmd, **kwargs):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kwargs)

run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work, audit / "original.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-O", audit / "candidate.rs", "-o", "candidate.exe")
rows = [{"name": f"hevc{h}-av1{a}", "args": [str(h), str(a)]} for h, a in itertools.product(range(5), repeat=2)]
(work / "inputs.jsonl").write_text("".join(json.dumps(r) + "\n" for r in rows))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "codec-support", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text())
if result["passed"] != len(rows) or result["total"] != len(rows) or result["skipped"]:
    raise RuntimeError("incomplete codec support replay")
print(f"{len(rows) * 16} capability combinations; {work / 'replay.json'}")
