"""Replay the pinned Sunshine absolute-pointer button policy against Host Rust."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


host = Path(__file__).resolve().parents[2]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--reference", type=Path, required=True, help="Sunshine Git checkout")
parser.add_argument("--tool", type=Path, required=True, help="RustAnything executable")
parser.add_argument("--cxx", type=Path, required=True, help="Windows GNU C++ compiler executable")
parser.add_argument("--cargo", type=Path, default=Path.home() / ".cargo/bin/cargo.exe")
parser.add_argument("--rust-source", type=Path, default=host / "src/input_mouse_buttons.rs")
args = parser.parse_args()
tool, cxx, cargo, reference = (p.resolve() for p in (args.tool, args.cxx, args.cargo, args.reference))
pin = "14ffa6fdaa53f7b51512be2b3d24f3939695403c"
work = Path(tempfile.mkdtemp(prefix="piulink-mouse-button-"))
env = dict(os.environ, PATH=str(cxx.parent) + os.pathsep + os.environ["PATH"])


def run(*command, **kwargs):
    return subprocess.run(command, cwd=work, check=True, env=env, **kwargs)


def extract(source: str, marker: str, next_marker: str) -> str:
    start = source.index(marker)
    return source[start:source.index(next_marker, start)]


source = run("git", "-C", reference, "show", f"{pin}:src/input.cpp", text=True, stdout=subprocess.PIPE).stdout
relative = extract(source, "  void passthrough(std::shared_ptr<input_t> &input, PNV_REL_MOUSE_MOVE_PACKET", "\n  }") + "\n  }\n"
absolute = extract(source, "  void passthrough(std::shared_ptr<input_t> &input, PNV_ABS_MOUSE_MOVE_PACKET", "  void passthrough(std::shared_ptr<input_t> &input, PNV_MOUSE_BUTTON_PACKET")
absolute = absolute[:absolute.index("input->mouse_left_button_timeout = ENABLE_LEFT_BUTTON_DELAY;") +
                    len("input->mouse_left_button_timeout = ENABLE_LEFT_BUTTON_DELAY;")] + "\n    }\n  }\n"
button = extract(source, "  void passthrough(std::shared_ptr<input_t> &input, PNV_MOUSE_BUTTON_PACKET", "  short map_keycode")
reset = extract(source, "  void reset(std::shared_ptr<input_t> &input)", "\n      for (auto &kp : key_press)") + "\n    });\n  }\n"
oracle_prefix = r'''
#include <algorithm>
#include <array>
#include <chrono>
#include <cstdint>
#include <functional>
#include <iostream>
#include <memory>
#include <string>
#include <utility>
#include <vector>
using namespace std::literals;
namespace thread_pool_util {
  struct ThreadPool { using task_id_t = const void *; };
}
#define DISABLE_LEFT_BUTTON_DELAY ((thread_pool_util::ThreadPool::task_id_t) 0x01)
#define ENABLE_LEFT_BUTTON_DELAY nullptr
struct input_t { const void *mouse_left_button_timeout {}; };
struct Relative { short deltaX {}, deltaY {}; };
using PNV_REL_MOUSE_MOVE_PACKET = Relative *;
struct Absolute {};
using PNV_ABS_MOUSE_MOVE_PACKET = Absolute *;
struct Button { struct { unsigned magic; } header; unsigned button; };
using PNV_MOUSE_BUTTON_PACKET = Button *;
constexpr unsigned MOUSE_BUTTON_UP_EVENT_MAGIC_GEN5 = 9;
constexpr unsigned BUTTON_LEFT = 1, BUTTON_RIGHT = 3;
namespace config { struct { bool mouse = true; } input; }
namespace util::endian {
  template<class T> T big(T n) { return n; }
  template<class T> T little(T n) { return n; }
}
const void *key_press_repeat_id {};
std::array<std::uint8_t, 5> mouse_press {};
int platf_input, now_ms;
namespace platf {
  void move_mouse(int, short, short) {}
  void button_mouse(int, unsigned code, bool up) {
    std::cout << now_ms << ":" << code << (up ? "U" : "D") << "\n";
  }
}
struct TimerStub {
  struct Task { int at; std::function<void()> call; };
  struct Result { const void *task_id; };
  std::vector<std::unique_ptr<Task>> tasks;
  template<class F> Result pushDelayed(F f, std::chrono::milliseconds delay) {
    tasks.emplace_back(std::make_unique<Task>(Task{now_ms + int(delay.count()), std::move(f)}));
    return {tasks.back().get()};
  }
  bool cancel(const void *id) {
    return std::erase_if(tasks, [=](auto &task) { return task.get() == id; }) != 0;
  }
  template<class F> void push(F f) { f(); }
  void advance(int delta) {
    now_ms += delta;
    for (;;) {
      auto it = std::min_element(tasks.begin(), tasks.end(), [](auto &a, auto &b) { return a->at < b->at; });
      if (it == tasks.end() || (*it)->at > now_ms) return;
      auto task = std::move(*it);
      tasks.erase(it);
      task->call();
    }
  }
} task_pool;
'''
oracle_main = r'''
int main(int argc, char **argv) {
  auto input = std::make_shared<input_t>();
  for (int index = 1; index < argc; ++index) {
    std::string token = argv[index];
    switch (token.at(0)) {
    case 'a': { Absolute move; passthrough(input, &move); break; }
    case 'r': { Relative move; passthrough(input, &move); break; }
    case 't': task_pool.advance(std::stoi(token.substr(1))); break;
    case 'x': reset(input); break;
    case 'd': case 'u': {
      Button value{{token[0] == 'u' ? 9U : 8U}, unsigned(std::stoi(token.substr(1)))};
      passthrough(input, &value);
      break;
    }
    default: return 2;
    }
  }
}
'''
(work / "original.cpp").write_text(oracle_prefix + relative + absolute + button + reset + oracle_main, encoding="utf-8")

(work / "src").mkdir()
(work / "Cargo.toml").write_text('''
[package]
name = "mouse-button-replay"
version = "0.1.0"
edition = "2021"

[dependencies]
anyhow = "1"
''', encoding="utf-8")
(work / "src/input_mouse_buttons.rs").write_bytes(args.rust_source.read_bytes())
(work / "src/main.rs").write_text(r'''
mod input_mouse_buttons;

use input_mouse_buttons::MouseButtons;
use std::{cell::Cell, time::{Duration, Instant}};

fn main() -> anyhow::Result<()> {
    let mut buttons = MouseButtons::default();
    let start = Instant::now();
    let now_ms = Cell::new(0u64);
    let reject_after = Cell::new(0u32);
    let mut absolute = true;
    let emit = |button: u8, up: bool| {
        let remaining = reject_after.get();
        reject_after.set(remaining.saturating_sub(1));
        if remaining == 1 {
            anyhow::bail!("fixture input rejected");
        }
        println!("{}:{button}{}", now_ms.get(), if up { 'U' } else { 'D' });
        Ok(())
    };
    for token in std::env::args().skip(1) {
        match token.as_bytes()[0] {
            b'a' => absolute = true,
            b'r' => { absolute = false; buttons.relative_motion(); }
            b't' => {
                now_ms.set(now_ms.get() + token[1..].parse::<u64>()?);
                let _ = buttons.poll(start + Duration::from_millis(now_ms.get()), emit);
            }
            b'x' => { buttons.release_all(emit)?; }
            b'f' => reject_after.set(token[1..].parse::<u32>()?),
            b'd' | b'u' => {
                let _ = buttons.update(
                    token[1..].parse::<u8>()?, token.starts_with('u'), absolute,
                    start + Duration::from_millis(now_ms.get()), emit,
                );
            }
            _ => anyhow::bail!("unknown fixture action {token}"),
        }
    }
    Ok(())
}
''', encoding="utf-8")

cases = [
    {"name": f"{mode}-right-at-{wait}-{right_order}", "args": [
        mode, "d1", "u1", f"t{wait}", "d3",
        *({"release-right": ["u3"], "repeat-right": ["d3", "u3"], "hold-right": []}[right_order]),
        "t10", "x",
    ]}
    for mode in ("a", "r")
    for wait in (0, 1, 9, 10, 11)
    for right_order in ("release-right", "repeat-right", "hold-right")
]
cases.extend(
    {"name": name, "args": command.split()}
    for name, command in (
        ("startup-default", "d1 u1 t9 t1"),
        ("left-alone-at-deadline", "a d1 u1 t9 t1"),
        ("invalid-up-and-ordinary-right", "a u1 d3 u3"),
        ("right-remains-down-while-left-up", "a d3 d1 u1 t10 u3"),
        ("relative-movement-never-holds-left-up", "r d1 t15 u1 d3 u3"),
        ("absolute-after-relative", "r d1 a u1 t10"),
        ("same-direction-click-repetitions", "a d1 d1 u1 u1 t2 u1 t8"),
        ("two-separated-absolute-clicks", "a d1 u1 t10 d1 u1 t10"),
        ("middle-button-while-left-pending", "a d1 u1 d2 u2 t10"),
        ("release-active-left-in-reset", "a d1 x t10"),
        ("relative-right-held-in-reset", "r d3 x t10"),
    )
)
guard_cases = {
    "disconnect-pending-up-releases-actual-left": ("a d1 u1 x t10", "0:1D\n0:1U\n", "0:1D\n"),
    "repress-flushes-old-up-before-new-down": ("a d1 u1 t1 d1 t9 u1 t10", "0:1D\n1:1U\n1:1D\n20:1U\n", "0:1D\n1:1D\n10:1U\n"),
    "failed-up-remains-held-until-recovery": ("a d1 u1 f1 t10 x", "0:1D\n10:1U\n", None),
    "failed-right-up-is-released-during-recovery": ("a d1 u1 t1 f2 d3 t10 x", "0:1D\n1:3D\n11:1U\n11:3U\n", None),
}
(work / "inputs.jsonl").write_text("".join(json.dumps(case) + "\n" for case in cases), encoding="utf-8")
run(cxx, "-std=c++20", "-O2", "-static", "original.cpp", "-o", "original.exe")
run(cargo, "build", "--offline", "--release")
candidate = "./target/release/mouse-button-replay.exe"
run(tool, "app", "record", ".", "--no-traps", "--name", "host-mouse-button-policy", "--inputs", "inputs.jsonl",
    "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as output:
    run(tool, "app", "replay", ".", "--build", candidate, "--json", stdout=output)
report = json.loads((work / "replay.json").read_text(encoding="utf-8"))
assert report["passed"] == report["total"] == len(cases) and not report["skipped"], report
guards = {}
for name, (tokens, expected_rust, expected_original) in guard_cases.items():
    rust = run(work / candidate, *tokens.split(), text=True, stdout=subprocess.PIPE).stdout
    assert rust == expected_rust, (name, rust, expected_rust)
    original = None
    if expected_original is not None:
        original = run(work / "original.exe", *tokens.split(), text=True, stdout=subprocess.PIPE).stdout
        assert original == expected_original, (name, original, expected_original)
    guards[name] = {"original": original, "rust": rust}
(work / "summary.json").write_text(json.dumps({"matches": len(cases), "guards": guards, "pin": pin}, indent=2), encoding="utf-8")
print(f"{len(cases)} reference traces and {len(guards)} Rust safety guards passed: {work}")
