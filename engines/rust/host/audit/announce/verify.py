"""Compare RTSP announcements with the shipped .21 parser and bandwidth allocator."""
import argparse
import itertools
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

parser = argparse.ArgumentParser()
for name in ("source", "shipping-dll", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument("--" + name, required=True, type=Path)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="announce-", dir=args.output)).resolve()
source = args.source.resolve() / "src"
rtsp = (source / "rtsp.cpp").read_text(encoding="utf8")
quality = re.search(r'HIGH_QUALITY\] = (\(content\.find\(.*?\));', rtsp)[1]
audio = (source / "audio.cpp").read_text(encoding="utf8")
rates = re.findall(r'map_(?:stereo|surround51|surround71),\s*(\d+),', audio)
if len(rates) != 6:
    raise ValueError("missing original audio configurations")
dll = args.shipping_dll.resolve()
env = dict(os.environ, PATH=os.pathsep.join([str(dll.parent), str(args.cxx.resolve().parent), os.environ["PATH"]]))
def run(*cmd, **kwargs):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kwargs)

driver = (audit / "original.cpp").read_text().replace("ORIGINAL_STEREO_QUALITY", quality)
(work / "driver.cpp").write_text(driver.replace("ORIGINAL_AUDIO_RATES", ", ".join(rates)))
run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-iquote", source, "driver.cpp", dll, "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-O", audit / "candidate.rs", "-o", "candidate.exe")

required = (
    ("x-nv-audio.surround.numChannels", "2"), ("x-nv-audio.surround.channelMask", "3"),
    ("x-nv-audio.surround.AudioQuality", "0"), ("x-nv-video[0].packetSize", "1024"),
    ("x-nv-video[0].clientViewportHt", "720"), ("x-nv-video[0].clientViewportWd", "1280"),
    ("x-nv-video[0].maxFPS", "60"), ("x-nv-vqos[0].bw.maximumBitrateKbps", "8000"),
    ("x-nv-video[0].videoEncoderSlicesPerFrame", "1"), ("x-nv-video[0].maxNumReferenceFrames", "1"),
)
rows = []
def case(fields, host, suffix=""):
    name = f"offer-{len(rows)}"
    body = "".join(f"a={k}:{v}\r\n" for k, v in fields) + suffix
    (work / f"{name}.sdp").write_bytes(body.encode())
    rows.append({"name": name, "args": [str(work / f"{name}.sdp"), host]})

for configured, quality_value, host in itertools.product(
    (None, 0, 1, 1000, 45000, 2147483647, -1, 2147483648), (0, 1),
    ("absent", "0.0.0.0:48010", "192.0.2.1:48010")):
    fields = dict(required)
    fields["x-nv-audio.surround.AudioQuality"] = quality_value
    if configured is not None:
        fields["x-ml-video.configuredBitrateKbps"] = configured
    case(fields.items(), host)
for missing, _ in required:
    case([(k, v) for k, v in required if k != missing], "absent")
for channels, quality_value, host, bitrate in itertools.product(
        (6, 8), (0, 1), ("absent", "0.0.0.0:48010", "192.0.2.1:48010"), (0, 1000, 45000)):
    fields = dict(required)
    fields.update({"x-nv-audio.surround.numChannels":channels, "x-nv-audio.surround.AudioQuality":quality_value,
                   "x-ml-video.configuredBitrateKbps":bitrate})
    case(fields.items(), host)
for hz in (5994, 6101):
    case(required, "absent", f"a=x-nv-video[0].clientRefreshRateX100:{hz}\ra=x-nv-vqos[0].fec.minRequiredFecPackets:2\ra=x-nv-vqos[0].fec.minRequiredFecPackets:8")
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
# Check that both drivers actually opened a valid offer and used the shipping defaults.
for exe in ("original.exe", "candidate.exe"):
    output = run(work / exe, *rows[0]["args"], capture_output=True, text=True).stdout.strip()
    if output != "8000 96000 0 0":
        raise RuntimeError(f"{exe} did not accept the baseline stereo offer")
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "announce", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf8") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text())
if result["passed"] != len(rows) or result["total"] != len(rows) or result["skipped"]:
    raise RuntimeError("incomplete ANNOUNCE replay")
print(work / "replay.json")
