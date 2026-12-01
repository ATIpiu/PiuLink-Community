"""Record legacy behavior, replay the production Rust queue, and check documented divergences."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

p = argparse.ArgumentParser()
for name in ("source", "candidate", "cxx", "rustc", "rust-anything", "output"):
    p.add_argument("--" + name, type=Path, required=True)
a = p.parse_args()
audit = Path(__file__).resolve().parent
a.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="queue-pressure-", dir=a.output)).resolve()
env = dict(os.environ, PATH=str(a.cxx.resolve().parent) + os.pathsep + os.environ.get("PATH", ""))

def run(*cmd, **kwargs):
    cwd = kwargs.pop("cwd", work)
    return subprocess.run(cmd, cwd=cwd, env=env, check=True, **kwargs)

run(a.cxx.resolve(), "-std=c++20", "-O2", "-static", "-pthread", "-I", a.source.resolve(),
    audit / "original.cpp", "-o", "original.exe")
module = (a.candidate.resolve() / "src/capture_queue.rs").resolve().as_posix()
candidate_src = work / "candidate.rs"
candidate_src.write_text(
    (audit / "candidate.rs").read_text(encoding="utf-8").replace("../../src/capture_queue.rs", module),
    encoding="utf-8",
)
run(a.rustc.resolve(), "--edition=2021", "-A", "dead_code", "-O", candidate_src, "-o", "candidate.exe")

# Only these cases represent unchanged behavior and are replayed for equivalence.
matching = ["normal", "timeout-empty", "timeout-data", "close-empty", "stop-empty"]
legacy_divergences = [
    *(f"capacity-{n}" for n in (1, 2, 3, 8, 32)), "stop-pending", "saturation-key", "close-backlog",
]
tool = a.rust_anything.resolve()
def record(name, cases):
    folder = work / name
    folder.mkdir(parents=True, exist_ok=True)
    path = folder / "inputs.jsonl"
    path.write_text("".join(json.dumps({"name": c, "args": [c]}) + "\n" for c in cases), encoding="utf-8")
    run(tool, "app", "record", ".", "--name", name, "--no-traps", "--inputs", path.name, "--", str(work / "original.exe"), cwd=folder)

record("queue-pressure-matching", matching)
with (work / "matching-replay.json").open("w", encoding="utf-8") as report:
    run(tool, "app", "replay", ".", "--build", str(work / "candidate.exe"), "--json", stdout=report, cwd=work / "queue-pressure-matching")
result = json.loads((work / "matching-replay.json").read_text(encoding="utf-8"))
if result["passed"] != len(matching) or result["total"] != len(matching) or result["skipped"]:
    raise RuntimeError(f"incomplete legacy equivalence replay: {result}")

# Keep original saturation/close observations in RustAnything's recorded app.
record("queue-pressure-divergences", legacy_divergences)
outputs = {}
for case in legacy_divergences:
    outputs[case] = run(str(work / "original.exe"), case, capture_output=True, text=True).stdout.strip()
(work / "legacy-divergence-outputs.json").write_text(json.dumps(outputs, indent=2) + "\n", encoding="utf-8")

# Production-specific pressure and close outcomes are explicit, frozen expectations.
production = {}
for case in ("overflow-key", "close-backlog"):
    production[case] = run(str(work / "candidate.exe"), case, capture_output=True, text=True).stdout.strip()
expected = {
    "overflow-key": "request=1;key=4;gap=4;after=5;fifo=1",
    "close-backlog": "items=0,1;closed=1",
}
if production != expected:
    raise RuntimeError(f"production divergence contract changed: {production!r}")
(work / "production-divergence-outputs.json").write_text(json.dumps(production, indent=2) + "\n", encoding="utf-8")
print(f"legacy replay {result['passed']}/{result['total']}; divergence checks {len(expected)}/{len(expected)}")
print(work / "matching-replay.json")
