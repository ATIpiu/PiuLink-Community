"""Compare UUID behavior at the pinned Windows C++ and Rust library boundaries."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
import tomllib

parser = argparse.ArgumentParser()
for argument in ("source", "cxx", "cargo", "output"):
    parser.add_argument("--" + argument, required=True, type=Path)
args = parser.parse_args()
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="uuid-", dir=args.output)).resolve()
source = args.source.resolve() / "src"
utility = (source / "utility.h").read_text(encoding="utf-8")
first = utility.index("  template<class T>\n  class Hex {")
last = utility.index("  template<typename T>\n  std::string log_hex(", first)
hex_code = utility[first:last]
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])

def run(*command):
    return subprocess.run(command, cwd=work, env=env, check=True, capture_output=True, text=True).stdout

(work / "original.cpp").write_text(
    r'''
#include <algorithm>
#include <bit>
#include <cstdint>
#include <iostream>
#include <iterator>
#include <string>
namespace util {
''' + hex_code + r'''
} // namespace util
#include "uuid.h"
int main() {
    static_assert(std::endian::native == std::endian::little);
    std::default_random_engine original_engine{42}, expected_engine{42};
    std::uniform_int_distribution<std::uint8_t> random(0, 255);
    auto generated = uuid_util::uuid_t::generate(original_engine);
    for (unsigned i = 0; i < 16; ++i) {
        auto expected = random(expected_engine);
        if (i == 7) expected &= 0x2f;
        if (i == 9) expected &= 0x9f;
        if (generated.b8[i] != expected) return 1;
    }
    const auto fresh = uuid_util::uuid_t::generate();
    if ((fresh.b8[7] & 0xd0) != 0 || (fresh.b8[9] & 0x60) != 0) return 2;
    uuid_util::uuid_t text{};
    std::fill(std::begin(text.b8), std::end(text.b8), 0xAB);
    std::cout << text.string() << '\n';
    uuid_util::uuid_t a{}, b{};
    a.b64[0] = 1;
    b.b64[0] = 256;
    if (!(a == a && !(a == b) && a < b && b > a)) return 3;
    a.b64[0] = b.b64[0] = 0;
    a.b64[1] = 1;
    b.b64[1] = 256;
    if (!(a == a && !(a == b) && a < b && b > a)) return 4;
    std::cout << "legacy order a<b when differing bytes are [1,0] vs [0,1]\n";
}
''',
    encoding="utf-8",
)
run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-iquote", source,
    "original.cpp", "-o", "original.exe")
original = run(work / "original.exe").splitlines()

host = Path(__file__).resolve().parents[2]
with (host / "Cargo.lock").open("rb") as source_lock:
    uuid = next(package for package in tomllib.load(source_lock)["package"] if package["name"] == "uuid")
(work / "Cargo.toml").write_text(
    '[package]\nname = "uuid-audit"\nversion = "0.0.0"\nedition = "2021"\n'
    '[workspace]\n[dependencies]\n'
    f'uuid = {{ version = "={uuid["version"]}", features = ["v4"] }}\n',
    encoding="utf-8",
)
(work / "src").mkdir()
(work / "src/main.rs").write_text(r'''
use std::collections::HashSet;
use uuid::{Builder, Uuid, Variant};

fn main() {
    let legacy = std::env::args().nth(1).unwrap();
    let parsed = Uuid::parse_str(&legacy).unwrap();
    assert_eq!(parsed.as_bytes(), &[0xAB; 16]);
    let normalized = parsed.to_string();
    assert_eq!(normalized, legacy.to_ascii_lowercase());
    assert_ne!(normalized, legacy);
    assert_eq!(Uuid::parse_str(&normalized).unwrap(), parsed);
    println!("{normalized}");
    let v4 = Builder::from_random_bytes([0xFF; 16]).into_uuid();
    assert_eq!(v4.as_bytes()[6], 0x4F);
    assert_eq!(v4.as_bytes()[8], 0xBF);
    let mut fresh_ids = HashSet::new();
    for _ in 0..128 {
        let id = Uuid::new_v4();
        assert_eq!(id.get_version_num(), 4);
        assert_eq!(id.get_variant(), Variant::RFC4122);
        assert!(fresh_ids.insert(id));
        assert_eq!(Uuid::parse_str(&id.to_string()).unwrap(), id);
    }
    for offset in [0, 8] {
        let mut a = [0; 16];
        let mut b = [0; 16];
        a[offset] = 1;
        b[offset + 1] = 1;
        assert!(Uuid::from_bytes(a) > Uuid::from_bytes(b));
    }
    println!("Rust order a>b for the same raw bytes");
}
''', encoding="utf-8")
rust = run(args.cargo.resolve(), "run", "--offline", "--quiet", "--release", "--", original[0]).splitlines()
if original[0] != "ABABABAB-ABAB-ABAB-ABAB-ABABABABABAB" or rust[0] != original[0].lower():
    raise RuntimeError("unexpected UUID formatting")
result = {
    "status": "passed",
    "rust_uuid_version": uuid["version"],
    "original_format": original[0],
    "rust_format": rust[0],
    "old_masks": {"byte_7": "0x2f", "byte_9": "0x9f"},
    "new_rfc_bits": {"version_byte": 6, "variant_byte": 8},
    "sampled_unique_rust_ids": 128,
    "original_order": original[1],
    "rust_order": rust[1],
}
(work / "result.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
print(work / "result.json")
