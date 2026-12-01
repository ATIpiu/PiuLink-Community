"""Record the retained Sunshine WGC backend on the active Windows desktop."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

parser = argparse.ArgumentParser()
for name in ("source", "cxx", "candidate", "rust-anything", "output"):
    parser.add_argument("--" + name, required=True, type=Path)
parser.add_argument("--outputs", type=int, nargs="+", default=[0])
args = parser.parse_args()
audit = Path(__file__).resolve().parent
platform = args.source / "src/platform/windows"
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="wgc-", dir=args.output)).resolve()

header = (platform / "display.h").read_text(encoding="utf8")
start = header.index("  class wgc_capture_t {")
end = header.index("\n  };", start) + len("\n  };")
test_class = header[start:end].replace("  public:", """  public:
    bool cursor_visible() const { return capture_session.IsCursorCaptureEnabled(); }
""", 1)
(work / "original-class.inc").write_text(test_class, encoding="utf8")
source = (platform / "display_wgc.cpp").read_text(encoding="utf8")
start = source.index("namespace platf {")
end = source.index("  int display_wgc_ram_t::init(")
(work / "original-wgc.inc").write_text(source[start:end] + "}\n", encoding="utf8")

environment = dict(os.environ, PATH=os.pathsep.join([str(args.cxx.resolve().parent), os.environ["PATH"]]))


def run(*cmd, **kwargs):
    return subprocess.run(cmd, cwd=work, env=environment, check=True, **kwargs)


run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work,
    audit / "original.cpp", "-ld3d11", "-ldxgi", "-ldxguid", "-lruntimeobject", "-lole32", "-loleaut32",
    "-o", "original.exe")
rows = [
    {"name": f"{index}-{depth}-{scenario}", "args": [str(index), depth, scenario]}
    for index in args.outputs
    for depth in ("sdr", "hdr")
    for scenario in ("normal", "invalid", "recover", "cursor")
]
for row in rows:
    _, depth, scenario = row["args"]
    lines = run(work / "original.exe", *row["args"], capture_output=True, text=True).stdout.splitlines()
    if scenario in ("invalid", "recover"):
        assert lines and lines.pop(0) == "rejected", row["name"]
    if scenario == "invalid":
        assert not lines, row["name"]
    else:
        format_code = 10 if depth == "hdr" else 87
        if scenario == "cursor":
            assert lines[:3] == ["cursor=0", "cursor=0", "cursor=1"], row["name"]
            del lines[:3]
        assert len(lines) == 1 and re.fullmatch(rf"[1-9]\d*x[1-9]\d* format={format_code}", lines[0]), row["name"]
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "wgc", "--inputs", "inputs.jsonl",
    "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf8") as report:
    run(tool, "app", "replay", ".", "--build", args.candidate.resolve(), "--json", stdout=report)
report = json.loads((work / "replay.json").read_text())
assert report["passed"] == report["total"] == len(rows) and not report["skipped"], report
print(work / "replay.json")
