"""Replay pinned native Sunshine listener and address advertisements against the Rust Host."""

import argparse
from itertools import product
from ipaddress import ip_address
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from urllib.parse import urlsplit

SUNSHINE = "14ffa6fdaa53f7b51512be2b3d24f3939695403c"
ENET = "c7353c059373f8d3fc83d451f8f1a477be3dc94e"


def pinned(repo, commit, path):
    return subprocess.check_output(
        ["git", "-C", repo, "show", f"{commit}:{path}"], encoding="utf-8"
    )


def address_key(text):
    address = ip_address(text)
    mapped = getattr(address, "ipv4_mapped", None)
    if mapped is not None:
        address = mapped
    return address.version, address.packed, int(getattr(address, "scope_id", None) or 0)


def check_endpoint(line, literal):
    family, normalized, local_ip, endpoint = line.split()
    expected = address_key(literal)
    assert family == f"v{expected[0]}" and ip_address(normalized).version == expected[0]
    assert address_key(normalized) == expected
    assert local_ip == (str(ip_address(expected[1])) if expected[0] == 4 else "127.0.0.1")
    assert endpoint == (f"[{normalized}]:48010" if expected[0] == 6 else f"{normalized}:48010")
    url = urlsplit(f"rtspenc://{endpoint}")
    assert url.port == 48010 and address_key(url.hostname) == expected
    return normalized


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("source", "enet", "boost", "cxx", "cargo", "rust-anything", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    here = Path(__file__).resolve().parent
    host = here.parents[1]
    config = pinned(args.source, SUNSHINE, "src/config.cpp")
    network = pinned(args.source, SUNSHINE, "src/network.cpp")
    nvhttp = pinned(args.source, SUNSHINE, "src/nvhttp.cpp")
    enet = pinned(args.enet, ENET, "win32.c")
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
    # Compile the actual option parser and address predicate referenced by listener.rs
    # without pulling the full display configuration or Windows UPnP worker into replay.
    config_rs = (host / "src/engine_config.rs").read_text(encoding="utf-8")
    write("engine_config.rs", config_rs[config_rs.index("fn structured("):config_rs.index("pub fn options(")])
    upnp = (host / "src/upnp_v6.rs").read_text(encoding="utf-8")
    start = upnp.index("pub fn is_global(")
    write("upnp_v6.rs", "use std::net::Ipv6Addr;\n" + upnp[start:upnp.index("\n}", start) + 2])
    candidate = (here / "candidate.rs").as_posix()
    write("main.rs", 'mod engine_config;\nmod upnp_v6;\n'
          f'mod listener {{ include!(r"{listener}"); include!(r"{candidate}"); }}\n'
          "fn main() { listener::replay(); }\n")
    manifest = (host / "Cargo.toml").read_text(encoding="utf-8").splitlines()
    dependencies = "\n".join(line for line in manifest
                             if line.startswith(("anyhow =", "socket2 =")))
    write("Cargo.toml", '[package]\nname = "candidate"\nversion = "0.1.0"\nedition = "2021"\n'
          '[[bin]]\nname = "candidate"\npath = "main.rs"\n[dependencies]\n' + dependencies + "\n")
    run(args.cargo.resolve(), "build", "--offline", "--release", "--target-dir", work / "target")
    shutil.copy2(work / "target/release/candidate.exe", work)

    cases = [["bind", family, address] for family, address in product(
        ("-", "ipv4", "both", "invalid", "IPV4"),
        ("-", "127.0.0.1", "::1", "0.0.0.0", "::", "::ffff:127.0.0.1", "invalid"),
    )]
    cases += [["advertise", address] for address in (
        "127.0.0.1", "192.0.2.8", "255.255.255.255", "0.0.0.0",
        "::ffff:127.0.0.1", "::ffff:192.0.2.8", "::1", "::",
        "2001:db8::4", "fe80::1234%11", "fe80::1234%12",
        "::ffff:c000:0208", "::ffff:0.0.0.0", "::ffff:255.255.255.255",
        "::ffff:192.0.2.8%11", "fe80:0:0:0:0:0:0:1%0", "fe80::1%4294967295",
        "2001:0DB8:0000:0000:0000:0000:0000:0001", "ff02::1%12",
        "2001:db8:0:0:1:0:0:1", "::2", "::ffff", "::ffff:0:0",
        "::ffff:0:0:1", "64:ff9b::192.0.2.8",
    )]
    # Winsock prints dotted tails in these IPv6 formats. Rust uses hex groups.
    # Record the exact allowed pairs, then independently parse both outputs.
    spellings = {
        "::192.0.2.8": ("::192.0.2.8", "::c000:208"),
        "::192.0.2.8%11": ("::192.0.2.8%11", "::c000:208%11"),
        "::ffff:0:c000:208": ("::ffff:0:192.0.2.8", "::ffff:0:c000:208"),
        "2001:db8:1:1:0:5efe:c000:208": ("2001:db8:1:1:0:5efe:192.0.2.8", "2001:db8:1:1:0:5efe:c000:208"),
        "fe80::200:5efe:c000:208%11": ("fe80::200:5efe:192.0.2.8%11", "fe80::200:5efe:c000:208%11"),
    }
    cases += [["advertise", address] for address in spellings]
    cases += [["accepted", address] for address in ("127.0.0.1", "::1")]
    write("inputs.jsonl", "".join(json.dumps({"name": f"endpoint-{i}", "args": case}) + "\n"
                                 for i, case in enumerate(cases)))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-host-dual-stack",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        replay = subprocess.run([tool, "app", "replay", ".", "--build", "./candidate.exe", "--json"],
                                cwd=work, stdout=output)
    result = json.loads(report.read_text(encoding="utf-8"))
    counts = result["passed"], result["total"], result["skipped"]
    assert replay.returncode == 1 and counts == (len(cases) - len(spellings), len(cases), 0), (counts, report)
    assert sorted(row["args"] for row in result["failures"]) == sorted(["advertise", addr] for addr in spellings)
    for mode, *params in cases:
        if mode == "bind":
            continue
        literal, = params
        observed = []
        for program in ("original.exe", "candidate.exe"):
            lines = run(work / program, mode, literal, text=True, capture_output=True).stdout.splitlines()
            assert len(lines) == (2 if mode == "accepted" else 1)
            observed.append([check_endpoint(line, literal) for line in lines])
        if literal in spellings:
            assert (observed[0][0], observed[1][0]) == spellings[literal]
    write("confirmed-spellings.json", json.dumps(spellings, indent=2))
    print(f"{counts[0]}/{len(cases)} identical traces; {len(spellings)} verified IPv6 spelling pairs at {report}")


if __name__ == "__main__":
    main()
