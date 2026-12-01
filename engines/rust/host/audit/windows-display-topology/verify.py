"""Record the pinned libdisplaydevice topology calculation and replay it against Rust."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

PIN = "fe7e6a81f65deae91594702e1a185f47229745b9"
SOURCE = Path(__file__).resolve().parent

parser = argparse.ArgumentParser(description=__doc__)
for name in ("libdisplaydevice", "rustc", "rust-anything", "output"):
    parser.add_argument(f"--{name}", type=Path, required=True)
parser.add_argument("--msvc", type=Path, default=Path(r"C:\BuildTools\VC\Tools\MSVC\14.44.35207"))
parser.add_argument("--sdk", type=Path, default=Path(r"C:\Program Files (x86)\Windows Kits\10"))
parser.add_argument("--sdk-version", default="10.0.26100.0")
args = parser.parse_args()
args.output.mkdir(exist_ok=True, parents=True)
work = Path(tempfile.mkdtemp(prefix="topology-", dir=args.output))
msvc = args.msvc.resolve()
sdk = args.sdk.resolve()
bin_dir = msvc / "bin/Hostx64/x64"
sdk_include = sdk / "Include" / args.sdk_version
sdk_lib = sdk / "Lib" / args.sdk_version
env = dict(os.environ)
env["PATH"] = str(bin_dir) + os.pathsep + env["PATH"]
env["LIB"] = os.pathsep.join(map(str, (msvc / "lib/x64", sdk_lib / "ucrt/x64", sdk_lib / "um/x64")))


def run(*cmd, **kwargs):
    return subprocess.run(tuple(map(str, cmd)), check=True, text=True, cwd=work, env=env, **kwargs)


def original(path):
    return run("git", "-C", args.libdisplaydevice.resolve(), "show", f"{PIN}:{path}", capture_output=True).stdout


def block(source, signature):
    start = source.index(signature)
    end = source.index("{", start) + 1
    depth = 1
    while depth:
        depth += (source[end] == "{") - (source[end] == "}")
        end += 1
    return source[start:end]


win = original("src/windows/settings_utils.cpp")
functions = (
    "std::set<std::string> tryGetOtherDevicesInTheSameGroup",
    "std::vector<std::string> joinConfigurableDevices",
    "std::set<std::string> flattenTopology",
    "ActiveTopology computeNewTopology(",
    "std::tuple<ActiveTopology, std::string, std::set<std::string>> computeNewTopologyAndMetadata(",
)
(work / "topology-functions.inc").write_text("\n\n".join(block(win, signature) for signature in functions), encoding="utf-8")
types = original("src/common/include/display_device/types.h")
(work / "device-preparation.inc").write_text(block(types, "enum class DevicePreparation") + ";\n", encoding="utf-8")
for name in ("reference.cpp", "candidate.rs"):
    shutil.copy2(SOURCE / name, work / name)
shutil.copy2(SOURCE.parent.parent / "src/display_preparation.rs", work / "display_preparation.rs")
includes = (msvc / "include", *(sdk_include / item for item in ("ucrt", "shared", "um")))
run(bin_dir / "cl.exe", "/nologo", "/EHsc", "/std:c++20", "/MT", "/O2",
    *(f"/I{include}" for include in includes), "reference.cpp", "/Fe:original.exe")
run(args.rustc.resolve(), "--edition=2024", "-C", f"linker={bin_dir / 'link.exe'}",
    "-O", "candidate.rs", "-o", "candidate.exe")

cases = []
for label, primary, topology, explicit in (
    ("single", "A", "A", ("A", "B")),
    ("extended", "B", "A/B/C", ("A", "B", "D")),
    ("primary-mirror", "B,A", "B,A/C", ("A", "B", "C", "D")),
    ("secondary-mirror", "A", "C,B/A/D", ("B", "C", "D", "E")),
    ("two-mirrors", "C,A", "C,A/D,B", ("A", "B", "C", "D", "E")),
):
    for mode in ("verify", "active", "primary", "only"):
        for target in ("", *explicit):
            cases.append({"name": f"{label}-{mode}-{target or 'default'}", "args": [mode, target, primary, topology]})
with (work / "inputs.jsonl").open("w", encoding="utf-8") as output:
    for case in cases:
        output.write(json.dumps(case) + "\n")

tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--timeout", "5", "--name", "display-topology",
    "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as output:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
result = json.loads((work / "replay.json").read_text(encoding="utf-8"))
assert result["passed"] == result["total"] == len(cases) and not result["skipped"], result
print(f"Passed {len(cases)} topology replays in {work}")
