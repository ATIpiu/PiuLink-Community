"""Replay the compiled pinned NVIDIA power and legacy undo branches."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


def body(source, name, first_statement):
    start = source.index(first_statement, source.index(name))
    return source[start:source.index("\n  }", start)] + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("source", "cxx", "cargo", "rust-anything", "output"):
        parser.add_argument("--" + name, required=True, type=Path)
    args = parser.parse_args()
    audit = Path(__file__).resolve().parent
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="nvprefs-", dir=args.output)).resolve()
    compiler = args.cxx.resolve()
    env = dict(os.environ, PATH=str(compiler.parent) + os.pathsep + os.environ["PATH"],
               CARGO_TARGET_DIR=str(work / "target"))

    def write(file, data):
        (work / file).write_text(data, encoding="utf-8")

    def run(*command, **options):
        return subprocess.run(command, cwd=work, env=env, check=True, **options)

    source = (args.source / "src/platform/windows/nvprefs/driver_settings.cpp").read_text(encoding="utf-8")
    write("original_power.inc", body(
        source, "bool driver_settings_t::check_and_modify_application_profile",
        "    NVDRS_SETTING setting = {};",
    ))
    write("original_global.inc", body(
        source, "bool driver_settings_t::check_and_modify_global_profile",
        "    if (!get_nvprefs_options().opengl_vulkan_on_dxgi)"
    ))
    write("original_restore.inc", body(
        source, "bool driver_settings_t::restore_global_profile_to_undo",
        "    const auto &swapchain_data",
    ))
    run(compiler, "-std=c++20", "-O2", "-static", "-I", work,
        audit / "original.cpp", "-o", "original.exe")

    host = audit.parents[1] / "src/nvprefs"
    candidate = (audit / "candidate.rs").read_text(encoding="utf-8")
    candidate = candidate.replace("__POWER__", (host / "power.rs").as_posix())
    candidate = candidate.replace("__GLOBAL__", (host / "global_policy.rs").as_posix())
    candidate = candidate.replace("__UNDO__", (host / "undo.rs").as_posix())
    (work / "src").mkdir()
    write("src/main.rs", candidate)
    write("Cargo.toml", """[package]
name = "nvprefs-replay"
version = "0.0.0"
edition = "2021"

[workspace]

[dependencies]
anyhow = "1"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
""")
    run(args.cargo.resolve(), "build", "--offline", "--release")

    cases = []
    for enabled in ("0", "1"):
        for state, value in [("missing", 0), ("local", 1), ("local", 7), ("inherited", 1), ("inherited", 7)]:
            cases.append(["power", enabled, state, str(value), "none"])
    for enabled in ("0", "1"):
        for state, value in [("missing", 0), ("local", 1), ("local", 7), ("inherited", 1), ("inherited", 7)]:
            if (enabled, state, value) == ("1", "inherited", 7):
                continue
            cases.append(["global", enabled, state, str(value), "none"])
    cases.extend([
        ["undo", "0", "local", "1", "none"],
        ["undo", "1", "local", "1", "none"],
        ["undo", "1", "local", "1", "0"],
        ["undo", "1", "local", "1", "2"],
        ["undo", "1", "local", "1", "4294967295"],
        ["undo", "1", "local", "2", "0"],
        ["undo", "1", "inherited", "1", "0"],
        ["undo", "1", "missing", "0", "0"],
    ])
    write("inputs.jsonl", "".join(
        json.dumps({"name": f"nvprefs-{index:02}", "args": case}) + "\n"
        for index, case in enumerate(cases)
    ))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-nvprefs",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./target/release/nvprefs-replay.exe",
            "--json", stdout=output)
    status = json.loads(report.read_text(encoding="utf-8"))
    assert (status["passed"], status["total"], status["skipped"]) == (len(cases), len(cases), 0), report
    inherited = ["global", "1", "inherited", "7", "none"]
    old = run(work / "original.exe", *inherited, capture_output=True, text=True).stdout.strip()
    new = run(work / "target/release/nvprefs-replay.exe", *inherited,
              capture_output=True, text=True).stdout.strip()
    assert (old, new) == ("Set:1:7", "Set:1:none"), (old, new)
    write("inherited.json", json.dumps({"original": old, "rust": new}, indent=2))
    print(f"{len(cases)} matching pinned NVIDIA decisions at {report}")


if __name__ == "__main__":
    main()
