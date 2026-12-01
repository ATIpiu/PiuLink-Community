"""Run the independent requests sequentially against one actual playing session."""

import argparse
import json
from pathlib import Path
import subprocess
import sys

parser = argparse.ArgumentParser()
parser.add_argument("--recording", type=Path, required=True)
parser.add_argument("--rust-anything", type=Path, required=True)
args = parser.parse_args()
work = args.recording.resolve()
reports = []
for line in (work / "inputs.jsonl").read_text().splitlines():
    case = json.loads(line)["name"]
    proc = subprocess.run(
        [
            args.rust_anything.resolve(),
            "app",
            "replay",
            ".",
            "--case",
            case,
            "--build",
            subprocess.list2cmdline([sys.executable, "probe.py"]),
            "--json",
        ],
        cwd=work,
        capture_output=True,
        timeout=15,
    )
    report = json.loads(proc.stdout)
    reports.append(report)
    if (
        proc.returncode
        or report["passed"] != 1
        or report["total"] != 1
        or report["skipped"]
    ):
        raise RuntimeError(f"Live capture mismatch: {case}")
summary = dict(
    total=len(reports),
    passed=sum(r["passed"] for r in reports),
    skipped=0,
    cases=reports,
)
(work / "replay.json").write_text(json.dumps(summary))
