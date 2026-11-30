"""Replay Sunshine's Windows browse handler with synthetic directories."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from urllib.parse import urlencode


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("source", "json-include", "cxx", "cargo", "rust-anything", "output"):
        parser.add_argument("--" + key, type=Path, required=True)
    args = parser.parse_args()
    audit = Path(__file__).resolve().parent
    host = audit.parents[1]
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="admin-browse-", dir=args.output)).resolve()
    compiler = args.cxx.resolve()
    env = dict(os.environ, PATH=str(compiler.parent) + os.pathsep + os.environ["PATH"])

    def run(*command, **options):
        return subprocess.run(command, cwd=work, env=env, check=True, **options)

    def write(name, data):
        (work / name).write_text(data, encoding="utf-8")

    source = (args.source / "src/confighttp.cpp").read_text(encoding="utf-8")

    def extract(begin, end):
        start = source.index(begin)
        return source[start:source.index(end, start + len(begin))]

    write("browse.inc", extract("  void send_response(", "\n  /**")
          + extract("  void bad_request(", "\n  /**")
          + extract("  bool is_browsable_executable(", "  void start()"))
    simple_web = args.source.resolve() / "third-party/Simple-Web-Server"
    run(compiler, "-std=c++20", "-O2", "-static", "-I", args.json_include.resolve(),
        "-I", simple_web, "-iquote", work, audit / "original.cpp", "-o", "original.exe")

    src = work / "src"
    src.mkdir()
    shutil.copyfile(audit / "candidate.rs", src / "main.rs")
    shutil.copyfile(host / "src/admin_browse.rs", src / "admin_browse.rs")
    write("Cargo.toml", """[package]
name = "admin-browse-audit"
version = "0.0.0"
edition = "2021"

[workspace]

[dependencies]
form_urlencoded = "1"
serde_json = "1"
windows-sys = { version = "0.61", features = ["Win32_Storage_FileSystem"] }
""")
    run(args.cargo.resolve(), "build", "--offline")
    shutil.copyfile(work / "target/debug/admin-browse-audit.exe", work / "candidate.exe")

    fixture = work / "fixture"
    programs = fixture / "A + Programs"
    empty = fixture / "empty"
    unicode = fixture / "游戏 + Tools"
    alias = fixture / "Junction"
    for path in (programs / "aDir", programs / "Zdir", empty, unicode):
        path.mkdir(parents=True)
    (unicode / "工具.Exe").write_bytes(b"Unicode fixture")
    subprocess.run(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
        "New-Item -ErrorAction Stop -ItemType Junction -Path $env:PIULINK_TEST_JUNCTION "
        "-Target $env:PIULINK_TEST_JUNCTION_TARGET | Out-Null"],
        env=dict(env, PIULINK_TEST_JUNCTION=str(alias), PIULINK_TEST_JUNCTION_TARGET=str(unicode)),
        cwd=work, check=True)
    for name in ("alpha.COM", "bravo.ps1", "charlie.bat", "dELTA.ExE", "Echo.cmd",
                 "Zed.txt", "no_extension", "zeta.txt.exe.txt"):
        (programs / name).write_bytes(b"sandbox fixture")
    fixtures = {
        "root-default": "",
        "root-empty": "path=",
        "root-slash": "path=%2F",
        "root-backslash": "path=%5C",
        "root-executable-filter": "type=executable",
        "dir-all": urlencode({"path": programs}),
        "dir-any": urlencode({"path": programs, "type": "any"}),
        "dir-empty-type": urlencode({"path": programs, "type": ""}),
        "dir-directory": urlencode({"path": programs, "type": "directory"}),
        "dir-executable": urlencode({"path": programs, "type": "executable"}),
        "dir-file": urlencode({"path": programs, "type": "file"}),
        "dir-unknown-type": urlencode({"path": programs, "type": "other"}),
        "dir-uppercase-keys": urlencode({"PaTh": programs, "TyPe": "executable"}),
        "dir-trailing-slash": urlencode({"path": str(programs) + "\\"}),
        "dir-forward-slashes": urlencode({"path": programs.as_posix()}),
        "dir-dot-components": urlencode({"path": str(programs) + "\\aDir\\..\\."}),
        "dir-empty": urlencode({"path": empty}),
        "dir-utf8": urlencode({"path": unicode, "type": "executable"}),
        "dir-junction": urlencode({"path": alias}),
        "invalid-bare-drive": urlencode({"path": fixture.drive}),
        "existing-file-parent": urlencode({"path": programs / "Zed.txt", "type": "executable"}),
        "missing-child-parent": urlencode({"path": programs / "missing", "type": "directory"}),
        "missing-child-extra": urlencode({"path": programs / "missing/extra"}),
        "relative": urlencode({"path": programs.name}),
        "relative-dot": urlencode({"path": "."}),
        "relative-missing": urlencode({"path": "missing"}),
        "relative-dot-missing": urlencode({"path": "./missing"}),
        "relative-missing-child": urlencode({"path": programs.name + "/missing"}),
        "relative-missing-extra": urlencode({"path": programs.name + "/missing/extra"}),
    }
    rows = [{"name": name, "args": [str(fixture), query]} for name, query in fixtures.items()]
    write("inputs.jsonl", "".join(json.dumps(row) + "\n" for row in rows))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-host-admin-browse",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    result = json.loads(report.read_text(encoding="utf-8"))
    assert (result["passed"], result["total"], result["skipped"]) == (len(rows), len(rows), 0), report
    print(f"{len(rows)} matching browse responses at {report}")


if __name__ == "__main__":
    main()
