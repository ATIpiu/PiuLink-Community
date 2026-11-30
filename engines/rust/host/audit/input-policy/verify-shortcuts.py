"""Compare the Sunshine and Rust host shortcut actions using RustAnything."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

parser = argparse.ArgumentParser()
for arg in ("source", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument(f"--{arg}", type=Path, required=True)
args = parser.parse_args()
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="host-shortcuts-", dir=args.output)).resolve()
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])

original = (args.source / "src/input.cpp").read_text(encoding="utf-8")
start = original.index("inline int apply_shortcut(")
end = original.index("  void print(PNV_REL_MOUSE_MOVE_PACKET", start)
(work / "original.cpp").write_text(r'''
#include <cstdint>
#include <iostream>
#include <string_view>
using namespace std::literals;
struct ignored_log { template<class T> ignored_log &operator<<(T &&) { return *this; } };
#define BOOST_LOG(level) ignored_log{}
namespace util {
  struct hex { explicit hex(uint8_t) {} std::string_view to_string_view() const { return {}; } };
}
int display_index = -1;
bool display_cursor = true;
namespace mail {
  constexpr int switch_display = 1;
  struct event_t { void raise(int index) { display_index = index; } };
  struct bus_t {
    event_t queue;
    template<class T> event_t *event(int) { return &queue; }
  } bus;
  auto *man = &bus;
}
''' + original[start:end] + r'''
int main(int argc, char **argv) {
  display_cursor = std::string_view(argv[1]) == "1";
  int handled = apply_shortcut(std::stoi(argv[2]));
  std::cout << handled << ' ' << display_index << ' ' << display_cursor << '\n';
}
''', encoding="utf-8")
source = (Path(__file__).resolve().parents[2] / "src/key_state.rs").read_text(encoding="utf-8")
start = source.index("#[derive", source.index("pub const MODIFIERS"))
end = source.index("fn modifier(", start)
(work / "candidate.rs").write_text(source[start:end] + r'''
fn main() {
    let mut args = std::env::args().skip(1);
    let mut visible = args.next().unwrap() == "1";
    let action = shortcut_for_key(args.next().unwrap().parse().unwrap());
    let mut index = -1;
    match action {
        Some(Shortcut::Display(output)) => index = output as i32,
        Some(Shortcut::ToggleCursor) => visible = !visible,
        None => {}
    }
    println!("{} {index} {}", u8::from(action.is_some()), u8::from(visible));
}
''', encoding="utf-8")
cases = [
    {"name": f"cursor{visible}-key{code}", "args": [str(visible), str(code)]}
    for visible in (0, 1)
    for code in (0, 0x10, 0x4D, 0x4E, 0x4F, 0x6F, *range(0x70, 0x7D), 0x7D, 0xFF)
]
(work / "inputs.jsonl").write_text("".join(json.dumps(case) + "\n" for case in cases))


def run(*command, **kwargs):
    return subprocess.run(command, cwd=work, check=True, env=env, **kwargs)


run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "original.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-O", "candidate.rs", "-o", "candidate.exe")
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "host-shortcuts", "--inputs", "inputs.jsonl",
    "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as out:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=out)
report = json.loads((work / "replay.json").read_text())
assert report["passed"] == report["total"] == len(cases) and not report["skipped"], report
print(f"{len(cases)} shortcut cases matched, {work / 'replay.json'}")
