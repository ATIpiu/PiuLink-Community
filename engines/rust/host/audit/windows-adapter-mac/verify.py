"""Recompare pinned Sunshine and Rust adapter selection with read-only Windows enumeration."""

import argparse
from ipaddress import ip_address
import json
import os
from pathlib import Path
import subprocess
import tempfile

PIN = "14ffa6fdaa53f7b51512be2b3d24f3939695403c"
HOST_SRC = Path(__file__).resolve().parents[2] / "src"

parser = argparse.ArgumentParser(description=__doc__)
for argument in ("sunshine", "cargo", "rust-anything", "output"):
    parser.add_argument(f"--{argument}", type=Path, required=True)
parser.add_argument("--address", type=ip_address, action="append", required=True)
parser.add_argument("--msvc", type=Path, default=Path(r"C:\BuildTools\VC\Tools\MSVC\14.44.35207"))
parser.add_argument("--windows-sdk", type=Path, default=Path(r"C:\Program Files (x86)\Windows Kits\10"))
parser.add_argument("--sdk-version", default="10.0.26100.0")
args = parser.parse_args()

args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="adapter-mac-", dir=args.output)).resolve()
vc, sdk = args.msvc.resolve(), args.windows_sdk.resolve()
msvc_bin = vc / "bin/Hostx64/x64"
kit_lib, kit_inc = sdk / "Lib" / args.sdk_version, sdk / "Include" / args.sdk_version
env = dict(os.environ)
env["PATH"] = str(msvc_bin) + os.pathsep + env["PATH"]
env["LIB"] = os.pathsep.join(map(str, (vc / "lib/x64", kit_lib / "ucrt/x64", kit_lib / "um/x64")))


def run(*cmd, **kwargs):
    return subprocess.run(tuple(map(str, cmd)), cwd=work, env=env, check=True, text=True, **kwargs)


original = run("git", "-C", args.sunshine.resolve(), "show", f"{PIN}:src/platform/windows/misc.cpp", capture_output=True).stdout


def extract(signature):
    start = original.index(signature)
    opening = original.index("{", start)
    depth = 1
    end = opening + 1
    while depth:
        depth += (original[end] == "{") - (original[end] == "}")
        end += 1
    return original[start:end]


source = r'''
#include <winsock2.h>
#include <ws2tcpip.h>
#include <iphlpapi.h>
#include <cstdlib>
#include <cstdint>
#include <iomanip>
#include <iostream>
#include <memory>
#include <sstream>
#include <string_view>
using namespace std::literals;
struct Free { void operator()(void* p) const { std::free(p); } };
using adapteraddrs_t = std::unique_ptr<IP_ADAPTER_ADDRESSES, Free>;
std::ostringstream ignored;
#define BOOST_LOG(level) ignored
''' + "\n".join(extract(name) for name in (
    "std::string from_sockaddr(", "adapteraddrs_t get_adapteraddrs(", "std::string get_mac_address(",
)) + r'''
int main(int argc, char** argv) {
    if (argc != 4) return 2;
    const auto mac = std::string_view(argv[1]) == "paired" ? get_mac_address(argv[3]) : "00:00:00:00:00:00";
    if (mac == "00:00:00:00:00:00") {
        std::cout << "zero" << '\n';
        return 0;
    }
    std::uint64_t hash = 14695981039346656037u;
    for (unsigned char byte : mac) hash = (hash ^ byte) * 1099511628211u;
    std::cout << "match:" << hash << '\n';
}
'''
(work / "original.cpp").write_text(source, encoding="utf-8")
includes = (vc / "include", kit_inc / "ucrt", kit_inc / "shared", kit_inc / "um")
run(msvc_bin / "cl.exe", "/nologo", "/EHsc", "/std:c++20", "/MT", "/O2",
    *(f"/I{directory}" for directory in includes), "original.cpp", "/Fe:original.exe", "/link", "Iphlpapi.lib", "Ws2_32.lib")

(work / "src").mkdir()
(work / "Cargo.toml").write_text('''
[package]
name = "adapter-mac-replay"
version = "0.0.0"
edition = "2021"

[dependencies]
anyhow = "1"
socket2 = "0.6"
windows-sys = { version = "0.61", features = ["Win32_Foundation", "Win32_NetworkManagement_IpHelper",
    "Win32_NetworkManagement_Ndis", "Win32_Networking_WinSock"] }
''', encoding="utf-8")
prefix = "#![allow(dead_code)]\n" + "\n".join(
    f"#[path = {json.dumps((HOST_SRC / (name + '.rs')).as_posix())}] mod {name};"
    for name in ("listener", "adapter_mac")
)
(work / "src/main.rs").write_text(prefix + r'''
mod engine_config {
    pub fn option(_: &str, _: &str) -> Option<String> { None }
}
mod upnp_v6 {
    pub fn is_global(_: std::net::Ipv6Addr) -> bool { false }
}
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mac = adapter_mac::server_info_mac(args[1] == "paired", args[2].parse().unwrap());
    if mac == "00:00:00:00:00:00" {
        println!("zero");
        return;
    }
    let hash = mac.bytes().fold(14695981039346656037u64, |hash, byte|
        (hash ^ u64::from(byte)).wrapping_mul(1099511628211));
    println!("match:{hash}");
}
''', encoding="utf-8")
run(args.cargo.resolve(), "build", "--offline", "--release")

cases = []


def add_case(name, access, local, original_ip):
    cases.append({"name": name, "args": [access, local, original_ip]})


for index, address in enumerate(args.address):
    if getattr(address, "scope_id", None) is not None:
        parser.error("pass unscoped addresses for pinned parity replay")
    ip = str(address)
    add_case(f"paired-{index}", "paired", ip, ip)
    add_case(f"plaintext-{index}", "plaintext", ip, ip)
    if address.version == 4:
        add_case(f"paired-mapped-{index}", "paired", f"::ffff:{ip}", ip)
for name, ip in (("loopback-v4", "127.0.0.1"), ("loopback-v6", "::1"), ("unmatched", "192.0.2.254")):
    add_case(name, "paired", ip, ip)

assert any(run(work / "original.exe", *case["args"], capture_output=True).stdout.startswith("match:")
           for case in cases if case["name"].startswith("paired-")), "pass at least one current Windows interface address with a MAC"
(work / "inputs.jsonl").write_text("".join(json.dumps(case) + "\n" for case in cases), encoding="utf-8")
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "windows-adapter-mac", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as output:
    run(tool, "app", "replay", ".", "--build", "./target/release/adapter-mac-replay.exe", "--json", stdout=output)
replay = json.loads((work / "replay.json").read_text(encoding="utf-8"))
assert replay["passed"] == replay["total"] == len(cases) and not replay["skipped"], "adapter comparison mismatch"
print(f"{len(cases)} RustAnything adapter cases passed. Raw MAC strings are omitted from receipts.")
