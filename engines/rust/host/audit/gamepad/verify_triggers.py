"""Replay the pinned Sunshine controller trigger factories and wire serializers."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile


def between(text, start, end):
    index = text.index(start)
    return text[index:text.index(end, index + len(start))]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("source", "cxx", "rustc", "rust-anything", "output"):
        parser.add_argument("--" + name, required=True, type=Path)
    args = parser.parse_args()
    audit = Path(__file__).resolve().parent
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="trigger-feedback-", dir=args.output)).resolve()

    def write(name, data):
        (work / name).write_text(data, encoding="utf-8")

    def run(*command, **kwargs):
        return subprocess.run(command, cwd=work, check=True, **kwargs)

    common = (args.source / "src/platform/common.h").read_text(encoding="utf-8")
    stream = (args.source / "src/stream.cpp").read_text(encoding="utf-8")
    factories = between(common, "  enum class gamepad_feedback_e", "\n  using feedback_queue_t")
    packed_types = []
    for name in ("control_header_v2", "control_rumble_triggers_t", "control_adaptive_triggers_t"):
        packed_types.append(between(stream, f"  struct {name} {{", "\n  };") + "\n  };")
    type_table = between(stream, "constexpr int IDX_START_A", "\nnamespace asio")
    pack = re.search(r"#pragma pack\(push,\s*1\)", stream).group()
    write("original_types.h", "\n".join([
        factories, type_table, pack, *packed_types, "#pragma pack(pop)", "",
    ]))
    write("original_rumble.inc", between(stream, "      control_rumble_triggers_t plaintext;", "      BOOST_LOG"))
    write("original_adaptive.inc", between(stream, "      control_adaptive_triggers_t plaintext;", "      std::array"))
    compiler = args.cxx.resolve()
    env = dict(os.environ, PATH=str(compiler.parent) + os.pathsep + os.environ["PATH"])
    run(compiler, "-std=c++20", "-O2", "-static", "-I", work, audit / "trigger_original.cpp",
        "-o", "original.exe", env=env)

    gamepad = (audit.parents[1] / "src/gamepad.rs").read_text(encoding="utf-8")
    enum_index = gamepad.index("pub enum Feedback")
    declaration = gamepad.rindex("#[derive", 0, enum_index)
    candidate = (audit / "trigger_candidate.rs").read_text(encoding="utf-8")
    write("candidate.rs", gamepad[declaration:gamepad.index("pub struct Gamepads", enum_index)] + candidate)
    run(args.rustc.resolve(), "--edition", "2021", "-A", "dead_code", "-O", "candidate.rs", "-o", "candidate.exe")

    cases = [
        ["rumble", 0, 0, 0],
        ["rumble", 1, 65535, 0],
        ["rumble", 2, 0, 65535],
        ["rumble", 0x1234, 0x5678, 0x9ABC],
        ["rumble", 0x8000, 0x0102, 0x0304],
        ["rumble", 65535, 65535, 65535],
    ]
    for step, (index, flags) in enumerate(((0, 0), (1, 4), (17, 8), (128, 12), (4097, 255), (65535, 12))):
        left = bytes((17 + step * 31 + offset * 7) % 256 for offset in range(10))
        right = bytes((211 - step * 19 - offset * 13) % 256 for offset in range(10))
        cases.append(["adaptive", index, flags, step, 255 - step, left.hex(), right.hex()])
    inputs = [{"name": f"trigger-{index:02}", "args": list(map(str, case))}
              for index, case in enumerate(cases)]
    write("inputs.jsonl", "".join(json.dumps(item) + "\n" for item in inputs))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "trigger-feedback",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    replay = json.loads(report.read_text(encoding="utf-8"))
    assert (replay["passed"], replay["total"], replay["skipped"]) == (len(cases), len(cases), 0), report
    print(f"{len(cases)} matching complete trigger plaintext packets at {report}")


if __name__ == "__main__":
    main()
