"""Compare the original wire byte ordering and the Rust Host's replacement primitives."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--reference", type=Path, required=True)
parser.add_argument("--cxx", type=Path, required=True)
parser.add_argument("--tool", type=Path, required=True)
parser.add_argument("--cargo", type=Path, default=Path.home() / ".cargo/bin/cargo.exe")
args = parser.parse_args()
checkout, cxx, tool, cargo = (arg.resolve() for arg in (args.reference, args.cxx, args.tool, args.cargo))
source = subprocess.check_output(
    ["git", "-C", checkout, "show", "14ffa6fdaa53f7b51512be2b3d24f3939695403c:src/utility.h"],
    encoding="utf-8",
)
rtsp = subprocess.check_output(
    ["git", "-C", checkout, "show", "14ffa6fdaa53f7b51512be2b3d24f3939695403c:src/rtsp.cpp"],
    encoding="utf-8",
)
header_start = rtsp.index("  struct encrypted_rtsp_header_t {")
header = rtsp[header_start:rtsp.index("#pragma pack(pop)", header_start)]
conversion = source[source.index("  template<class T>\n  class Hex"):source.index("  template<class T>\n  class hash")]
endian = source[source.index("  namespace endian {"):source.index("}  // namespace util", source.index("  namespace endian {"))]
original = r"""
#include <algorithm>
#include <array>
#include <cctype>
#include <cstdint>
#include <iostream>
#include <cstring>
#include <optional>
#include <string>
#include <string_view>
#include <type_traits>
namespace util {
template<template<class...> class U, class T> constexpr bool instantiation_of_v = false;
template<template<class...> class U, class... T> constexpr bool instantiation_of_v<U, U<T...>> = true;
""" + conversion + endian + r"""
}
""" + header + r"""
int main(int argc, char **argv) {
    if (argc != 3) return 2;
    std::string mode(argv[1]), value(argv[2]);
    if (mode == "key") {
        auto bytes = util::from_hex<std::array<uint8_t, 16>>(value, true);
        std::cout << util::hex_vec(bytes, true);
    } else if (mode == "payload") {
        const auto bytes = util::from_hex_vec(value, true);
        std::cout << util::hex_vec(bytes, true);
    } else if (mode == "verifier-order") {
        const auto bytes = util::from_hex<std::array<uint8_t, 32>>(value, true);
        std::cout << util::hex(bytes).to_string();
    } else if (mode == "int16-network") {
        auto bytes = util::from_hex<std::array<uint8_t, 2>>(value, true);
        uint16_t raw = bytes[0] | (uint16_t(bytes[1]) << 8);
        std::cout << int16_t(util::endian::big(raw));
    } else if (mode == "rtsp-size") {
        auto bytes = util::from_hex<std::array<uint8_t, 4>>(value, true);
        encrypted_rtsp_header_t header {};
        std::memcpy(&header.typeAndLength, bytes.data(), bytes.size());
        if (header.is_encrypted()) std::cout << header.payload_length();
        else std::cout << "plaintext";
    } else if (mode == "int32-cookie") {
        auto bytes = util::from_hex<std::array<uint8_t, 4>>(value, true);
        uint32_t raw = 0;
        for (size_t i = 0; i < bytes.size(); ++i) raw |= uint32_t(bytes[i]) << (8 * i);
        std::cout << util::endian::little(raw);
    } else return 2;
    std::cout << '\n';
}
"""
candidate = r"""
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap();
    let value = args.next().unwrap();
    match mode.as_str() {
        "key" => {
            let mut key = [0u8; 16];
            hex::decode_to_slice(value, &mut key)?;
            println!("{}", hex::encode_upper(key));
        }
        "payload" => println!("{}", hex::encode(hex::decode(value)?).to_ascii_uppercase()),
        "verifier-order" => {
            let mut bytes = [0u8; 32];
            hex::decode_to_slice(value, &mut bytes)?;
            bytes.reverse();
            println!("{}", hex::encode_upper(bytes));
        }
        "int16-network" => {
            let mut bytes = [0u8; 2];
            hex::decode_to_slice(value, &mut bytes)?;
            println!("{}", i16::from_be_bytes(bytes));
        }
        "rtsp-size" => {
            let mut bytes = [0u8; 4];
            hex::decode_to_slice(value, &mut bytes)?;
            match rtsp_record::encrypted_payload_length(bytes) {
                Some(size) => println!("{size}"),
                None => println!("plaintext"),
            }
        }
        "int32-cookie" => {
            let mut bytes = [0u8; 4];
            hex::decode_to_slice(value, &mut bytes)?;
            println!("{}", u32::from_le_bytes(bytes));
        }
        _ => return Err("unknown mode".into()),
    }
    Ok(())
}
"""
work = Path(tempfile.mkdtemp(prefix="host-wire-utility-"))
env = {**os.environ, "PATH": str(cxx.parent) + os.pathsep + os.environ["PATH"]}

def run(*command, **kwargs):
    return subprocess.run(command, cwd=work, env=env, check=True, **kwargs)

(work / "original.cpp").write_text(original, encoding="utf-8")
(work / "src").mkdir()
record = Path(__file__).resolve().parents[2] / "integration/wire/rtsp_record.rs"
(work / "src/main.rs").write_text(f'#[path = "{record.as_posix()}"] mod rtsp_record;\n' + candidate, encoding="utf-8")
(work / "Cargo.toml").write_text('[package]\nname="wire-utility-replay"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nhex="0.4.3"\naes-gcm="0.10"\n', encoding="utf-8")
cases = []
seen = set()
for mode, lengths in {
    "key": [16], "payload": [1, 16, 31, 255], "verifier-order": [32],
    "int16-network": [2], "int32-cookie": [4],
}.items():
    for size in lengths:
        for seed in (0, 1, 13, 127, 128, 255):
            for stride in (0, 11, 251):
                data = bytes((seed + idx * stride) & 255 for idx in range(size)).hex()
                if stride == 11:
                    data = "".join(c.upper() if i % 2 == 0 else c for i, c in enumerate(data))
                if (mode, data) not in seen:
                    seen.add((mode, data))
                    cases.append({"name": f"{mode}-{size}-{seed}-{stride}", "args": [mode, data]})
for size in (0, 1, 23, 24, 255, 256, 2047, 2048, 65535, 65536, 65537, 0x12345678, 0x7fffffff):
    for flag in (0, 0x80000000):
        word = (size | flag).to_bytes(4, "big").hex()
        cases.append({"name": f"rtsp-size-{word}", "args": ["rtsp-size", word]})
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in cases), encoding="utf-8")
run(cxx, "-std=c++20", "-O2", "-static", "original.cpp", "-o", "original.exe")
run(cargo, "build", "--offline", "--release")
exe = "./target/release/wire-utility-replay.exe"
run(tool, "app", "record", ".", "--no-traps", "--name", "host-wire-utility", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as report:
    run(tool, "app", "replay", ".", "--build", exe, "--json", stdout=report)
report = json.loads((work / "replay.json").read_text(encoding="utf-8"))
assert report["passed"] == report["total"] == len(cases) and report["skipped"] == 0, report
for malformed in ("0", "0123456789abcdef000000000000000g", "01:23456789abcdef000000000000000000", "12" * 17):
    assert subprocess.run([work / exe, "key", malformed], cwd=work, env=env, capture_output=True).returncode != 0
print(f"{len(cases)} valid wire cases and 4 Rust strict-rejection checks passed: {work}")
