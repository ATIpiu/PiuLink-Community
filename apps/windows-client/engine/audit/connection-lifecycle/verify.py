"""Replay the pinned Windows client's connection stages and rollback."""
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
manifest = json.loads((audit.parents[1] / "upstream.json").read_text())
source = args.source.resolve()
common = source / "moonlight-common-c/moonlight-common-c"
for repo, key in ((source, "upstreamCommit"), (common, "moonlightCommonCommit")):
    actual = subprocess.check_output(["git", "-C", repo, "rev-parse", "HEAD"], text=True).strip()
    if actual != manifest[key]:
        raise ValueError(f"Expected {manifest[key]}, found {actual} in {repo}")


def contents(file):
    return subprocess.check_output(["git", "-C", common, "show", f"HEAD:src/{file}"], text=True)


args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="client-connection-", dir=args.output)).resolve()
reference = contents("Connection.c")
stop = reference.index("void LiStopConnection(void)")
stop_end = reference.index("static void terminationCallbackThreadFunc", stop)
(work / "stop.inc").write_text(reference[stop:stop_end])
start = reference.index('    Limelog("Initializing platform...");')
end = reference.index("\n}", reference.index("Cleanup:", start))
(work / "start.inc").write_text(reference[start:end] + "\n")
(work / "constants.inc").write_text("\n".join(re.findall(r"^#define (?:STAGE|STREAM_CFG)_\w+ +\d+$", contents("Limelight.h"), re.M)))
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])


def run(*command, **kwargs):
    return subprocess.run(command, cwd=work, env=env, check=True, **kwargs)


run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work, audit / "original.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-O", audit / "candidate.rs", "-o", "candidate.exe")
traces = {}
for mode, nat64, private, ipv4 in product(range(3), (0, 1), (0, 1), (0, 1)):
    traces[f"route-{mode}-{nat64}-{private}-{ipv4}"] = f"1 0 48010 0 {mode} {nat64} {private} {ipv4}"
for port, failures in product((48010, 46663), range(4)):
    if port == 48010 and failures == 0:
        continue  # Covered by the route cases.
    traces[f"resolve-{port}-{failures}"] = f"1 0 {port} {failures} 2 0 1 1"
for phase in (1, 3, 4, 5, 8, 9, 10, 11):
    traces[f"rollback-reconnect-{phase}"] = f"3 {phase} 48010 1 2 0 1 1 0 46663 0 2 0 0 0 0 48010 0 0 0 1 1"
unique_traces = dict.fromkeys(traces.values())
if len(unique_traces) != len(traces):
    raise ValueError("Duplicate connection traces")
(work / "inputs.jsonl").write_text("".join(
    json.dumps({"name": name, "args": [trace]}) + "\n" for name, trace in traces.items()
))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "windows-client-connection", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text())
if result["passed"] != len(traces) or result["total"] != len(traces) or result["skipped"]:
    raise RuntimeError(f"Incomplete connection replay: {work / 'replay.json'}")
print(f"{len(traces)} matching Windows connection traces; {work / 'replay.json'}")
