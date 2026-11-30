"""Replay Windows Sunshine's log response over synthetic diagnostics."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("source", "cxx", "rustc", "rust-anything", "output"):
        parser.add_argument("--" + key, type=Path, required=True)
    args = parser.parse_args()
    audit = Path(__file__).resolve().parent
    host = audit.parents[1]
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="admin-logs-", dir=args.output)).resolve()
    compiler = args.cxx.resolve()
    env = dict(os.environ, PATH=str(compiler.parent) + os.pathsep + os.environ["PATH"])

    def run(*command, **options):
        return subprocess.run(command, cwd=work, env=env, check=True, **options)

    def write(name, data):
        (work / name).write_text(data, encoding="utf-8")

    def extract(file, begin, end):
        source = (args.source / "src" / file).read_text(encoding="utf-8")
        start = source.index(begin)
        return source[start:source.index(end, start + len(begin))]

    write("read_file.inc", extract("file_handler.cpp", "  std::string read_file(", "  int write_file("))
    write("logs.inc", extract("confighttp.cpp", "  void getLogs(", "\n  /**"))
    simple_web = args.source.resolve() / "third-party/Simple-Web-Server"
    run(compiler, "-std=c++20", "-O2", "-static", "-I", simple_web,
        "-iquote", work, audit / "original.cpp", "-o", "original.exe")
    shutil.copyfile(audit / "candidate.rs", work / "candidate.rs")
    shutil.copyfile(host / "src/diagnostics.rs", work / "diagnostics.rs")
    run(args.rustc.resolve(), "--edition=2021", "-O", "candidate.rs", "-o", "candidate.exe")

    messages = {
        "a": "WARN Audio output recovery failed", "u": "WARN UPnP worker unavailable",
        "d": "WARN Windows discovery unavailable", "r": "INFO Host listeners ready",
        "v": "INFO Video encoder available", "x": "WARN Video encoder unavailable",
        "n": "INFO RTSP negotiation started", "p": "INFO RTSP negotiation accepted",
        "f": "INFO First video frame sent", "e": "INFO Media session ended",
        "s": "INFO Session ended before media negotiation", "z": "WARN Session failed",
    }
    cases = {
        "missing-log": "",
        "empty-log": "",
        "startup": "rv",
        "degraded-startup": "audrx",
        "first-frame-and-end": "rvnpfe",
        "negotiation-ended": "rvns",
        "session-failed": "rvnpz",
        "bounded-window-full": "r" + "npfe" * 63 + "nfe",
        "recovered-worker-history": "rvnpfe|rxn",
        "rotated-worker-history": "rv" + "npfe" * 63 + "|rxnfe",
    }
    rows = []
    for name, events in cases.items():
        fixture = work / f"{name}.log"
        if name != "missing-log":
            lines = [f"[+{i} ms] {messages[event]}\r\n"
                     for worker in events.split("|") for i, event in enumerate(worker)]
            fixture.write_bytes("".join(lines[-256:]).encode())
        rows.append({"name": name, "args": [str(fixture), events]})

    write("inputs.jsonl", "".join(json.dumps(row) + "\n" for row in rows))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-host-admin-logs",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    result = json.loads(report.read_text(encoding="utf-8"))
    assert (result["passed"], result["total"], result["skipped"]) == (len(rows), len(rows), 0), report

    # The original reads an unbounded log file. Independently verify the
    # bounded Rust view retains exactly the newest complete entries.
    events = "r" + "n" * 300
    snapshot = run(work / "candidate.exe", "unused", events, text=True, capture_output=True).stdout
    expected = [f"[+{i} ms] INFO RTSP negotiation started" for i in range(len(events) - 256, len(events))]
    assert snapshot.split("\n\n", 1)[1].splitlines() == expected
    print(f"{len(rows)} matching log responses and a bounded-buffer check at {report}")


if __name__ == "__main__":
    main()
