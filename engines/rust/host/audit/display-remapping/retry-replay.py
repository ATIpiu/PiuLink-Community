"""Record and replay the pinned Sunshine display recovery scheduler."""
import argparse
import itertools
import json
from pathlib import Path
import re
import subprocess
import tempfile

parser = argparse.ArgumentParser()
for parameter in ("source", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument(f"--{parameter}", type=Path, required=True)
args = parser.parse_args()
args.output.mkdir(parents=True, exist_ok=True)
root = Path(tempfile.mkdtemp(prefix="host-display-retry-", dir=args.output)).resolve()
policy = Path(__file__).resolve().parents[2] / "src/display_release.rs"
reference = (args.source / "src/display_device.cpp").read_text(encoding="utf-8")
interval = int(re.search(r"DEFAULT_RETRY_INTERVAL\s*\{(\d+)\}", reference).group(1))
start = reference.index("void revert_configuration_unlocked(")
end = reference.index("\n    }", start) + len("\n    }")
callback = reference[start:end]

reference_source = r'''
#include <algorithm>
#include <chrono>
#include <iostream>
#include <iterator>
#include <memory>
#include <set>
#include <sstream>
#include <string>
#include <vector>
std::ostringstream ignored_log;
#define BOOST_LOG(level) ignored_log
struct SettingsManagerInterface {
    enum class RevertResult { Ok, ApiTemporarilyUnavailable, Failed };
};
struct SchedulerOptions {
    enum class Execution { Immediate, ScheduledOnly };
    std::vector<std::chrono::milliseconds> m_sleep_durations;
    Execution m_execution = Execution::Immediate;
};
struct Stop { bool stop = false; void requestStop() { stop = true; } };
struct Device { std::string m_device_id, m_friendly_name; };
struct Settings {
    std::string current;
    char result;
    int attempts = 0;
    auto enumAvailableDevices() {
        std::vector<Device> devices;
        for (char value : current) devices.push_back({std::string(1, value), "QA"});
        return devices;
    }
    SettingsManagerInterface::RevertResult revertSettings() {
        ++attempts;
        return static_cast<SettingsManagerInterface::RevertResult>(result - '0');
    }
};
struct Scheduler {
    std::vector<std::string> frames;
    std::string trace;
    template<class Task>
    void schedule(Task&& step, SchedulerOptions options) {
        if (options.m_execution == SchedulerOptions::Execution::ScheduledOnly) {
            trace = std::to_string(options.m_sleep_durations.front().count());
        } else trace = "0";
        trace += ":" + std::to_string(options.m_sleep_durations.back().count()) + "|";
        Stop stop;
        Settings settings;
        for (auto& frame : frames) {
            settings.current = frame.substr(1);
            settings.result = frame[0];
            int previous = settings.attempts;
            step(settings, stop);
            trace += previous == settings.attempts ? '-' : settings.result;
            if (stop.stop) break;
        }
    }
};
struct {
    std::chrono::milliseconds config_revert_delay;
    std::unique_ptr<Scheduler> sm_instance = std::make_unique<Scheduler>();
} DD_DATA;
enum class revert_option_e { try_once, try_indefinitely, try_indefinitely_with_delay };
constexpr std::chrono::milliseconds DEFAULT_RETRY_INTERVAL {RETRY_INTERVAL};
std::string toJson(const std::set<std::string>&) { return {}; }
'''.replace("{RETRY_INTERVAL}", f"{{{interval}}}")
main = r'''
int main(int argc, char** argv) {
    DD_DATA.config_revert_delay = std::chrono::milliseconds(std::stoi(argv[1]));
    for (int i = 2; i < argc; ++i) DD_DATA.sm_instance->frames.push_back(argv[i]);
    revert_configuration_unlocked(revert_option_e::try_indefinitely_with_delay);
    std::cout << DD_DATA.sm_instance->trace << "\n";
}
'''
(root / "original.cpp").write_text(reference_source + callback + main, encoding="utf-8")
(root / "candidate.rs").write_text(
    '#[path = ' + json.dumps(policy.as_posix()) + r'''] mod display_release;
use display_release::{DisplayRelease, DisplayRetry, RETRY_INTERVAL};
fn main() {
    let mut args = std::env::args().skip(1);
    let delay = args.next().unwrap();
    print!("{}:{}|", DisplayRelease::read(Some(&delay), None).delay.as_millis(),
        RETRY_INTERVAL.as_millis());
    let mut retry = DisplayRetry::default();
    for frame in args {
        let (result, names) = frame.as_bytes().split_first().unwrap();
        let available = names.iter().copied().collect();
        if !retry.should_attempt(&available) {
            print!("-");
            continue;
        }
        print!("{}", char::from(*result));
        if *result == b'0' { break; }
        if *result == b'2' { retry.wait_for_change(available); }
    }
    println!();
}
''', encoding="utf-8")

cases = []
for choices in itertools.product(
    ("0", "2400"),
    ("1", "1ab", "2ab", "0ab"),
    ("1ab", "2ab", "0ba"),
    ("2a", "2ba", "1b", "0ab"),
    ("0a", "0b", "0ab", "0"),
):
    cases.append({"name": f"retry-{len(cases):03d}", "args": list(choices)})
(root / "inputs.jsonl").write_text("".join(json.dumps(case) + "\n" for case in cases), encoding="utf-8")
subprocess.run([args.cxx.resolve(), "/nologo", "/std:c++20", "/EHsc", "original.cpp", "/Feoriginal.exe"],
               cwd=root, check=True)
subprocess.run([args.rustc.resolve(), "--edition", "2021", "-O", "candidate.rs", "-o", "candidate.exe"],
               cwd=root, check=True)
subprocess.run([args.rust_anything.resolve(), "app", "record", ".", "--no-traps", "--name", "display-retry",
                "--inputs", "inputs.jsonl", "--", "./original.exe"], cwd=root, check=True)
report_path = root / "replay.json"
with report_path.open("w", encoding="utf-8") as output:
    subprocess.run([args.rust_anything.resolve(), "app", "replay", ".", "--build", "./candidate.exe", "--json"],
                   cwd=root, stdout=output, check=True)
report = json.loads(report_path.read_text(encoding="utf-8"))
assert report["passed"] == report["total"] == len(cases) and not report["skipped"], report
print(f"{len(cases)} display recovery retry traces matched. {report_path}")
