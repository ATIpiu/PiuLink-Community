"""Compare the pinned Sunshine SETUP target selector to the Host's shared Rust selector."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


parser = argparse.ArgumentParser(description=__doc__)
for option in ("source", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument("--" + option, type=Path, required=True)
args = parser.parse_args()
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="rtsp-setup-", dir=args.output)).resolve()
source = (args.source / "src/rtsp.cpp").read_text(encoding="utf-8")
start = source.index("std::string_view target {", source.index("void cmd_setup("))
end = source.index("seqn.next =", start)
selector = source[start:end]
(work / "original.cpp").write_text("""
#include <algorithm>
#include <cstdint>
#include <iostream>
#include <string_view>
using namespace std::literals;
namespace stream { enum { AUDIO_STREAM_PORT = 2, VIDEO_STREAM_PORT = 3, CONTROL_PORT = 4 }; }
namespace net { int map_port(int port) { return port; } }
struct Request { struct { struct { const char *target; } request; } message; };
void select_channel(Request *req, int sock = 0, int session = 0) {
    auto cmd_not_found = [](int, int, auto&&) { std::cout << 0; };
""" + selector + """
    std::cout << port;
}
int main(int argc, char **argv) {
    if (argc != 2) return 1;
    Request request {{{argv[1]}}};
    select_channel(&request);
}
""", encoding="utf-8")
shared = Path(__file__).resolve().parents[3] / "integration/wire/rtsp_setup_target.rs"
(work / "candidate.rs").write_text(
    '#[path = "' + shared.as_posix() + '"] mod target;\n' + """
use target::SetupChannel;
fn main() {
    let target = std::env::args().nth(1).unwrap();
    let kind = match SetupChannel::from_target(target.as_bytes()) {
        Some(SetupChannel::Audio) => 2,
        Some(SetupChannel::Video) => 3,
        Some(SetupChannel::Control) => 4,
        None => 0,
    };
    print!("{kind}");
}
""", encoding="utf-8")
env = os.environ.copy()
env["PATH"] = str(args.cxx.resolve().parent) + os.pathsep + env["PATH"]


def run(*command, **kwargs):
    return subprocess.run(command, cwd=work, env=env, check=True, **kwargs)


run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "original.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-O", "candidate.rs", "-o", "candidate.exe")
# Only targets containing '=' are defined by the pinned C++ iterator arithmetic.
targets = [prefix + "=" + channel + suffix
           for prefix in ("streamid", "rtsp://localhost/session/track", "")
           for channel in ("audio", "video", "control", "VIDEO", "unknown", "", "video=audio")
           for suffix in ("", "/0/0")]
rows = [{"name": f"setup-{index}", "args": [target]} for index, target in enumerate(targets)]
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "setup-target", "--inputs",
    "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w") as output:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
report = json.loads((work / "replay.json").read_text())
assert (report["passed"], report["total"], report["skipped"]) == (len(rows), len(rows), 0)
for missing_separator in ("", "video", "streamid/audio"):
    assert run(work / "candidate.exe", missing_separator, capture_output=True).stdout == b"0"
print(f"{len(rows)} recorded cases matched; 3 delimiter-free targets rejected. {work}")
