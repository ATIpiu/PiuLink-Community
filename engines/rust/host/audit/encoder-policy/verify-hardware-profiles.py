"""Replay selected Windows encoder guards using the pinned Sunshine function."""
import argparse
from itertools import product
import json
import os
from pathlib import Path
import subprocess
import tempfile

parser = argparse.ArgumentParser()
for arg in ("source", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument("--" + arg, type=Path, required=True)
args = parser.parse_args()
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="hardware-profiles-", dir=args.output)).resolve()
source = (args.source / "src/platform/windows/display_vram.cpp").read_text(encoding="utf-8")
start = source.index("  bool display_vram_t::is_codec_supported(")
end = source.index("  std::unique_ptr<avcodec_encode_device_t>", start)
(work / "original.cpp").write_text(
    r'''
#include <cstdint>
#include <cstdlib>
#include <iostream>
#include <string_view>
using namespace std::literals;
#define BOOST_LOG(level) silent()
struct silent { template<class T> silent& operator<<(const T&) { return *this; } };
namespace boost::algorithm {
bool ends_with(std::string_view name, std::string_view suffix) { return name.ends_with(suffix); }
}
namespace util {
struct hex { hex(unsigned) {} std::string_view to_string_view() { return ""; } };
template<class F> struct fail_guard { F f; ~fail_guard() { f(); } };
template<class F> fail_guard(F) -> fail_guard<F>;
}
using amf_uint64 = uint64_t;
using HMODULE = void*;
using AMFQueryVersion_Fn = int (*)(amf_uint64*);
#define AMF_OK 0
#define AMF_DLL_NAME L"amfrt64.dll"
#define AMF_QUERY_VERSION_FUNCTION_NAME "AMFQueryVersion"
#define AMF_MAKE_FULL_VERSION(a,b,c,d) ((uint64_t(a)<<48)|(uint64_t(b)<<32)|(uint64_t(c)<<16)|uint64_t(d))
#define AMF_GET_MAJOR_VERSION(x) ((x)>>48)
#define AMF_GET_MINOR_VERSION(x) (((x)>>32)&0xffff)
#define AMF_GET_SUBMINOR_VERSION(x) (((x)>>16)&0xffff)
#define AMF_GET_BUILD_VERSION(x) ((x)&0xffff)
std::string_view query_state;
amf_uint64 query_version = 0;
int query(amf_uint64 *out) {
    if (query_state == "bad-query") return 10;
    *out = query_version;
    return AMF_OK;
}
HMODULE LoadLibraryW(const wchar_t*) {
    return query_state == "no-dll" ? nullptr : static_cast<void*>(&query_version);
}
AMFQueryVersion_Fn GetProcAddress(HMODULE, const char*) {
    return query_state == "no-export" ? nullptr : query;
}
void FreeLibrary(HMODULE) {}
struct DXGI_ADAPTER_DESC { unsigned VendorId; };
struct Adapter {
    unsigned vendor;
    void GetDesc(DXGI_ADAPTER_DESC *out) { out->VendorId = vendor; }
};
namespace video { struct config_t { int videoFormat, dynamicRange, chromaSamplingType; }; }
struct display_vram_t {
    Adapter *adapter;
    bool is_codec_supported(std::string_view name, const video::config_t &config);
};
'''
    + source[start:end]
    + r'''
int main(int argc, char **argv) {
    if (argc != 7) return 2;
    const bool amd = std::string_view(argv[1]) == "amf";
    Adapter adapter{amd ? 0x1002u : 0x8086u};
    display_vram_t display{&adapter};
    video::config_t config{std::atoi(argv[2]), std::atoi(argv[3]), std::atoi(argv[4])};
    query_state = argv[5];
    query_version = std::strtoull(argv[6], nullptr, 10);
    std::cout << display.is_codec_supported(amd ? "codec_amf" : "codec_qsv", config) << '\n';
}
''',
    encoding="utf-8",
)
host = Path(__file__).resolve().parents[2].as_posix()
(work / "candidate.rs").write_text(
    f'#[path = "{host}/src/codec_support.rs"]\nmod codec_support;\n'
    f'#[path = "{host}/src/encoder_policy.rs"]\nmod encoder_policy;\n'
    + r'''
use encoder_policy::{Backend, Codec, windows_hardware_profile_allowed};

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let backend = if args[1] == "amf" { Backend::AmdVce } else { Backend::QuickSync };
    let codec = [Codec::Avc, Codec::Hevc, Codec::Av1][args[2].parse::<usize>().unwrap()];
    let version = if args[5] == "ok" { Some(args[6].parse::<u64>().unwrap()) } else { None };
    println!("{}", u8::from(windows_hardware_profile_allowed(
        backend, codec, args[3] == "1", args[4] == "1", version,
    )));
}
''',
    encoding="utf-8",
)

versions = [("no-dll", 0), ("no-export", 0), ("bad-query", 0)]
base = (1 << 48) + (4 << 32)
versions += [("ok", base + v) for v in ((23 << 16) - 1, 23 << 16, (30 << 16) - 1, 30 << 16, 40 << 16)]
rows = [
    {
        "name": f"{backend}-{codec}-{main10}-{chroma444}-{state}-{version}",
        "args": [backend, str(codec), str(main10), str(chroma444), state, str(version)],
    }
    for backend, codec, main10, chroma444, (state, version)
    in product(("amf", "qsv"), range(3), range(2), range(2), versions)
]
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8")
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])

def run(*cmd, **kwargs):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kwargs)

run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "original.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-A", "dead_code", "-O", "candidate.rs", "-o", "candidate.exe")
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "amf-qsv-policy", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
report = json.loads((work / "replay.json").read_text(encoding="utf-8"))
if report["passed"] != len(rows) or report["total"] != len(rows) or report["skipped"]:
    raise SystemExit(f"Incomplete RustAnything replay: {work / 'replay.json'}")
print(f"{len(rows)} Windows AMF/QSV capability guard cases passed. {work / 'replay.json'}")
