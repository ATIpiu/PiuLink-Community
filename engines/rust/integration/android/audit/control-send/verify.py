"""Replay the Android control sender's ENet service and wait decisions."""
import argparse
import itertools
import json
from pathlib import Path
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
for name in ("rust-anything", "rustc", "output"):
    parser.add_argument("--" + name, type=Path, required=True)
args = parser.parse_args()
here = Path(__file__).resolve().parent
repo = here.parents[5]
native = Path("piulink-android/app/src/main/jni/moonlight-core/moonlight-common-c/src")
control = native / "ControlStream.c"
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="android-control-send-", dir=args.output)).resolve()


def run(*command, **kwargs):
    return subprocess.run(command, cwd=work, check=True, **kwargs)


def service_block(source):
    begin = source.index("    if (!moreData && packetQueued)")
    end = source.index("    // Remove the free callback", begin)
    return source[begin:end]


pin = "8114d079345d"
source = run("git", "-C", repo, "show", f"{pin}:{control.as_posix()}",
             capture_output=True, encoding="utf-8").stdout
common = ["cl.exe", "/nologo", "/std:c11", "/O2", "/MT", f"/I{work}", f"/I{repo/native}"]
(work / "service-block.inc").write_text(service_block(source))
run(*common, here / "driver.c", "/Fe:original.exe")
(work / "service-block.inc").write_text(service_block((repo / control).read_text(encoding="utf-8")))
run(args.rustc.resolve(), "--edition=2021", "--crate-type=staticlib", "-C", "panic=abort", "-O",
    repo / "engines/rust/integration/wire/android_control_send.rs", "-o", "send.lib")
run(*common, "/DCANDIDATE", here / "driver.c", "send.lib", "ntdll.lib", "userenv.lib",
    "ws2_32.lib", "advapi32.lib", "bcrypt.lib", "synchronization.lib", "/Fe:candidate.exe")

scenarios = [(1, 1, 1, 0, 1), (1, 0, 0, 0, 1), (0, 1, 0, 0, 1)]
for reliable, event, trigger in itertools.product((0, 1), range(6), (1, 2, 10, 11)):
    scenarios.append((reliable, 0, 1, event, trigger))
cases = [{"name": "-".join(map(str, case)), "args": list(map(str, case))} for case in scenarios]
(work / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in cases))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "android-control-send",
    "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w") as output:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
report = json.loads((work / "replay.json").read_text())
assert (report["passed"], report["total"], report["skipped"]) == (len(cases), len(cases), 0)
print(f"{len(cases)} original traces matched. {work}")
