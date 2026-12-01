"""Replay the original Windows HDR metadata and plaintext control record."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--reference", type=Path, required=True)
parser.add_argument("--limelight", type=Path, required=True)
parser.add_argument("--tool", type=Path, required=True)
parser.add_argument("--cxx", type=Path, required=True)
parser.add_argument("--rustc", type=Path, default=Path.home() / ".cargo/bin/rustc.exe")
args = parser.parse_args()
reference, tool, cxx, rustc = (path.resolve() for path in (args.reference, args.tool, args.cxx, args.rustc))
work = Path(tempfile.mkdtemp(prefix="piulink-hdr-metadata-"))
env = dict(os.environ, PATH=str(cxx.parent) + os.pathsep + os.environ["PATH"])
pin = "14ffa6fdaa53f7b51512be2b3d24f3939695403c"

def original(path):
    return subprocess.check_output(["git", "-C", reference, "show", f"{pin}:{path}"], encoding="utf-8")

def between(text, start, end):
    position = text.index(start)
    return text[position:text.index(end, position)]

def run(*command, **kwargs):
    return subprocess.run(command, cwd=work, check=True, env=env, **kwargs)

desktop = original("src/platform/windows/display_base.cpp")
stream = original("src/stream.cpp")
limelight = args.limelight.read_text(encoding="utf-8")
metadata = between(limelight, "typedef struct _SS_HDR_METADATA", "// This function populates")
readback = between(desktop, "  bool display_base_t::get_hdr_metadata", "  const char *format_str")
packet_index = between(stream, "constexpr int IDX_HDR_MODE", "constexpr int IDX_RUMBLE_TRIGGER_DATA")
packet_types = between(stream, "static const short packetTypes[]", "namespace asio")
header = between(stream, "  struct control_header_v2", "  struct control_terminate_t")
layout = between(stream, "  struct control_hdr_mode_t", "  typedef struct control_encrypted_t")
send = between(stream, "  int send_hdr_mode", "    std::array<std::uint8_t, sizeof(control_encrypted_t)")
fill = send[send.index("    control_hdr_mode_t plaintext"):].replace("hdr_info->", "hdr_info.")
shim = r"""
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <iomanip>
#include <iostream>
#include <string_view>
using namespace std::literals;
struct DXGI_OUTPUT_DESC1 {
    float RedPrimary[2], GreenPrimary[2], BluePrimary[2], WhitePoint[2];
    float MinLuminance, MaxLuminance, MaxFullFrameLuminance;
};
struct Output {
    DXGI_OUTPUT_DESC1 data{};
    bool available = false;
    int QueryInterface(int, void **p) { *p = this; return available ? 0 : -1; }
    int GetDesc1(DXGI_OUTPUT_DESC1 *p) { *p = data; return 0; }
};
namespace dxgi { using output6_t = Output *; }
struct display_base_t {
    Output *output;
    bool get_hdr_metadata(SS_HDR_METADATA &metadata);
};
constexpr int IID_IDXGIOutput6 = 1;
#define FAILED(code) ((code) < 0)
#define BOOST_LOG(level) if (false) std::cerr
"""
driver = r"""
int main(int argc, char **argv) {
    if (argc != 5) return 2;
    Output output;
    output.data.MaxLuminance = std::strtof(argv[2], nullptr);
    output.data.MinLuminance = std::strtof(argv[3], nullptr);
    output.data.MaxFullFrameLuminance = std::strtof(argv[4], nullptr);
    output.available = std::string_view(argv[1]) == "hdr";
    display_base_t display{&output};
    struct { bool enabled; SS_HDR_METADATA metadata; } hdr_info{};
    if (std::string_view(argv[1]) != "sdr") hdr_info.enabled = display.get_hdr_metadata(hdr_info.metadata);
"""
ending = r"""
    static_assert(sizeof(control_hdr_mode_t) == 31);
    const auto *bytes = reinterpret_cast<const unsigned char *>(&plaintext);
    for (std::size_t i = 0; i < sizeof plaintext; ++i)
        std::cout << std::hex << std::setw(2) << std::setfill('0') << unsigned(bytes[i]);
    std::cout << '\n';
}
"""
# The shared packed HDR layout is carried inside the real v2 control envelope.
includes_end = shim.index("using namespace")
sources = [shim[:includes_end], metadata, shim[includes_end:], readback, packet_index, packet_types,
           "#pragma pack(push, 1)\n", header, layout, "#pragma pack(pop)\n", driver, fill, ending]
(work / "original.cpp").write_text("".join(sources), encoding="utf-8")
production = Path(__file__).resolve().parents[2] / "src/media/hdr.rs"
(work / "hdr.rs").write_bytes(production.read_bytes())
(work / "candidate.rs").write_text(r"""
mod hdr;
fn main() {
    let args: Vec<_> = std::env::args().collect();
    let read = |index: usize| args[index].parse::<f32>().unwrap();
    let metadata = (args[1] == "hdr").then(|| hdr::Metadata::from_luminance(read(2), read(3), read(4)));
    let data = hdr::Metadata::payload(metadata);
    for byte in hdr::CONTROL_TYPE.to_le_bytes().into_iter()
        .chain((data.len() as u16).to_le_bytes()).chain(data)
    {
        print!("{byte:02x}");
    }
    println!();
}
""", encoding="utf-8")
cases = [
    {"name": f"hdr-{peak}-{floor}-{full}", "args": ["hdr", peak, floor, full]}
    for peak in ("0", "399.99", "1000", "10000", "65535")
    for floor in ("0", "0.000099", "0.0001", "0.012345", "6.5535")
    for full in ("0", "399.9", "65535")
]
cases.extend({"name": mode, "args": [mode, "1000", "0.0123", "400"]} for mode in ("sdr", "missing-output6"))
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in cases), encoding="utf-8")
run(cxx, "-std=c++20", "-O2", "-static", "original.cpp", "-o", "original.exe")
run(rustc, "--edition=2021", "-O", "candidate.rs", "-o", "candidate.exe")
run(tool, "app", "record", ".", "--no-traps", "--name", "host-hdr-metadata",
    "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as output:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
result = json.loads((work / "replay.json").read_text(encoding="utf-8"))
assert result["passed"] == result["total"] == len(cases) and result["skipped"] == 0, result
print(f"{len(cases)} HDR control records match: {work}")
