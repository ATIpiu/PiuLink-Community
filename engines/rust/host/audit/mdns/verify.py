"""Replay pinned Windows Sunshine mDNS metadata and DNS-SD operation outcomes."""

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
    network = (args.source / "src/network.cpp").read_text(encoding="utf-8")
    publisher = (args.source / "src/platform/windows/publish.cpp").read_text(encoding="utf-8")
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="mdns-", dir=args.output)).resolve()

    def write(name, data):
        (work / name).write_text(data, encoding="utf-8")

    def run(*cmd, **kwargs):
        return subprocess.run(cmd, cwd=work, check=True, **kwargs)

    start = network.index("  std::string mdns_instance_name(")
    write("instance_name.inc", network[start:network.index("}  // namespace net", start)])
    start = publisher.index("  VOID WINAPI register_cb(")
    write("publisher.inc", publisher[start:publisher.index("  class mdns_registration_t", start)])
    run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work, "-o", "original.exe",
        here / "original.cpp",
        env=dict(os.environ, PATH=f"{args.cxx.resolve().parent}{os.pathsep}{os.environ['PATH']}"))
    source = (host / "src/mdns.rs").as_posix()
    addresses = (host / "src/windows_addresses.rs").as_posix()
    candidate = (here / "candidate.rs").as_posix()
    write("main.rs", f'mod windows_addresses {{ include!(r"{addresses}"); }}\n'
          f'mod mdns {{ include!(r"{source}"); include!(r"{candidate}"); }}\n'
          "fn main() { mdns::replay(); }\n")
    manifest = (host / "Cargo.toml").read_text(encoding="utf-8").splitlines()
    deps = next(line for line in manifest if line.startswith("windows-sys ="))
    write("Cargo.toml", '[package]\nname = "candidate"\nversion = "0.1.0"\nedition = "2021"\n'
          '[[bin]]\nname = "candidate"\npath = "main.rs"\n[dependencies]\n' + deps + "\n")
    run(args.cargo.resolve(), "build", "--offline", "--release")
    shutil.copy2(work / "target/release/candidate.exe", work)

    cases = list(product(
        ("", "A", "Host-07", "Host 20", "Early.stop", "Bad:label", "_label", "A" * 64,
         "A" * 62 + ".B", "A" * 63 + ".B", "主机", "Host 中文", "A" * 62 + "文"),
        (47989, 49153),
        ("ok", "start-error", "callback-error", "missing-instance", "remove-error", "remove-callback-error"),
    ))
    write("inputs.jsonl", "".join(json.dumps({"name": f"mdns-{i}", "args": ["x" + name.encode().hex(), str(port), mode]}) + "\n"
                                 for i, (name, port, mode) in enumerate(cases)))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-host-mdns",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    result = json.loads(report.read_text(encoding="utf-8"))
    counts = result["passed"], result["total"], result["skipped"]
    assert counts == (len(cases), len(cases), 0), (counts, report)
    print(f"{len(cases)} matching native Windows mDNS traces at {report}")


if __name__ == "__main__":
    main()
