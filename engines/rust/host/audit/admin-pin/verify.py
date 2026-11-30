"""Replay the pinned Sunshine PIN handler and completion selection with synthetic held responses."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("source", "json-include", "cxx", "cargo", "rust-anything", "output"):
        parser.add_argument("--" + key, required=True, type=Path)
    args = parser.parse_args()
    audit = Path(__file__).resolve().parent
    compiler = args.cxx.resolve()
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="admin-pin-", dir=args.output)).resolve()
    env = dict(os.environ, PATH=str(compiler.parent) + os.pathsep + os.environ["PATH"])

    def run(*command, **options):
        return subprocess.run(command, cwd=work, env=env, check=True, **options)

    def write(name, data):
        (work / name).write_text(data, encoding="utf-8")

    def extract(file, begin, end):
        source = (args.source / "src" / file).read_text(encoding="utf-8")
        start = source.index(begin)
        return source[start:source.index(end, start + len(begin))]

    write("pin.inc", extract("nvhttp.cpp", "  bool pin(", "\n  template<class T>"))
    write("save.inc", "".join(extract("confighttp.cpp", "  void " + func + "(", "\n  /**")
                               for func in ("send_response", "bad_request", "savePin")))
    run(compiler, "-std=c++23", "-O2", "-static-libgcc", "-static-libstdc++",
        "-I", args.json_include.resolve(), "-iquote", work, audit / "original.cpp", "-o", "original.exe")
    src = work / "src"
    src.mkdir()
    shutil.copyfile(audit / "candidate.rs", src / "main.rs")
    shutil.copyfile(audit.parents[1] / "src/admin_pin.rs", src / "admin_pin.rs")
    write("Cargo.toml", """[package]
name = "admin-pin-audit"
version = "0.0.0"
edition = "2021"

[workspace]

[dependencies]
anyhow = "1"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
zeroize = { version = "1", features = ["derive"] }
""")
    run(args.cargo.resolve(), "build", "--offline")
    shutil.copyfile(work / "target/debug/admin-pin-audit.exe", work / "candidate.exe")

    body = {"pin": "1234", "name": "Lab 审核"}
    fixtures = [
        ("held-http", "http", body),
        ("held-https", "https", body),
        ("installed-gate", "gated", body),
        ("no-request", "idle", body),
        ("expired", "expired", body),
        ("consume-once", "repeat", body),
        ("missing-responder", "gone", body),
        ("explicit-empty-name", "http", {"pin": "9999", "name": ""}),
        ("default-name", "http", {"pin": "0000"}),
        ("non-json", "http", "{"),
        ("missing-pin", "http", {"name": "Lab"}),
        ("wrong-pin-type", "http", {"pin": 1234}),
        ("wrong-name-type", "http", {"pin": "1234", "name": 7}),
        ("non-numeric", "http", {"pin": "four"}),
    ]
    rows = []
    for name, mode, request in fixtures:
        path = work / (name + ".json")
        path.write_text(request if isinstance(request, str) else json.dumps(request), encoding="utf-8")
        rows.append({"name": name, "args": [mode, str(path)]})
    write("inputs.jsonl", "".join(json.dumps(row) + "\n" for row in rows))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-admin-pin", "--inputs", "inputs.jsonl",
        "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as out:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=out)
    result = json.loads(report.read_text(encoding="utf-8"))
    assert (result["passed"], result["total"], result["skipped"]) == (len(rows), len(rows), 0), report

    for sample, original_code, original_accept in [
        ({"pin": "123"}, 200, False),
        ({"pin": "001a"}, 200, False),
        ({"pin": "1234", "name": "a" * 321}, 200, True),
    ]:
        path = work / "strict.json"
        path.write_text(json.dumps(sample), encoding="utf-8")
        previous = json.loads(run(work / "original.exe", "http", path, capture_output=True).stdout)
        current = json.loads(run(work / "candidate.exe", "http", path, capture_output=True).stdout)
        assert (previous["code"], previous["status"]) == (original_code, original_accept)
        assert (current["code"], current["status"], current["resumed"]) == (400, False, False)
    print(f"{len(rows)} matching replays and three explicit input-validation changes: {report}")


if __name__ == "__main__":
    main()
