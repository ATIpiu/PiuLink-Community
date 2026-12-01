"""Record the pinned Android control shutdown and replay the shipping Rust/C adapter."""
import argparse
import itertools
import json
from pathlib import Path
import re
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
for option in ("rust-anything", "rustc", "output"):
    parser.add_argument("--" + option, type=Path, required=True)
args = parser.parse_args()
here = Path(__file__).resolve().parent
repo = here.parents[5]
native = Path("piulink-android/app/src/main/jni/moonlight-core/moonlight-common-c/src")
pin = "b7c8f995c8a336672adc393989783d1964e0f234"
tool = args.rust_anything.resolve()

args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="android-control-stop-", dir=args.output)).resolve()


def run(*command, **kwargs):
    return subprocess.run(command, cwd=work, check=True, **kwargs)


source = run("git", "-C", repo, "show", f"{pin}:{native.as_posix()}/ControlStream.c",
             stdout=subprocess.PIPE, encoding="utf-8").stdout
start = source.index("int stopControlStream(void) {")
end = source.index("// Called by the input stream", start)
(work / "original.inc").write_text(source[start:end])
linger = re.search(r"^#define CONTROL_STREAM_LINGER_TIMEOUT_SEC \d+$", source, re.MULTILINE)
(work / "timeout.inc").write_text(linger.group() + "\n")

run(args.rustc.resolve(), "--edition=2021", "--crate-type=staticlib", "-C", "panic=abort", "-O",
    repo / "engines/rust/integration/wire/android_control_stop.rs", "-o", "stop.lib")
common = ["cl.exe", "/nologo", "/std:c11", "/O2", "/MT", f"/I{work}", f"/I{repo/native}"]
run(*common, here / "driver.c", "/Fe:original.exe")
run(*common, "/DRUST_STOP", here / "driver.c", "stop.lib", "ntdll.lib", "userenv.lib", "ws2_32.lib",
    "advapi32.lib", "bcrypt.lib", "synchronization.lib", "/Fe:candidate.exe")

cases = [{"name": f"enet-{enet}-tcp-{tcp}-rfi-{rfi}-flip-{flip}",
          "args": list(map(str, (enet, tcp, rfi, flip)))}
         for enet, tcp, rfi, flip in itertools.product(range(3), range(2), range(2), range(2))]
(work / "inputs.jsonl").write_text("".join(json.dumps(case) + "\n" for case in cases))
run(tool, "app", "record", ".", "--no-traps", "--name", "control-stop", "--inputs", "inputs.jsonl",
    "--", "./original.exe")
with (work / "replay.json").open("w") as output:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
report = json.loads((work / "replay.json").read_text())
if (report["passed"], report["total"], report["skipped"]) != (len(cases), len(cases), 0):
    raise RuntimeError("Control shutdown traces differ")
print(f"{len(cases)} matching control shutdown traces; {work / 'replay.json'}")
