"""Replay Windows Sunshine's reset response and active persistence semantics."""
import argparse
from itertools import product
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def section(source, start, end):
    first = source.index(start)
    return source[first:source.index(end, first + len(start))]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("source", "libdisplaydevice", "cxx", "cargo", "rust-anything", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    audit = Path(__file__).resolve().parent
    host = audit.parents[1]
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="display-reset-", dir=args.output)).resolve()
    cxx = args.cxx.resolve()
    env = dict(os.environ, PATH=str(cxx.parent) + os.pathsep + os.environ["PATH"])

    def run(*command, **kwargs):
        return subprocess.run(command, cwd=work, check=True, env=env, **kwargs)

    def read(path):
        return path.read_text(encoding="utf-8")

    def write(name, value):
        (work / name).write_text(value, encoding="utf-8")

    # The local libdisplaydevice checkout must be the submodule revision pinned by Sunshine.
    entry = subprocess.check_output(
        ["git", "-C", str(args.source), "ls-tree", "HEAD", "third-party/libdisplaydevice"], text=True
    ).split()[2]
    head = subprocess.check_output(["git", "-C", str(args.libdisplaydevice), "rev-parse", "HEAD"], text=True).strip()
    assert entry == head
    library = args.libdisplaydevice / "src"
    http = read(args.source / "src/confighttp.cpp")
    display = read(args.source / "src/display_device.cpp")
    clear = read(library / "common/file_settings_persistence.cpp")
    state = read(library / "windows/persistent_state.cpp")
    manager = read(library / "windows/settings_manager_general.cpp")
    write("http.inc", section(http, "  void resetDisplayDevicePersistence", "\n  /**"))
    write("display.inc",
          section(clear, "  bool FileSettingsPersistence::clear()", "}  // namespace")
          + section(state, "  bool PersistentState::persistState(", "}  // namespace")
          + section(manager, "  bool SettingsManager::resetPersistence()", "}  // namespace")
          + section(display, "  bool reset_persistence()", "  EnumeratedDeviceList enumerate_devices("))
    run(cxx, "-std=c++20", "-O2", "-static", "-I", work, audit / "original.cpp", "-o", "original.exe")
    shutil.copyfile(audit / "candidate.rs", work / "candidate.rs")
    shutil.copyfile(host / "src/display_persistence.rs", work / "display_persistence.rs")
    write("Cargo.toml", """[package]
name = "candidate"
version = "0.0.0"
edition = "2024"
[[bin]]
name = "candidate"
path = "candidate.rs"
[dependencies]
uuid = { version = "=1.29.3", features = ["v4"] }
windows-sys = { version = "=0.61.2", features = ["Win32_Storage_FileSystem", "Win32_Security"] }
""")
    run(args.cargo.resolve(), "build", "--offline", "--target-dir", "target")
    shutil.copyfile(work / "target/debug/candidate.exe", work / "candidate.exe")

    rows = []
    for present, locked, authenticated, csrf in product((False, True), repeat=4):
        if locked and not present:
            continue
        name = "-".join(("present" if present else "absent", "locked" if locked else "unlocked",
                         "authenticated" if authenticated else "unauthenticated", "csrf" if csrf else "rejected"))
        rows.append({"name": name, "args": [str(x).lower() for x in (present, locked, authenticated, csrf)]})
    write("inputs.jsonl", "".join(json.dumps(row) + "\n" for row in rows))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-display-persistence",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    result = json.loads(read(report))
    assert (result["passed"], result["total"], result["skipped"]) == (len(rows), len(rows), 0), report
    print(f"{len(rows)} matching reset responses and active-path results at {report}")


if __name__ == "__main__":
    main()
