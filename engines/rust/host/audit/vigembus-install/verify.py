"""Extract and replay the pinned ViGEmBus response handler with an inert command mock."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


def run(command, *, cwd=None, env=None):
    subprocess.run(command, cwd=cwd, env=env, check=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--source", type=Path, required=True, help="pinned Sunshine checkout")
    parser.add_argument("--scratch", type=Path, required=True, help="runtime output, outside accepted-main")
    parser.add_argument("--vcvars", type=Path, required=True)
    parser.add_argument("--json-include", type=Path, required=True)
    parser.add_argument("--cargo", type=Path, required=True)
    parser.add_argument("--rust-anything", type=Path, required=True)
    args = parser.parse_args()
    here = Path(__file__).resolve().parent
    args.scratch.mkdir(parents=True, exist_ok=True)
    scratch = Path(tempfile.mkdtemp(prefix="vigembus-replay-", dir=args.scratch)).resolve()

    pinned = (args.source / "src/confighttp.cpp").read_text(encoding="utf-8")
    start = pinned.index("  void installViGEmBus(")
    end = pinned.index("\n  }", start) + len("\n  }")
    handler = pinned[start:end].replace("  void installViGEmBus", "void installViGEmBus", 1)
    (scratch / "handler.inc").write_text(handler + "\n", encoding="utf-8")

    exe = scratch / "original.exe"
    build_cmd = scratch / "build-original.cmd"
    build_cmd.write_text(
        f'@call "{args.vcvars.resolve()}" >nul\n'
        '@if errorlevel 1 exit /b 1\n'
        f'@cl /nologo /std:c++20 /EHsc /MD /I "{args.json_include.resolve()}" /I "{scratch}" '
        f'/Fe"{exe}" /Fo"{scratch / "original.obj"}" "{here / "original.cpp"}"\n',
        encoding="utf-8",
    )
    run(["cmd.exe", "/d", "/c", str(build_cmd)], cwd=scratch)

    inputs = scratch / "inputs.jsonl"
    cases = []
    for mode in ("missing", "zero", "nonzero", "3010", "launch", "wait"):
        files = {} if mode == "missing" else {
            "fixture/scripts/vigembus_installer.exe": "dummy inert fixture; never executed"
        }
        cases.append({"name": f"vigembus-{mode}", "args": ["fixture", mode], "files": files})
    inputs.write_text("".join(json.dumps(case, separators=(",", ":")) + "\n" for case in cases), encoding="utf-8")

    tool = args.rust_anything.resolve()
    run([tool, "app", "record", scratch, "--no-traps", "--name",
         "piulink-vigembus-response", "--inputs", inputs, "--", exe], cwd=scratch)

    env = os.environ.copy()
    env["CARGO_TARGET_DIR"] = str(scratch / "cargo-target")
    runner = here / "runner"
    run([args.cargo.resolve(), "build", "--offline", "--locked", "--manifest-path", runner / "Cargo.toml"],
        cwd=scratch, env=env)
    candidate = scratch / "cargo-target/debug/vigembus-response-replay.exe"
    report = scratch / "differential.json"
    with report.open("w", encoding="utf-8") as out:
        subprocess.run([tool, "app", "replay", scratch, "--build", candidate, "--json"],
                       cwd=scratch, env=env, check=True, stdout=out)
    result = json.loads(report.read_text(encoding="utf-8"))
    if result.get("passed") != 6 or result.get("total") != 6 or result.get("skipped", 0) != 0:
        raise SystemExit(f"unexpected differential report: {result}")
    print(f"RustAnything differential passed 6/6; report: {report}")


if __name__ == "__main__":
    main()
