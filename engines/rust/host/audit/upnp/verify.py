"""Replay Sunshine's mapping routine versus the Rust Host's port policy."""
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
    source = args.source / "src/upnp.cpp"
    native = source.read_text(encoding="utf-8")
    start = native.index("    bool map_upnp_port(")
    end = native.index("\n    /**", start)
    cl = shutil.which("cl.exe")
    if not cl:
        parser.error("Run from an x64 MSVC developer prompt.")
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="upnp-", dir=args.output)).resolve()

    def write(name, content):
        (work / name).write_text(content, encoding="utf-8")

    def run(*command, **kwargs):
        return subprocess.run(command, cwd=work, check=True, **kwargs)

    write("mapping.inc", native[start:end])
    run(cl, "/nologo", "/std:c++20", "/EHsc", "/MD", "/D_CRT_SECURE_NO_WARNINGS", "/I", work,
        "/Feoriginal.exe", here / "original.cpp")
    run(args.rustc.resolve(), "--edition=2021", "-Awarnings", here / "candidate.rs", "-o", work / "candidate.exe")

    ports = (("TCP", 48010, "RTSP"), ("UDP", 47998, "Video"), ("UDP", 48000, "Audio"),
             ("UDP", 47999, "Control"), ("TCP", 47989, "Client HTTP"), ("TCP", 47984, "Client HTTPS"))
    rows = [{"name": f"{mode}-{port}-{lease}-{static}",
             "args": [mode, str(lease), str(static), proto, str(port), f"Sunshine - {name}"]}
            for (proto, port, name), mode, (lease, static) in itertools.product(
                ports, ("missing", "static", "dynamic"), ((0, 0), (0, 718), (725, 0), (725, 718)))]
    write("inputs.jsonl", "".join(json.dumps(row) + "\n" for row in rows))
    rust_anything = args.rust_anything.resolve()
    run(rust_anything, "app", "record", ".", "--no-traps", "--name", "windows-upnp-policy",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as out:
        run(rust_anything, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=out)
    result = json.loads(report.read_text(encoding="utf-8"))
    assert (result["passed"], result["total"], result["skipped"]) == (len(rows), len(rows), 0), report
    differences = {}
    for mode in ("foreign", "unknown", "unauthorized"):
        arguments = [mode, "0", "0", "TCP", "48010", "Sunshine - RTSP"]
        old = run(work / "original.exe", *arguments, text=True, capture_output=True).stdout
        new = run(work / "candidate.exe", *arguments, text=True, capture_output=True).stdout
        assert "add TCP" in old and new == "lookup\nready=0\n"
        differences[mode] = {"original": old, "candidate": new}
    write("intentional-differences.json", json.dumps(differences, indent=2) + "\n")
    print(f"{len(rows)} matching traces and three intentional conflict/lookup differences: {report}")


if __name__ == "__main__":
    main()
