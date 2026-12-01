"""Compare pinned callback suppression and termination error classification."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
for field in ("source", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument("--" + field, type=Path, required=True)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
manifest = json.loads((audit.parents[1] / "upstream.json").read_text())
source = args.source.resolve()
common = source / "moonlight-common-c/moonlight-common-c"
for repo, key in ((source, "upstreamCommit"), (common, "moonlightCommonCommit")):
    actual = subprocess.check_output(["git", "-C", repo, "rev-parse", "HEAD"], text=True).strip()
    if actual != manifest[key]:
        raise ValueError(f"Expected {manifest[key]}, found {actual} in {repo}")


def original(repo, file):
    return subprocess.check_output(["git", "-C", repo, "show", f"HEAD:{file}"], text=True)


args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="client-termination-", dir=args.output)).resolve()
native = original(common, "src/Connection.c")
start = native.index("static void terminationCallbackThreadFunc(")
end = native.index("static bool parseRtspPortNumberFromUrl", start)
(work / "dispatch.inc").write_text(native[start:end])
(work / "codes.inc").write_text("\n".join(re.findall(r"^#define ML_ERROR_\w+ +-?\d+$", original(common, "src/Limelight.h"), re.M)))
qt = original(source, "app/streaming/session.cpp")
start = qt.index("    switch (errorCode)", qt.index("void Session::clConnectionTerminated("))
end = qt.index("    SDL_LogError", start)
switch = qt[start:end]
cases = re.findall(r"^    (case ML_ERROR_\w+:)$", switch, re.M)
if len(cases) != 6:
    raise ValueError("Unexpected native error categories")
hex_expression = re.search(r"bool hexError = ([^;]+);", switch).group(1).replace("qAbs", "std::abs")
labels = [f"{case} return {category};" for case, category in zip(cases, (0, 1, 2, 3, 3, 4))]
(work / "classify.inc").write_text("\n".join(["switch (reason) {", *labels,
    f"default: return {hex_expression.replace('errorCode', 'reason')} ? 6 : 5;", "}\n"]))
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])


def run(*command, **kwargs):
    return subprocess.run(command, cwd=work, env=env, check=True, **kwargs)


run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work, audit / "original.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-O", audit / "candidate.rs", "-o", "candidate.exe")
cases = {
    "explicit-interrupt": "a s i t -1 q d a s q d",
    "early-failure": "a q t -102 q i d a q s q d",
    "late-duplicate": "a s t -104 i t -100 t 0 q d t -1 d a s t 0 q d",
    "normal-disconnect": "a q s q i d a s q i d",
}
for reason in (0, -100, -101, -102, -103, -104, -1, 1, -1000, 1000, -1001, 1001, -2139298691):
    cases[f"report-{reason}"] = f"a s c {reason} t {reason} q t -105 d a s q d"
(work / "inputs.jsonl").write_text("".join(json.dumps({"name": name, "args": [trace]}) + "\n" for name, trace in cases.items()))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "windows-client-termination", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text())
if result["passed"] != len(cases) or result["total"] != len(cases) or result["skipped"]:
    raise RuntimeError(f"Incomplete termination replay: {work / 'replay.json'}")
print(f"{len(cases)} matching Windows termination traces; {work / 'replay.json'}")
