"""Compare the pinned Windows audio recovery and SDL playback decisions."""
import argparse
from itertools import product
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
for field in ("source", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument("--" + field, type=Path, required=True)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
engine = audit.parents[1]
source = args.source.resolve()
pin = json.loads((engine / "upstream.json").read_text())["upstreamCommit"]
actual = subprocess.check_output(["git", "-C", source, "rev-parse", "HEAD"], text=True).strip()
if actual != pin:
    raise ValueError(f"Expected Qt source {pin}, found {actual}")


def audio_source(relative):
    return subprocess.check_output(
        ["git", "-C", source, "show", f"{pin}:app/streaming/audio/{relative}"], text=True,
    )


args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="client-audio-", dir=args.output)).resolve()
original = audio_source("audio.cpp")
start = original.index("    // See if we need to drop this sample")
end = original.index("    if (s_ActiveSession->m_AudioRenderer != nullptr)", start)
(work / "sample.inc").write_text(original[start:end].replace("return;", "return false;"))
retry = re.search(r"\(s_ActiveSession->m_AudioSampleCount % \d+\) == 0", original).group()
(work / "retry.inc").write_text(retry + "\n")
reinitialize = re.search(r"s_ActiveSession->m_DropAudioEndTime = audioReinitStopTime [^;]+;", original).group()
(work / "reinitialize.inc").write_text(reinitialize + "\n")
sdl = audio_source("renderers/sdlaud.cpp")
start = sdl.index("bool SdlAudioRenderer::submitAudio")
end = sdl.index("int SdlAudioRenderer::getCapabilities", start)
(work / "submit.inc").write_text(sdl[start:end])

env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])


def run(*command, **kwargs):
    return subprocess.run(command, cwd=work, env=env, check=True, **kwargs)


run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work, audit / "original.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-O", audit / "candidate.rs", "-o", "candidate.exe")
traces = {
    "retries-after-unavailable-device": "b 1 5 405 0 r 2200 2250 b 2250 5 20 0 b 2350 5 210 0",
    "mute-through-retry": "b 1 5 197 0 b 990 5 6 1 b 1020 5 204 0",
    "mute-then-recover": "b 1 10 200 1 b 2001 10 200 0 r 4100 4110 b 4110 10 10 1 b 4220 10 10 0",
    "wrapped-recovery-window": "b 4294967270 3 5 0 r 4294967288 4294967294 b 4294967294 1 12 0",
    "zero-duration-recovery": "b 1 5 200 0 r 1003 1003 b 1003 5 2 0",
}
for packet, pending, queued_packets, (stop, drain) in product(
    (1920, 3840, 7680), (0, 30, 31), (10, 11), ((-1, -1), (-1, 3), (0, -1), (99, -1)),
):
    trace = [f"q {packet} {packet} {pending} {packet * queued_packets} {stop} {drain}"]
    trace.append(f"q {packet} {packet} 30 {packet * 11 - 1} -1 -1")
    trace.append(f"q {packet} 0 {pending} {packet * queued_packets} 0 -1")
    traces[f"queue-{packet}-{pending}-{queued_packets}-{stop}-{drain}"] = " ".join(trace)

(work / "inputs.jsonl").write_text("".join(
    json.dumps({"name": name, "args": [trace]}) + "\n" for name, trace in traces.items()
))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "windows-client-audio", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text())
if result["passed"] != len(traces) or result["total"] != len(traces) or result["skipped"]:
    raise RuntimeError(f"Incomplete audio replay: {work / 'replay.json'}")
print(f"{len(traces)} matching Windows audio traces; {work / 'replay.json'}")
