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
parser.add_argument("--paths", action="store_true", help="compare CCD path selection and virtual mode packets")
parser.add_argument("--probe-sunshine", type=Path, help="with --paths, replay the pinned Sunshine encoder gate")
args = parser.parse_args()
if args.probe_sunshine and not args.paths:
    parser.error("--probe-sunshine requires --paths")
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


def write_blocks(name, source, signatures):
    (work / name).write_text("\n\n".join(block(source, signature) for signature in signatures), encoding="utf-8")


def topology_cases():
    win = original("src/windows/settings_utils.cpp")
    write_blocks("topology-functions.inc", win, (
        "std::set<std::string> tryGetOtherDevicesInTheSameGroup",
        "std::vector<std::string> joinConfigurableDevices",
        "std::set<std::string> flattenTopology",
        "ActiveTopology computeNewTopology(",
        "std::tuple<ActiveTopology, std::string, std::set<std::string>> computeNewTopologyAndMetadata(",
    ))
    types = original("src/common/include/display_device/types.h")
    (work / "device-preparation.inc").write_text(block(types, "enum class DevicePreparation") + ";\n", encoding="utf-8")
    settings = original("src/windows/settings_manager_apply.cpp")
    predicate = next(
        line.strip() for line in settings.splitlines()
        if "const bool new_topology_contains_all_current_topology_devices" in line
    )
    (work / "capture-audio.inc").write_text(
        "bool capture_audio(const ActiveTopology& topology_before_changes, const ActiveTopology& new_topology) {\n"
        + predicate.replace("win_utils::", "") + "\n"
        + "return !new_topology_contains_all_current_topology_devices;\n}\n",
        encoding="utf-8",
    )
    for label, primary, topology, explicit in (
        ("single", "A", "A", ("A", "B")),
        ("extended", "B", "A/B/C", ("A", "B", "D")),
        ("primary-mirror", "B,A", "B,A/C", ("A", "B", "C", "D")),
        ("secondary-mirror", "A", "C,B/A/D", ("B", "C", "D", "E")),
        ("two-mirrors", "C,A", "C,A/D,B", ("A", "B", "C", "D", "E")),
    ):
        for mode in ("verify", "active", "primary", "only"):
            for target in ("", *explicit):
                yield {"name": f"{label}-{mode}-{target or 'default'}", "args": [mode, target, primary, topology]}


def path_cases():
    win = original("src/windows/win_api_utils.cpp")
    write_blocks("path-adapter.inc", win, (
        "bool operator!=(const LUID", "std::string toString(const LUID",
    ))
    write_blocks("path-selection.inc", win, (
        "bool isAvailable(", "bool isActive(", "void setActive(",
        "void setSourceIndex(", "void setTargetIndex(", "void setDesktopIndex(", "void setCloneGroupId(",
        "std::optional<ValidatedDeviceInfo> getDeviceInfoForValidPath(",
        "PathSourceIndexDataMap collectSourceDataForMatchingPaths(",
        "std::vector<DISPLAYCONFIG_PATH_INFO> makePathsForNewTopology(",
    ))
    first = "A,pa,0,1,8,1,1"
    alternate = "A,pa,0,1,1,0,1"
    shared = "B,pb,0,1,8,0,1"
    extended = "B,pb,0,1,1,0,1"
    other_adapter = "C,pc,0,2,8,0,1"
    def scenario(name, groups, rows):
        return {"name": name, "args": [groups, ";".join(rows)]}
    for label, paths in (
        ("complete", (first, alternate, extended, shared, other_adapter)),
        ("answer-by-priority", (first, alternate, shared, extended, other_adapter)),
        ("insufficient-source", (first, shared, other_adapter)),
        ("mirror-missing-shared-source", (first, extended, other_adapter)),
        ("inactive-preferred", (alternate, shared, extended, other_adapter)),
        ("skip-stale-path", ("X,px,0,1,8,1,0", first, ",ignored,0,1,1,0,1", alternate, shared, extended, other_adapter)),
    ):
        for groups in ("A", "B", "A,B", "B,A", "A/B", "B/A", "A,C/B", "B/C,A"):
            yield scenario(f"{label}-{groups}", groups, paths)
    for name, groups, paths in (
        ("empty-topology", "", (first,)),
        ("no-paths", "A", ()),
        ("missing-device", "X", (first,)),
        ("same-monitor-different-id", "A", (first, "X,pa,0,1,2,0,1")),
        ("same-id-different-monitor", "A", (first, "A,pz,0,1,2,0,1")),
        ("different-adapter-one-monitor", "A", (first, "A,pa,0,2,2,0,1")),
        ("duplicate-source", "A", (first, "A,pa,0,1,8,0,1")),
        ("active-path-out-of-order", "A", (alternate, first)),
        ("second-active-path", "A", (first, "A,pa,0,1,2,1,1")),
        ("empty-interface", "A", ("A,,0,1,8,0,1",)),
    ):
        yield scenario(name, groups, paths)


def probe_cases():
    win = original("src/windows/win_api_utils.cpp")
    write_blocks("probe-modes.inc", win, (
        "std::optional<UINT32> getSourceIndex(",
        "const DISPLAYCONFIG_SOURCE_MODE *getSourceMode(",
    ))
    devices = original("src/windows/win_display_device_general.cpp")
    start = devices.index("const auto source_id_index")
    stop = devices.index("const auto display_name", start)
    (work / "probe-source.inc").write_text(devices[start:stop], encoding="utf-8")
    video = run("git", "-C", args.probe_sunshine.resolve(), "show",
                "14ffa6fdaa53f7b51512be2b3d24f3939695403c:src/video.cpp", capture_output=True).stdout
    write_blocks("probe-allow.inc", video, ("bool allow_encoder_probing()",))
    # sourceModeInfoIdx 0 selects a SOURCE, 1 a TARGET, 2 is out of range, 65535 is invalid.
    for name, paths in (
        ("empty", ""),
        ("active", "A,pa,0,1,5,1,1"),
        ("inactive", "A,pa,0,1,5,0,1"),
        ("all-inactive", "A,pa,0,1,5,0,1;B,pb,0,1,6,0,1"),
        ("other-active", "A,pa,0,1,5,0,1;B,pb,0,1,6,1,1"),
        ("cloned", "A,pa,0,1,5,1,1;B,pb,0,1,5,1,1"),
        ("alternate", "A,pa,0,1,5,1,1;A,pa,0,1,6,0,1"),
        ("stale", "A,pa,0,1,5,1,0;B,pb,0,1,5,0,1"),
        ("no-interface", "A,,0,1,5,1,1"),
        ("duplicate-source", "A,pa,0,1,5,0,1;A,pa,0,1,5,0,1"),
        ("inconsistent-identity", "A,pa,0,1,5,0,1;A,pb,0,1,5,0,1"),
        ("active-out-of-order", "A,pa,0,1,5,0,1;A,pa,0,1,6,1,1"),
    ):
        for index in (0, 1, 2, 65535):
            yield {"name": f"probe-{name}-{index}", "args": [f"probe:{index}", paths]}


if args.paths:
    cases = list(path_cases())
    if args.probe_sunshine:
        cases.extend(probe_cases())
    reference, candidate, module = "paths_reference.cpp", "paths_candidate.rs", "display_path_selection.rs"
    name = "display-topology-paths"
else:
    cases = list(topology_cases())
    reference, candidate, module = "reference.cpp", "candidate.rs", "display_preparation.rs"
    name = "display-topology"
for filename in (reference, candidate):
    shutil.copy2(SOURCE / filename, work / filename)
shutil.copy2(SOURCE.parent.parent / "src" / module, work / module)
includes = (msvc / "include", *(sdk_include / item for item in ("ucrt", "shared", "um")))
run(bin_dir / "cl.exe", "/nologo", "/EHsc", "/std:c++20", "/MT", "/O2",
    *(["/DPROBE_FIXTURE"] if args.probe_sunshine else []), *(f"/I{include}" for include in includes), reference, "/Fe:original.exe")
run(args.rustc.resolve(), "--edition=2024", "-C", f"linker={bin_dir / 'link.exe'}",
    "-O", candidate, "-o", "candidate.exe")

with (work / "inputs.jsonl").open("w", encoding="utf-8") as output:
    for case in cases:
        output.write(json.dumps(case) + "\n")

tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--timeout", "5", "--name", name,
    "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as output:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
result = json.loads((work / "replay.json").read_text(encoding="utf-8"))
assert result["passed"] == result["total"] == len(cases) and not result["skipped"], result
if args.paths:
    collision = ("A/B", "A,pa,1,23,8,1,1;B,pb,12,3,8,1,1")
    original_result = run(work / "original.exe", *collision, capture_output=True).stdout.strip()
    candidate_result = run(work / "candidate.exe", *collision, capture_output=True).stdout.strip()
    assert original_result == "rejected"
    assert candidate_result == (
        "selected 0:4294901760:4294967295:1 1:4294901761:4294967295:1"
    )
    (work / "adapter-collision.json").write_text(
        json.dumps({"original": original_result, "rust": candidate_result}, indent=2) + "\n",
        encoding="utf-8",
    )
print(f"Passed {len(cases)} topology replays in {work}")
