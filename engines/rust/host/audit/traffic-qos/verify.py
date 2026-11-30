"""Compare original Sunshine and Rust media QoS calls against a qWAVE fixture."""
import argparse
from itertools import product
import json
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("source", "cargo", "rust-anything", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    here = Path(__file__).resolve().parent
    native = (args.source / "src/platform/windows/misc.cpp").read_text(encoding="utf-8")
    cl = shutil.which("cl.exe")
    if not cl:
        parser.error("Run from an x64 MSVC developer prompt.")
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="traffic-qos-", dir=args.output)).resolve()

    def write(name, text):
        (work / name).write_text(text, encoding="utf-8")

    def run(*cmd, **kwargs):
        return subprocess.run(cmd, cwd=work, check=True, **kwargs)

    start = native.index("  SOCKADDR_IN to_sockaddr(")
    end = native.index("  // Use UDP segmentation offload", start)
    qos = native.index("  class qos_t:", end)
    done = native.index("  int64_t qpc_counter()", qos)
    write("original.inc", native[start:end] + native[qos:done])
    write("fixture.def", "EXPORTS\nQOSCreateHandle=FixtureCreate\nQOSAddSocketToFlow=FixtureAdd\n"
          "QOSRemoveSocketFromFlow=FixtureRemove\nQOSCloseHandle=FixtureClose\n")
    run(cl, "/nologo", "/TC", "/MD", "/LD", "/Fefixture-qwave.dll", here / "mock.c",
        "/link", "/def:fixture.def", "ws2_32.lib")
    run(cl, "/nologo", "/std:c++20", "/EHsc", "/MD", "/I", work,
        "/Feoriginal.exe", here / "original.cpp", "/link", "ws2_32.lib")

    rust = (here.parents[1] / "src/traffic_qos.rs").as_posix()
    candidate = (here / "candidate.rs").as_posix()
    write("main.rs", f'mod qos {{ include!(r"{rust}"); include!(r"{candidate}"); }}\n'
          "fn main() { qos::replay(); }\n")
    write("Cargo.toml", """[package]
name = "candidate"
version = "0.1.0"
edition = "2021"
[[bin]]
name = "candidate"
path = "main.rs"
[dependencies]
windows-sys = { version = "=0.61.2", features = ["Win32_NetworkManagement_QoS", "Win32_Networking_WinSock", "Win32_System_LibraryLoader"] }
""")
    run(args.cargo.resolve(), "build", "--offline", "--release")
    shutil.copy2(work / "target/release/candidate.exe", work)

    scenarios = ((0, "none"), (1, "none"), (1, "create"), (1, "add"), (1, "remove"))
    rows = [{"name": f"{media}-{label}-{requested}-{failure}",
             "args": [media, ip, str(scope), port, str(requested), failure]}
            for media, (label, ip, scope, port), (requested, failure) in product(
                ("audio", "video"),
                (("ipv4", "192.0.2.10", 0, "40123"),
                 ("ipv6", "2001:db8::34", 0, "50234"), ("link-local", "fe80::10", 7, "65432")),
                scenarios)]
    rows.extend({"name": f"{media}-mapped-{requested}-{failure}",
                 "args": [media, "::ffff:127.0.0.1", "0", "40123", str(requested), failure]}
                for media, (requested, failure) in product(("audio", "video"), scenarios + ((1, "connect"),)))
    write("inputs.jsonl", "".join(json.dumps(row) + "\n" for row in rows))
    # On this recorder version, stderr is part of the comparison. Suppress the
    # candidate's extra close diagnostics for replay and check them separately.
    for path in ("original", "candidate"):
        write(f"{path}.cmd", f'@echo off\n"{path}.exe" %* 2>nul\nexit /b %errorlevel%\n')
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-media-qos",
        "--inputs", "inputs.jsonl", "--", "cmd.exe", "/d", "/c", "original.cmd")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "cmd.exe /d /c candidate.cmd", "--json", stdout=output)
    result = json.loads(report.read_text(encoding="utf-8"))
    assert (result["passed"], result["total"], result["skipped"]) == (len(rows), len(rows), 0), report
    for row in rows:
        request, failure = row["args"][-2:]
        result = run(work / "candidate.exe", *row["args"], text=True, capture_output=True)
        assert result.stderr.splitlines().count("closed") == (request == "1" and failure != "create")
        if "-mapped-" in row["name"]:
            assert "connectionless=1" in result.stdout
            uses_connected_peer = request == "1" and failure not in ("create", "connect")
            assert ("qwave default peer" in result.stdout) == uses_connected_peer
            if failure == "connect":
                assert "qWAVE mapped-peer connect failed:" in result.stderr
    native = {}
    for media in ("audio", "video"):
        result = run(work / "candidate.exe", media, "::ffff:127.0.0.1", "0", "0", "1", "recovery",
                     text=True, capture_output=True)
        native[media] = {"stdout": result.stdout, "stderr": result.stderr}
    write("mapped-recovery.json", json.dumps(native, indent=2) + "\n")
    print(f"{len(rows)} matching media QoS traces and handle cleanup checks: {report}")


if __name__ == "__main__":
    main()
