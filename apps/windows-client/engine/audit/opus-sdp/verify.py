"""Compare Windows receive-side Opus negotiation to the pinned Moonlight C code."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("source", "cc", "rustc", "rust-anything", "output"):
        parser.add_argument("--" + option, type=Path, required=True)
    args = parser.parse_args()
    audit = Path(__file__).resolve().parent
    portable = audit.parents[4] / "engines/rust/integration/portable"
    common = args.source.resolve() / "moonlight-common-c/moonlight-common-c"
    manifest = json.loads((audit.parents[1] / "upstream.json").read_text())
    def pinned(name):
        return subprocess.check_output(
            ["git", "-C", common, "show", f"{manifest['moonlightCommonCommit']}:src/{name}"],
            text=True,
        )

    source = pinned("RtspConnection.c")
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="client-opus-sdp-", dir=args.output)).resolve()
    cc = args.cc.resolve()
    env = dict(os.environ, PATH=str(cc.parent) + os.pathsep + os.environ["PATH"])

    def run(*command, **options):
        subprocess.run(command, cwd=work, env=env, check=True, **options)

    start = source.index("static int parseOpusConfigFromParamString(")
    end = source.index("// Parse the server port from the Transport header", start)
    companion = source[start:end]
    start = source.index("static int parseOpusConfigurations(")
    end = source.index("static bool parseUrlAddrFromRtspUrlString", start)
    (work / "opus.inc").write_text(companion + source[start:end], encoding="utf-8")
    (work / "Limelight.h").write_text(pinned("Limelight.h"), encoding="utf-8")
    run(cc, "-std=c11", "-O2", "-I", work,
        audit / "reference.c", "-o", "original.exe")
    shutil.copyfile(portable / "client_opus_sdp.rs", work / "client_opus_sdp.rs")
    shutil.copyfile(audit / "candidate.rs", work / "candidate.rs")
    run(args.rustc.resolve(), "--edition=2021", "-O", "candidate.rs", "-o", "candidate.exe")

    cases = []

    def add(channels, payload):
        cases.append({"name": f"opus-{channels}-{len(cases)}", "args": [str(channels), payload]})

    for channels in range(1, 9):
        prefix = f"a=fmtp:97 surround-params={channels}"
        normal = "42" + "".join(str(index) for index in range(channels))
        high = f"{channels}0" + "".join(str(index) for index in reversed(range(channels)))
        add(channels, "")
        add(channels, "a=fmtp:98 surround-params=642012345")
        add(channels, prefix + normal)
        add(channels, "v=0|" + prefix + normal + "|" + prefix + high + "|")
        for length in range(len(normal)):
            add(channels, prefix + normal[:length])
            add(channels, prefix + normal + "|" + prefix + high[:length])
        for index in range(len(normal)):
            add(channels, prefix + normal[:index] + "x" + normal[index + 1:])
            add(channels, prefix + normal + "|" + prefix + high[:index] + "x" + high[index + 1:])
        add(channels, prefix + normal + "|" + prefix + high + "|" + prefix + "malformed")
    (work / "inputs.jsonl").write_text("".join(json.dumps(case) + "\n" for case in cases), encoding="utf-8")
    rust_anything = args.rust_anything.resolve()
    run(rust_anything, "app", "record", ".", "--no-traps", "--name", "windows-client-opus-sdp",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(rust_anything, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    result = json.loads(report.read_text(encoding="utf-8"))
    if (result["passed"], result["total"], result["skipped"]) != (len(cases), len(cases), 0):
        raise RuntimeError(f"Incomplete Opus negotiation replay at {report}")
    print(f"{len(cases)} matching Opus negotiations at {report}")


if __name__ == "__main__":
    main()
