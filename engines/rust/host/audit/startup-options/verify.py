"""Replay Sunshine's Windows controller options and NVENC preset tables."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

parser = argparse.ArgumentParser()
for arg in ("source", "nvenc-headers", "mini-nvcodec", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument(f"--{arg}", required=True, type=Path)
args = parser.parse_args()
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="startup-options-", dir=args.output)).resolve()
host = Path(__file__).resolve().parents[2]
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])


def between(path, start, end):
    content = path.read_text(encoding="utf-8")
    offset = content.index(start)
    return content[offset:content.index(end, offset)]


source = args.source / "src"
cpp = r'''
#include <windows.h>
#include <nvEncodeAPI.h>
#include <algorithm>
#include <cstring>
#include <iomanip>
#include <iostream>
#include <string_view>
#include <vector>
struct ignored_log {
  template<class T> ignored_log &operator<<(T &&) { return *this; }
};
#define BOOST_LOG(level) ignored_log{}
namespace platf {
  struct supported_gamepad_t { std::string_view name; bool is_enabled; std::string_view reason_disabled; };
  struct input_t {};
  struct input_raw_t : input_t { void *vigem; };
'''
cpp += between(source / "platform/windows/input.cpp", "std::vector<supported_gamepad_t> &supported_gamepads(", "  /**")
cpp += "}\n"
cpp += between(source / "config.cpp", "std::vector<std::string_view> &get_supported_gamepad_options(", "  void log_config_settings(")
cpp += between(source / "nvenc/nvenc_base.cpp", "GUID quality_preset_guid_from_number(", "}  // namespace")
cpp += r'''
int main(int argc, char **argv) {
    std::string_view op = argv[1], input = argv[2];
    if (op == "gamepad") {
        const auto &options = get_supported_gamepad_options();
        for (auto option : options) std::cout << option << ' ';
        const auto found = std::find(options.begin(), options.end(), input);
        std::cout << "| " << (found == options.end() ? options.front() : *found) << '\n';
        return 0;
    }
    GUID guid = input == "unknown" ? GUID{} : quality_preset_guid_from_number(std::stoul(argv[2]));
    std::cout << quality_preset_string_from_guid(guid);
    std::cout << ' ' << std::hex << std::setfill('0') << std::setw(8) << guid.Data1
              << std::setw(4) << guid.Data2 << std::setw(4) << guid.Data3;
    for (auto byte : guid.Data4) std::cout << std::setw(2) << unsigned(byte);
    std::cout << '\n';
}
'''
(work / "original.cpp").write_text(cpp, encoding="utf-8")

sdk = args.mini_nvcodec / "src"
rust = between(sdk / "nvenc_sys.rs", "#[repr(C)]\n#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]\npub struct GUID",
               "// ============================================================================")
rust += between(sdk / "guids.rs", "pub const NV_ENC_PRESET_P1_GUID:", "// {84848C12")
rust += between(sdk / "guids.rs", "pub const NV_ENC_PRESET_P7_GUID:", "};") + "};\n"
rust += between(host / "src/gamepad.rs", "#[derive(Clone, Copy, PartialEq, Eq)]", "pub struct Settings").split("#[derive(Clone, Copy)]")[0]
rust += between(host / "src/dxgi_sdr/nvenc.rs", "const PRESETS:", "// These SDK structs")
rust += r'''
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args[0] == "gamepad" {
        for (name, _) in SUPPORTED_MODELS { print!("{name} "); }
        let selected = configured_model(Some(&args[1]));
        let name = SUPPORTED_MODELS.iter().find(|(_, model)| *model == selected).unwrap().0;
        println!("| {name}");
        return;
    }
    let guid = if args[1] == "unknown" {
        GUID { Data1: 0, Data2: 0, Data3: 0, Data4: [0; 8] }
    } else {
        preset_guid(args[1].parse().unwrap())
    };
    print!("{} {:08x}{:04x}{:04x}", preset_name(guid), guid.Data1, guid.Data2, guid.Data3);
    for byte in guid.Data4 { print!("{byte:02x}"); }
    println!();
}
'''
(work / "candidate.rs").write_text(rust, encoding="utf-8")


def run(*command, **kwargs):
    return subprocess.run(command, cwd=work, check=True, env=env, **kwargs)


run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", args.nvenc_headers.resolve(),
    "original.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-A", "non_snake_case", "-O",
    "candidate.rs", "-o", "candidate.exe")
cases = [
    {"name": f"{op}-{value or 'empty'}", "args": [op, value]}
    for op, values in [
        ("gamepad", ["auto", "x360", "ds4", "", "X360", "ds5", "switch", "unknown"]),
        ("preset", [*map(str, range(10)), "4294967295", "unknown"]),
    ]
    for value in values
]
(work / "inputs.jsonl").write_text("".join(json.dumps(case) + "\n" for case in cases))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "startup-options", "--inputs", "inputs.jsonl",
    "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as out:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=out)
report = json.loads((work / "replay.json").read_text())
assert report["passed"] == report["total"] == len(cases) and not report["skipped"], report
print(f"{len(cases)} startup option cases matched, {work / 'replay.json'}")
