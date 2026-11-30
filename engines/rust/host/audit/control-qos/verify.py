"""Replay the pinned Sunshine ENet server's retry decision against Rust."""
import argparse
from itertools import product
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

ENET = "c7353c059373f8d3fc83d451f8f1a477be3dc94e"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("enet", "cargo", "rust-anything", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    here = Path(__file__).resolve().parent
    host = here.parents[1]
    original = subprocess.check_output(
        ["git", "-C", args.enet, "show", f"{ENET}:protocol.c"], text=True,
    )
    start = original.index("        if ((currentPeer -> state == ENET_PEER_STATE_CONNECTING")
    end = original.index("\n        }", start) + len("\n        }")
    assert "packetsLost == 3" in original[start:end]
    cl = shutil.which("cl.exe")
    if not cl:
        parser.error("Run from an x64 MSVC developer prompt.")
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="control-qos-", dir=args.output)).resolve()

    def write(name, data):
        (work / name).write_text(data, encoding="utf-8")

    def run(*cmd, **kwargs):
        return subprocess.run(cmd, cwd=work, check=True, **kwargs)

    write("fallback.inc", original[start:end] + "\n")
    run(cl, "/nologo", "/TC", "/MD", "/I", work, "/Feoriginal.exe", here / "original.c")
    source = (host / "src/control_transport.rs").as_posix()
    qos = (host / "src/traffic_qos.rs").as_posix()
    candidate = (here / "candidate.rs").as_posix()
    write("main.rs", f'#![allow(dead_code)]\n#[path = r"{qos}"] mod traffic_qos;\n'
          f'mod control {{ include!(r"{source}"); include!(r"{candidate}"); }}\n'
          "fn main() { control::replay(); }\n")
    manifest = (host / "Cargo.toml").read_text(encoding="utf-8")
    dependencies = "\n".join(line for line in manifest.splitlines()
                             if line.startswith(("rusty_enet =", "windows-sys =")))
    write("Cargo.toml", '[package]\nname = "candidate"\nversion = "0.1.0"\nedition = "2021"\n'
          '[[bin]]\nname = "candidate"\npath = "main.rs"\n[dependencies]\n' + dependencies + "\n")
    run(args.cargo.resolve(), "build", "--offline", "--release")
    shutil.copy2(work / "target/release/candidate.exe", work)

    fixtures = sorted({before + "V" * lost + after
                       for before, lost, after in product(
                           ("", "B", "BB", "VB"), range(7),
                           ("", "B", "AV", "AVVVV", "BAV", "BVBA"),
                       )} - {""})
    write("inputs.jsonl", "".join(json.dumps({"name": f"retry-{i}", "args": [trace]}) + "\n"
                                 for i, trace in enumerate(fixtures)))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-host-control-qos",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    result = json.loads(report.read_text(encoding="utf-8"))
    assert (result["passed"], result["total"], result["skipped"]) == (len(fixtures), len(fixtures), 0), report
    print(f"{len(fixtures)} matching ENet server QoS retry traces at {report}")


if __name__ == "__main__":
    main()
