"""Replay Sunshine's pinned single-account CSRF issuance, rotation and validation."""

import argparse
from itertools import product
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("source", "cxx", "cargo", "rust-anything", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    here = Path(__file__).resolve().parent
    host = here.parents[1]
    native = (args.source / "src/confighttp.cpp").read_text(encoding="utf-8")
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="csrf-", dir=args.output)).resolve()

    def write(name, data):
        (work / name).write_text(data, encoding="utf-8")

    def run(*cmd, **kwargs):
        return subprocess.run(cmd, cwd=work, check=True, **kwargs)

    constants = native[native.index("  struct csrf_token_t"):native.index("\n\n", native.index("  constexpr auto CSRF_TOKEN_LIFETIME"))]
    start = native.index("  std::string generate_csrf_token(")
    end = native.index("  bool validate_csrf_token(", start)
    functions = native[start:end]
    assert functions.count("std::chrono::steady_clock::now()") == 2
    write("original.inc", constants + "\n" + functions.replace("std::chrono::steady_clock::now()", "fixture_now()"))
    run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work, "-o", "original.exe", here / "original.cpp",
        env=dict(os.environ, PATH=f"{args.cxx.resolve().parent}{os.pathsep}{os.environ['PATH']}"))
    source = (host / "src/admin_csrf.rs").as_posix()
    candidate = (here / "candidate.rs").as_posix()
    write("main.rs", f'mod csrf {{ include!(r"{source}"); include!(r"{candidate}"); }}\n'
          "fn main() { csrf::replay(); }\n")
    manifest = (host / "Cargo.toml").read_text(encoding="utf-8").splitlines()
    deps = "\n".join(line for line in manifest
                     if line.startswith(("rand =", "serde_json =", "sha2 =", "subtle =", "zeroize =")))
    write("Cargo.toml", '[package]\nname = "candidate"\nversion = "0.1.0"\nedition = "2021"\n'
          '[[bin]]\nname = "candidate"\npath = "main.rs"\n[dependencies]\n' + deps + "\n")
    run(args.cargo.resolve(), "build", "--offline", "--release")
    shutil.copy2(work / "target/release/candidate.exe", work)

    def issue(time, label):
        return ["issue", str(time), "qa", label]

    def check(time, account, supplied):
        return ["check", str(time), account, supplied]

    cases = []
    for account, token in product(("qa", "other"), ("-", "A" * 32, "B" * 32, "A" * 31)):
        cases.append(check(0, account, token))
        for elapsed in (0, 3599999, 3600000, 3600001, 3600010):
            cases.append(issue(3, "A") + check(3 + elapsed, account, token) + check(4 + elapsed, account, token))
        for rotation in (4, 3600003, 3600004):
            cases.append(issue(3, "A") + issue(rotation, "B") + check(rotation, account, token))
    write("inputs.jsonl", "".join(json.dumps({"name": f"csrf-{i}", "args": case}) + "\n"
                                 for i, case in enumerate(cases)))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-host-admin-csrf",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    result = json.loads(report.read_text(encoding="utf-8"))
    counts = result["passed"], result["total"], result["skipped"]
    assert counts == (len(cases), len(cases), 0), (counts, report)
    print(f"{len(cases)} matching native Windows CSRF traces at {report}")


if __name__ == "__main__":
    main()
