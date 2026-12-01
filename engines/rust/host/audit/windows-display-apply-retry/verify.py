"""Compare pinned Sunshine's display scheduler with a proposed Rust apply retry policy."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

SUNSHINE = "14ffa6fdaa53f7b51512be2b3d24f3939695403c"
LIBDISPLAY = "fe7e6a81f65deae91594702e1a185f47229745b9"
SOURCE = Path(__file__).resolve().parent

parser = argparse.ArgumentParser(description=__doc__)
for argument in ("sunshine", "libdisplaydevice", "rustc", "rust-anything", "output"):
    parser.add_argument(f"--{argument}", type=Path, required=True)
parser.add_argument("--msvc", type=Path, default=Path(r"C:\BuildTools\VC\Tools\MSVC\14.44.35207"))
parser.add_argument("--windows-sdk", type=Path, default=Path(r"C:\Program Files (x86)\Windows Kits\10"))
parser.add_argument("--sdk-version", default="10.0.26100.0")
args = parser.parse_args()

args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="display-retry-", dir=args.output)).resolve()
msvc = args.msvc.resolve()
bin_dir = msvc / "bin/Hostx64/x64"
sdk = args.windows_sdk.resolve()
sdk_inc = sdk / "Include" / args.sdk_version
sdk_lib = sdk / "Lib" / args.sdk_version
env = dict(os.environ)
env["PATH"] = str(bin_dir) + os.pathsep + env["PATH"]
env["LIB"] = os.pathsep.join(map(str, (msvc / "lib/x64", sdk_lib / "ucrt/x64", sdk_lib / "um/x64")))


def run(*cmd, **kwargs):
    return subprocess.run(tuple(map(str, cmd)), cwd=work, env=env, check=True, text=True, **kwargs)


def git_blob(repository, pin, filename):
    return run("git", "-C", repository.resolve(), "show", f"{pin}:{filename}", capture_output=True).stdout


def extract_block(source, signature):
    start = source.index(signature)
    opening = source.index("{", start)
    depth = 1
    end = opening + 1
    while depth:
        depth += (source[end] == "{") - (source[end] == "}")
        end += 1
    return source[start:end]


def write(path, contents):
    path = work / path
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(contents, encoding="utf-8", newline="\n")


def collect_trace(binary, arguments, include_timing=False):
    if include_timing:
        arguments = (*arguments, "timing")
    lines = run(binary, *arguments, capture_output=True, timeout=24).stdout.splitlines()
    if not lines or lines[-1] != "idle":
        raise AssertionError(f"scheduler unexpectedly still armed after {arguments}: {lines}")
    if include_timing:
        timed = [line.rsplit("@", maxsplit=1) for line in lines[:-1]]
        return [event for event, _ in timed], [int(elapsed) for _, elapsed in timed]
    return lines[:-1]


callbacks = git_blob(args.sunshine, SUNSHINE, "src/display_device.cpp")
interval = re.search(r"constexpr std::chrono::milliseconds DEFAULT_RETRY_INTERVAL \{5000\};", callbacks)
assert interval is not None, "expected pinned display retry interval"
write(
    "pinned-display-callbacks.inc",
    "\n\n".join(
        (
            "static " + interval.group(),
            extract_block(callbacks, "enum class revert_option_e") + ";",
            extract_block(callbacks, "void revert_configuration_unlocked("),
            extract_block(callbacks, "void configure_display(const SingleDisplayConfiguration &config)"),
            extract_block(callbacks, "void revert_configuration()"),
        )
    ),
)
common = "src/common/"
manager = git_blob(args.libdisplaydevice, LIBDISPLAY, common + "include/display_device/settings_manager_interface.h")
write("pinned-result-enums.inc", "\n\n".join(extract_block(manager, f"enum class {name}") + ";" for name in ("ApplyResult", "RevertResult")))
for file in ("include/display_device/retry_scheduler.h", "include/display_device/logging.h", "retry_scheduler.cpp", "logging.cpp"):
    write(file, git_blob(args.libdisplaydevice, LIBDISPLAY, common + file))

for file in ("reference.cpp", "candidate.rs"):
    shutil.copy2(SOURCE / file, work)
includes = ("include", msvc / "include", sdk_inc / "ucrt", sdk_inc / "shared", sdk_inc / "um")
run(bin_dir / "cl.exe", "/nologo", "/EHsc", "/W4", "/std:c++20", "/MT", "/O2",
    *(f"/I{include}" for include in includes), "reference.cpp", "retry_scheduler.cpp", "logging.cpp", "/Fe:original.exe")
rust_compile = (args.rustc.resolve(), "--edition=2024", "-C", f"linker={bin_dir / 'link.exe'}", "-O", "candidate.rs")
run(*rust_compile, "-o", "candidate.exe")
run(*rust_compile, "--test", "-o", "candidate-tests.exe")
run(work / "candidate-tests.exe")

scenarios = json.loads((SOURCE / "scenarios.json").read_text(encoding="utf-8"))


def arguments(case):
    return case["first"], case["replacement"], case["action"], str(len(case["trace"]))


def check(case):
    case_args = arguments(case)
    timer_trace = "delays" in case
    if timer_trace:
        observed, times = collect_trace(work / "original.exe", case_args, include_timing=True)
        elapsed = [second - first for first, second in zip(times, times[1:])]
        assert len(elapsed) == len(case["delays"]), (case["name"], elapsed)
        for actual, expected in zip(elapsed, case["delays"]):
            assert max(0, expected - 100) <= actual <= expected + 1000, (case["name"], expected, actual)
    else:
        observed = collect_trace(work / "original.exe", case_args)
        elapsed = []
    candidate = collect_trace(work / "candidate.exe", case_args)
    assert observed == case["trace"], (case["name"], observed)
    assert candidate == case.get("candidate", observed), (case["name"], candidate)
    return {"name": case["name"], "original": observed, "candidate": candidate, "gaps_ms": elapsed}


with ThreadPoolExecutor(max_workers=4) as pool:
    reports = list(pool.map(check, scenarios))
matches = [case for case in scenarios if "candidate" not in case]
write("inputs.jsonl", "".join(json.dumps({"name": case["name"], "args": arguments(case)}) + "\n" for case in matches))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--timeout", "24", "--name", "display-apply-retry", "--inputs", "inputs.jsonl",
    "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as output:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
replay = json.loads((work / "replay.json").read_text(encoding="utf-8"))
assert replay["passed"] == replay["total"] == len(matches) and not replay["skipped"], replay

write("summary.json", json.dumps({
    "sunshine": SUNSHINE, "libdisplaydevice": LIBDISPLAY,
    "matches": len(matches), "policy_differences": len(scenarios) - len(matches), "scenarios": reports,
}, indent=2) + "\n")
print(f"Passed {len(matches)} RustAnything replays and {len(scenarios) - len(matches)} divergence checks in {work}")
