"""Replay Sunshine IPv6 firewall discovery outcomes and pinhole requests."""
import argparse
import itertools
import json
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("source", "rustc", "rust-anything", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    here = Path(__file__).resolve().parent
    native = (args.source / "src/upnp.cpp").read_text(encoding="utf-8")
    start = native.index("    bool create_ipv6_pinholes()")
    end = native.index("\n    /**", start)
    cl = shutil.which("cl.exe")
    if not cl:
        parser.error("Run from an x64 MSVC developer prompt.")
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="upnp-v6-", dir=args.output)).resolve()

    def write(name, content):
        (work / name).write_text(content, encoding="utf-8")

    def run(*command, **kwargs):
        return subprocess.run(command, cwd=work, check=True, **kwargs)

    write("pinhole.inc", native[start:end])
    run(cl, "/nologo", "/std:c++20", "/EHsc", "/MD", "/D_CRT_SECURE_NO_WARNINGS", "/I", work,
        "/Feoriginal.exe", here / "pinhole-original.cpp")
    run(args.rustc.resolve(), "--edition=2021", "-Awarnings", here / "pinhole-candidate.rs",
        "-o", work / "candidate.exe")

    scenarios = list(itertools.product(("allowed", "disconnected"), (0, 1, 3, 6), (0, 1, 0b100010), (47989, 48001)))
    scenarios.extend((scenario, 6, 0, 47989) for scenario in (
        "discovery-error", "no-device", "not-igd", "no-service", "status-error", "blocked",
    ))
    rows = [{"name": f"{scenario}-{cutoff}-{mask}-{base}", "args": [scenario, str(cutoff), str(mask), str(base)]}
            for scenario, cutoff, mask, base in scenarios]
    write("inputs.jsonl", "".join(json.dumps(row) + "\n" for row in rows))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-upnp-v6-policy",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as out:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=out)
    result = json.loads(report.read_text(encoding="utf-8"))
    assert (result["passed"], result["total"], result["skipped"]) == (len(rows), len(rows), 0), report
    arguments = ("disabled-but-allowed", "6", "0", "47989")
    old = run(work / "original.exe", *arguments, text=True, capture_output=True).stdout
    new = run(work / "candidate.exe", *arguments, text=True, capture_output=True).stdout
    assert old.count("add *") == 6 and "add *" not in new
    write("intentional-difference.json", json.dumps({"original": old, "candidate": new}, indent=2) + "\n")
    print(f"{len(rows)} matching pinhole policy traces, one intentional firewall-status difference: {report}")


if __name__ == "__main__":
    main()
