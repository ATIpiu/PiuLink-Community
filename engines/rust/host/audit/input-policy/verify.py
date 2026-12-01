"""Record the pinned Sunshine input gates and scroll handlers with RustAnything."""
import argparse
import itertools
import json
from pathlib import Path
import random
import re
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
for option in ("source", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument(f"--{option}", type=Path, required=True)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="input-policy-", dir=args.output)).resolve()
source = (args.source / "src/input.cpp").read_text(encoding="utf-8")
scroll = []
for packet in ("PNV_SCROLL_PACKET", "PSS_HSCROLL_PACKET"):
    start = source.index(f"  void passthrough(std::shared_ptr<input_t> &input, {packet} packet)")
    end = source.index("\n  }", start) + len("\n  }")
    scroll.append(source[start:end])
(work / "scroll.inc").write_text("\n".join(scroll), encoding="utf-8")

gates = []
for name, packet in (("key", "PNV_KEYBOARD_PACKET"), ("unicode", "PNV_UNICODE_PACKET"),
                     ("relative", "PNV_REL_MOUSE_MOVE_PACKET"), ("absolute", "PNV_ABS_MOUSE_MOVE_PACKET"),
                     ("button", "PNV_MOUSE_BUTTON_PACKET"), ("touch", "PSS_TOUCH_PACKET"),
                     ("pen", "PSS_PEN_PACKET")):
    handler = re.search(rf"^  void passthrough\([^\n]*\b{packet} packet\) \{{", source, re.MULTILINE)
    if not handler:
        raise RuntimeError(f"Original {packet} handler was not found")
    gate = re.match(r"\s*if \(!config::input\.(?:keyboard|mouse)\) \{\s*return;\s*\}", source[handler.end():])
    if not gate:
        raise RuntimeError(f"Original {packet} gate was not found at the handler entry")
    gates.append(f"bool {name}() {{{gate[0].replace('return;', 'return false;')} return true; }}")
(work / "gates.inc").write_text("\n".join(gates), encoding="utf-8")


def run(*command, **kwargs):
    return subprocess.run(command, cwd=work, check=True, **kwargs)


run(args.cxx.resolve(), "/nologo", "/EHsc", "/O2", "/std:c++20", "/I" + str(work),
    audit / "original.cpp", "/Fe:original.exe")
run(args.rustc.resolve(), "--edition=2021", "-A", "dead_code", "-O", audit / "candidate.rs", "-o", "candidate.exe")
traces = [[], ["v30", "v30", "v30", "v30"], ["h-119", "v119", "h-1", "v1"],
          ["v119", "v-120", "v-119", "h120", "h-1", "h-119"],
          ["v119", "h-119", "r", "v1", "h-1"], ["v0", "h0", "v-32768", "h32767"],
          ["h32767", "v-32768", "h32767", "v-32768", "h-32768", "v32767"]]
randomizer = random.Random(1695)
for _ in range(5):
    traces.append([f"{randomizer.choice('vh')}{randomizer.randrange(-360, 361)}" for _ in range(48)])
rows = [{"name": f"{flags}-{index}", "args": [flags, *trace]}
        for flags in map("".join, itertools.product("01", repeat=3))
        for index, trace in enumerate(traces)]
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8")
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "input-policy", "--inputs", "inputs.jsonl", "--", "./original.exe")
report = work / "replay.json"
with report.open("w", encoding="utf-8") as file:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=file)
result = json.loads(report.read_text(encoding="utf-8"))
if result["passed"] != len(rows) or result["total"] != len(rows) or result["skipped"]:
    raise RuntimeError(f"incomplete input policy replay: {report}")
print(f"{len(rows)} input gate and wheel traces passed: {report}")
