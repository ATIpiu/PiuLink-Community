"""Replay pinned Sunshine auto/disabled HDR display policy without opening a display."""

import argparse
import hashlib
from itertools import product
import json
import os
from pathlib import Path
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
for argument in ("sunshine", "libdisplaydevice", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument(f"--{argument}", type=Path, required=True)
args = parser.parse_args()
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="hdr-display-", dir=args.output)).resolve()
sunshine = args.sunshine.resolve()
display = args.libdisplaydevice.resolve()
sunshine_pin = "14ffa6fdaa53f7b51512be2b3d24f3939695403c"
display_pin = "fe7e6a81f65deae91594702e1a185f47229745b9"
production = Path(__file__).resolve().parents[2] / "src/display_hdr_policy.rs"
cxx = args.cxx.resolve()
rustc = args.rustc.resolve()
tool = args.rust_anything.resolve()
env = dict(os.environ, PATH=str(cxx.parent) + os.pathsep + os.environ["PATH"])


def run(*command, **kwargs):
    return subprocess.run(command, cwd=work, check=True, env=env, **kwargs)


def original(repo: Path, pin: str, name: str) -> str:
    return run("git", "-C", repo, "show", f"{pin}:{name}", text=True, stdout=subprocess.PIPE).stdout


def section(source: str, signature: str) -> str:
    start = source.index(signature)
    opening = source.index("{", start)
    depth = 1
    index = opening + 1
    while depth:
        depth += (source[index] == "{") - (source[index] == "}")
        index += 1
    return source[start:index] + "\n"


config = original(sunshine, sunshine_pin, "src/config.cpp")
display_device = original(sunshine, sunshine_pin, "src/display_device.cpp")
utility = original(sunshine, sunshine_pin, "src/utility.h")
settings = original(display, display_pin, "src/windows/settings_utils.cpp")
source = r'''
#include <cstdint>
#include <iostream>
#include <map>
#include <optional>
#include <set>
#include <string>
#include <string_view>
#include <vector>
using namespace std::literals;
namespace config {
struct video_t {
  struct dd_t {
    enum class config_option_e {disabled, verify_only, ensure_active, ensure_primary, ensure_only_display};
    enum class hdr_option_e {disabled, automatic};
    config_option_e configuration_option = config_option_e::disabled;
    hdr_option_e hdr_option = hdr_option_e::automatic;
  } dd;
};
using config::video_t;
namespace dd {
''' + section(config, "video_t::dd_t::config_option_e config_option_from_view") + section(
    config, "video_t::dd_t::hdr_option_e hdr_option_from_view",
) + r'''
}
}
namespace util {
''' + section(utility, "inline std::int64_t from_chars") + section(utility, "inline std::int64_t from_view") + r'''
}
enum class HdrState {Disabled, Enabled};
using HdrStateMap = std::map<std::string, std::optional<HdrState>>;
struct SingleDisplayConfiguration {
  enum class DevicePreparation {VerifyOnly, EnsureActive, EnsurePrimary, EnsureOnlyDisplay};
};
namespace rtsp_stream { struct launch_session_t { bool enable_hdr; }; }
''' + section(display_device, "std::optional<SingleDisplayConfiguration::DevicePreparation> parse_device_prep_option") + section(
    display_device, "std::optional<HdrState> parse_hdr_option",
) + section(settings, "std::vector<std::string> joinConfigurableDevices") + section(
    settings, "HdrStateMap computeNewHdrStates",
) + r'''
int main(int argc, char **argv) {
  const std::string_view hdr_option(argv[1]), prep(argv[2]), requested(argv[3]), route(argv[4]);
  config::video_t cfg;
  if (hdr_option != "default") cfg.dd.hdr_option = config::dd::hdr_option_from_view(hdr_option);
  if (prep != "default") cfg.dd.configuration_option = config::dd::config_option_from_view(prep);
  auto state = [](char c) -> std::optional<HdrState> {
    if (c == 'X') return std::nullopt;
    return c == 'H' ? HdrState::Enabled : HdrState::Disabled;
  };
  const HdrStateMap baseline {{"A",state(argv[5][0])},{"B",state(argv[5][1])},{"C",HdrState::Enabled}};
  std::optional<HdrState> hdr;
  const bool externally_prepared = std::string_view(argv[6]) == "prepared";
  if (!externally_prepared && parse_device_prep_option(cfg)) {
    const std::string_view query = requested == "default" ? "0" : requested;
    hdr = parse_hdr_option(cfg, rtsp_stream::launch_session_t{util::from_view(query) != 0});
  }
  const auto result = computeNewHdrStates(hdr, route == "primary", route == "B" ? "B" : "A", {"B"}, baseline);
  std::cout << (!hdr ? "keep" : *hdr == HdrState::Enabled ? "hdr" : "sdr") << " ";
  for (const auto &[target, current] : result) {
    std::cout << (!current ? 'X' : *current == HdrState::Enabled ? 'H' : 'S');
  }
  std::cout << "\n";
}
'''
(work / "original.cpp").write_text(source, encoding="utf-8")
production_source = production.read_bytes()
(work / "display_hdr_policy.rs").write_bytes(production_source)
(work / "display_preparation.rs").write_bytes(production.with_name("display_preparation.rs").read_bytes())
(work / "candidate.rs").write_text(r'''
mod display_hdr_policy;
mod display_preparation;
use display_hdr_policy::DisplayHdrPolicy;

fn defined(value: &str) -> Option<&str> {
    (value != "default").then_some(value)
}

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let request = DisplayHdrPolicy::read(defined(&args[1]), defined(&args[0]))
        .requested(defined(&args[2]), args[5] == "prepared");
    let mut active = [args[4].as_bytes()[0], args[4].as_bytes()[1], b'H'];
    if let Some(enabled) = request {
        let desired = if enabled { b'H' } else { b'S' };
        let targets: &[usize] = match args[3].as_str() { "primary" => &[0, 1], "B" => &[1], _ => &[0] };
        for &index in targets {
            if active[index] != b'X' {
                active[index] = desired;
            }
        }
    }
    let policy = match request { Some(true) => "hdr", Some(false) => "sdr", None => "keep" };
    println!("{policy} {}", std::str::from_utf8(&active).unwrap());
}
''', encoding="utf-8")

combinations = set(product(
    ("default", "auto", "disabled", "Auto", "unknown", ""),
    ("default", "disabled", "verify_only", "ensure_active", "ensure_primary", "ensure_only_display", "unknown"),
    ("0", "1"), ("primary",), ("SH",),
))
combinations.update(product(
    ("auto",), ("verify_only",), ("0", "1"), ("primary", "A", "B"),
    ("SS", "SH", "HS", "HH", "XS", "SX", "XH", "HX", "XX"),
))
for numeric in ("default", "", "00", "001", "2", "-0", "-1"):
    combinations.add(("auto", "verify_only", numeric, "A", "SH"))
traces = [(*case, "unprepared") for case in sorted(combinations)]
traces.extend(product(
    ("default", "auto", "disabled"), ("verify_only", "ensure_active"),
    ("0", "1", "default"), ("primary",), ("SH",), ("prepared",),
))
cases = [{"name": f"hdr-{index}", "args": case} for index, case in enumerate(traces)]
(work / "inputs.jsonl").write_text("".join(json.dumps(case) + "\n" for case in cases), encoding="utf-8")
run(cxx, "-std=c++20", "-O2", "-static", "original.cpp", "-o", "original.exe")
run(rustc, "--edition=2024", "-O", "candidate.rs", "-o", "candidate.exe")
run(tool, "app", "record", ".", "--no-traps", "--name", "host-hdr-display-policy", "--inputs", "inputs.jsonl",
    "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as out:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=out)
replay = json.loads((work / "replay.json").read_text(encoding="utf-8"))
assert replay["passed"] == replay["total"] == len(cases) and not replay["skipped"], replay
guard_checks = {}
for malformed in ("true", "1x", "+1", " 1"):
    arguments = ["auto", "verify_only", malformed, "primary", "SS", "unprepared"]
    original_trace = run(work / "original.exe", *arguments, text=True, stdout=subprocess.PIPE).stdout.strip()
    candidate_trace = run(work / "candidate.exe", *arguments, text=True, stdout=subprocess.PIPE).stdout.strip()
    assert original_trace == "hdr HHH", (malformed, original_trace)
    assert candidate_trace == "keep SSH", (malformed, candidate_trace)
    guard_checks[malformed] = {"original": original_trace, "candidate": candidate_trace}
(work / "summary.json").write_text(json.dumps({"matches": len(cases), "guards": guard_checks,
                                            "sunshine": sunshine_pin, "display": display_pin,
                                            "production_sha256": hashlib.sha256(production_source).hexdigest()}, indent=2),
                                   encoding="utf-8")
print(f"{len(cases)} reference cases, {len(guard_checks)} strict parsing guards: {work}")
