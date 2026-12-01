"""Replay the pinned Qt libsoundio layout, ring buffer and callback logic."""
import argparse
from itertools import product
import json
import os
from pathlib import Path
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
for field in ("source", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument("--" + field, type=Path, required=True)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
source = args.source.resolve()
pin = json.loads((audit.parents[1] / "upstream.json").read_text())["upstreamCommit"]
actual = subprocess.check_output(["git", "-C", source, "rev-parse", "HEAD"], text=True).strip()
if actual != pin:
    raise ValueError(f"Expected Qt source {pin}, found {actual}")
original = subprocess.check_output(
    ["git", "-C", source, "show", f"{pin}:app/streaming/audio/renderers/soundioaudiorenderer.cpp"], text=True,
)
header = (source / "soundio/libsoundio/soundio/soundio.h").read_text(encoding="utf-8")
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="client-soundio-", dir=args.output)).resolve()


def extract(name, content, start, end=None):
    start = content.index(start)
    end = content.index(end, start) if end else len(content)
    (work / f"{name}.inc").write_text(content[start:end] + "\n")


start = header.index("enum SoundIoChannelId {")
end = header.index("\n};", start) + len("\n};")
(work / "channels.inc").write_text(header[start:end] + "\n", encoding="utf-8")
extract("score", original, "int SoundIoAudioRenderer::scoreChannelLayout", "bool SoundIoAudioRenderer::prepareForPlayback")
extract("map", original, "    m_EffectiveLayout =", "    int packetsToBuffer;")
extract("duration", original, "    m_AudioPacketDuration =", "\n")
extract("packets", original, "    int packetsToBuffer;", '    SDL_LogInfo(SDL_LOG_CATEGORY_APPLICATION,\n                "Audio buffer size')
extract("space", original, "    *size = qMin", "\n")
extract("write", original, "void SoundIoAudioRenderer::sioWriteCallback")
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])


def run(*command, **kwargs):
    return subprocess.run(command, cwd=work, env=env, check=True, **kwargs)


run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work, audit / "original.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-O", audit / "candidate.rs", "-o", "candidate.exe")
traces = {}
for ms, rate, wasapi in product((5, 10, 20), (44_100, 48_000), (0, 1)):
    traces[f"ring-{ms}-{rate}-{wasapi}"] = f"p {rate} {rate * ms // 1000} {wasapi} 921 917 24"
layouts = {
    "stereo": (2, 1, 2),
    "swapped": (2, 2, 1, 5),
    "surround-back": (6, 1, 2, 3, 4, 5, 6),
    "surround-side": (6, 1, 2, 3, 4, 10, 11),
    "surround-71": (8, 1, 2, 3, 4, 5, 6, 10, 11),
}
cases = {
    "empty": (5, 0, 12, 0, 7, 0, 0),
    "partial": (10, 10, 40, 7, 6, 0, 0),
    "buffer-cap": (5, 4, 80, 40, 100, 0, 0),
    "driver-cap": (5, 0, 8, 40, 100, 0, 0),
    "chunked": (10, 0, 120, 40, 3, 0, 0),
    "no-writable": (10, 0, 0, 40, 3, 0, 0),
    "begin-failure": (10, 0, 120, 40, 3, 2, 0),
    "end-failure": (10, 0, 120, 40, 3, 0, 2),
}
for (layout, (count, *ids)), (case, data) in product(layouts.items(), cases.items()):
    traces[f"{layout}-{case}"] = "w " + " ".join(map(str, (count, *data, len(ids), *ids)))

(work / "inputs.jsonl").write_text("".join(
    json.dumps({"name": name, "args": [trace]}) + "\n" for name, trace in traces.items()
))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "windows-client-soundio", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text())
if result["passed"] != len(traces) or result["total"] != len(traces) or result["skipped"]:
    raise RuntimeError(f"Incomplete libsoundio replay: {work / 'replay.json'}")
print(f"{len(traces)} matching Windows libsoundio traces; {work / 'replay.json'}")
