"""Record real FFmpeg packets through Sunshine accessors and replay the Rust frame reader."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

p = argparse.ArgumentParser()
for arg in ("source", "ffmpeg-include", "ffmpeg", "cxx", "cargo", "rust-anything", "output"):
    p.add_argument("--" + arg, type=Path, required=True)
args = p.parse_args()
audit = Path(__file__).resolve().parent
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="encoded-packets-", dir=args.output)).resolve()
ffmpeg = args.ffmpeg.resolve()
dll = ffmpeg.parent
env = dict(os.environ, PATH=os.pathsep.join([str(dll), str(args.cxx.resolve().parent), os.environ["PATH"]]))
fixtures = work / "fixtures"
fixtures.mkdir()
src = (args.source / "src/video.h").read_text(encoding="utf-8")
begin = src.index("bool is_idr() override", src.index("struct packet_raw_avcodec"))
end = src.index("AVPacket *av_packet;", begin)
# Remove only the override specifier from these accessors in the standalone driver.
(work / "accessors.inc").write_text(src[begin:end].replace(" override", ""))
def run(*cmd, **kwargs):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kwargs)

run(args.cxx.resolve(), "-std=c++20", "-O2", "-static-libstdc++", "-static-libgcc", "-I", work,
    "-I", args.ffmpeg_include.resolve(), audit / "original.cpp", dll / "avformat-62.dll",
    dll / "avcodec-62.dll", "-o", "original.exe")
manifest = '[package]\nname="packet-replay"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nanyhow="1"\n[[bin]]\nname="candidate"\npath='
(work / "Cargo.toml").write_text(manifest + json.dumps((audit / "candidate.rs").as_posix()) + "\n")
run(args.cargo.resolve(), "build", "--offline", "--release", "--target-dir", work / "target")
rows = []
for codec in ("h264", "hevc", "av1"):
    for count in (1, 13):
        name = f"{codec}-{count}"
        with (fixtures / (name + ".stats")).open("wb") as stats:
            run(ffmpeg, "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=30",
                "-map", "0:v:0", "-frames:v", str(count), "-c:v", codec + "_nvenc", "-g", "4",
                "-bf", "0", "-stats_mux_pre", "pipe:2", "-stats_mux_pre_fmt", "PLFRAME {size} {key} {pts} {tb}",
                "-f", "tee", f"[f=nut]fixtures/{name}.nut|[f=data]fixtures/{name}.raw", stderr=stats)
        if (fixtures / (name + ".stats")).read_bytes().count(b"PLFRAME ") != count:
            raise RuntimeError("missing encoder packet descriptors")
        rows.append({"name": name, "args": [name]})
(work / "inputs.jsonl").write_text("".join(json.dumps(r) + "\n" for r in rows))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--fresh", "fixtures", "--name", "encoded-packets",
    "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as report:
    run(tool, "app", "replay", ".", "--build", "./target/release/candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text())
if result["passed"] != len(rows) or result["total"] != len(rows) or result["skipped"]:
    raise RuntimeError("incomplete packet replay")
print(work / "replay.json")
