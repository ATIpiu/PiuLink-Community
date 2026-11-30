"""Replay pinned native Sunshine listener and address advertisements against the Rust Host."""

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
    for name in ("source", "enet", "boost", "cxx", "cargo", "rust-anything", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    here = Path(__file__).resolve().parent
    host = here.parents[1]
    config = (args.source / "src/config.cpp").read_text(encoding="utf-8")
    network = (args.source / "src/network.cpp").read_text(encoding="utf-8")
    nvhttp = (args.source / "src/nvhttp.cpp").read_text(encoding="utf-8")
    enet = subprocess.check_output(
        ["git", "-C", args.enet, "show", "c7353c059373f8d3fc83d451f8f1a477be3dc94e:win32.c"],
        text=True,
    )
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="dual-stack-", dir=args.output)).resolve()

    def write(name, data):
        (work / name).write_text(data, encoding="utf-8")

    def run(*cmd, **kwargs):
        return subprocess.run(cmd, cwd=work, check=True, **kwargs)

    start = config.index("  void string_f(")
    end = config.index("  template<typename", start)
    restricted = config.index("  void string_restricted_f(")
    next_function = config.index("  void string_list_f(", restricted)
    write("config.inc", config[start:end] + config[restricted:next_function])
    start = network.index("  af_e af_from_enum_string(")
    end = network.index("  int encryption_mode_for_address(", start)
    write("network.inc", network[start:end])
    start = nvhttp.index("    if (local_endpoint.address().is_v6()")
    end = nvhttp.index("\n\n", start)
    write("local_ip.inc", nvhttp[start:end])
    start = enet.index("int\nenet_address_set_host (")
    end = enet.index("int\nenet_socket_get_address (", start)
    write("udp_bind.inc", enet[start:end])
    run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-D_WIN32_WINNT=0x0A00",
        "-I", work, "-I", args.boost.resolve(), "-o", "original.exe", here / "original.cpp",
        "-lws2_32", "-lmswsock",
        env=dict(os.environ, PATH=f"{args.cxx.resolve().parent}{os.pathsep}{os.environ['PATH']}"))

    listener = (host / "src/listener.rs").as_posix()
    engine_config = (host / "src/engine_config.rs").as_posix()
    candidate = (here / "candidate.rs").as_posix()
    write("main.rs", f'#[path = r"{engine_config}"] mod engine_config;\n'
          f'mod listener {{ include!(r"{listener}"); include!(r"{candidate}"); }}\n'
          "fn main() { listener::replay(); }\n")
    manifest = (host / "Cargo.toml").read_text(encoding="utf-8").splitlines()
    dependencies = "\n".join(line for line in manifest
                             if line.startswith(("anyhow =", "socket2 =", "serde_json =")))
    write("Cargo.toml", '[package]\nname = "candidate"\nversion = "0.1.0"\nedition = "2021"\n'
          '[[bin]]\nname = "candidate"\npath = "main.rs"\n[dependencies]\n' + dependencies + "\n")
    run(args.cargo.resolve(), "build", "--offline", "--release")
    shutil.copy2(work / "target/release/candidate.exe", work)

    cases = [["bind", family, address] for family, address in product(
        ("-", "ipv4", "both", "invalid", "IPV4"),
        ("-", "127.0.0.1", "::1", "0.0.0.0", "::", "::ffff:127.0.0.1", "invalid"),
    )]
    cases += [["advertise", address] for address in (
        "127.0.0.1", "192.0.2.8", "255.255.255.255", "0.0.0.0",
        "::ffff:127.0.0.1", "::ffff:192.0.2.8", "::1", "::",
        "2001:db8::4", "fe80::1234%11", "fe80::1234%12",
    )]
    write("inputs.jsonl", "".join(json.dumps({"name": f"endpoint-{i}", "args": case}) + "\n"
                                 for i, case in enumerate(cases)))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-host-dual-stack",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    result = json.loads(report.read_text(encoding="utf-8"))
    counts = result["passed"], result["total"], result["skipped"]
    assert counts == (len(cases), len(cases), 0), (counts, report)
    print(f"{len(cases)} matching native Windows listener and endpoint traces at {report}")


if __name__ == "__main__":
    main()
