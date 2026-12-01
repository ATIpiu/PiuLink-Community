"""Replay the patched Qt C++ virtual-gamepad parser against the Rust ABI."""
import argparse
import json
import os
from pathlib import Path
import subprocess


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cl", type=Path, required=True)
    parser.add_argument("--rustc", type=Path, required=True)
    parser.add_argument("--rust-anything", type=Path, required=True)
    parser.add_argument("--vcvars", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    audit = Path(__file__).resolve().parent
    work = args.output.resolve()
    work.mkdir(parents=True, exist_ok=True)
    (work / "reference.cpp").write_text((audit / "reference.cpp").read_text(encoding="utf-8"), encoding="utf-8")
    portable = audit.parents[4] / "engines/rust/integration/portable/windows_bridge_policy.rs"
    candidate = (audit / "candidate.rs").read_text(encoding="utf-8")
    candidate = candidate.replace("__PORTABLE_POLICY__", portable.as_posix())
    (work / "candidate.rs").write_text(candidate, encoding="utf-8")
    anything = args.rust_anything.resolve()
    env = dict(os.environ, PATH=str(anything.parent) + os.pathsep + os.environ["PATH"])
    cl_command = (
        f'call {args.vcvars.resolve()} amd64 >nul && '
        f'{args.cl.resolve()} /nologo /O2 /EHsc reference.cpp /Fe:original.exe'
    )
    subprocess.run(["cmd.exe", "/d", "/s", "/c", cl_command], cwd=work, env=env, check=True)
    subprocess.run([
        str(args.rustc.resolve()), "--edition=2021", "-O", "candidate.rs", "-o", "candidate.exe"
    ], cwd=work, env=env, check=True)

    cases = []

    def add(name, line):
        cases.append({"name": name, "args": [line]})

    base = '"command":"setVirtualGamepad","buttons":1,"leftX":-2,"leftY":3,"rightX":-4,"rightY":5,"leftTrigger":6,"rightTrigger":7'
    def make(fields, marker='"command":"setVirtualGamepad"'):
        return "{" + marker + ("," + fields if fields else "") + "}"

    add("normal", make(base.split(",", 1)[1]))
    add("fields-permuted", '{"leftX":-32768,"buttons":16777215,"rightTrigger":255,"rightY":32767,"leftTrigger":0,"leftY":0,"rightX":0,"command":"setVirtualGamepad"}')
    add("prefix-garbage", make('"buttons":15tail,"leftX":-2.9,"leftY":+3x,"rightX":4,"rightY":5,"leftTrigger":6,"rightTrigger":7'))
    add("leading-whitespace", make('"buttons":  +5rest,"leftX": -1,"leftY":2,"rightX":3,"rightY":4,"leftTrigger":5,"rightTrigger":6'))
    add("wrong-marker-spacing", make(base.split(",", 1)[1], marker='"command": "setVirtualGamepad"'))
    add("not-gamepad", make(base.split(",", 1)[1], marker='"command":"other"'))
    add("duplicate-first-wins", make('"buttons":1,"buttons":16777216,"leftX":0,"leftY":0,"rightX":0,"rightY":0,"leftTrigger":0,"rightTrigger":0'))
    for field, low, high in [("buttons", 0, 0xFFFFFF), ("leftX", -32768, 32767), ("leftY", -32768, 32767), ("rightX", -32768, 32767), ("rightY", -32768, 32767), ("leftTrigger", 0, 255), ("rightTrigger", 0, 255)]:
        rest = {"buttons": "1", "leftX": "0", "leftY": "0", "rightX": "0", "rightY": "0", "leftTrigger": "0", "rightTrigger": "0"}
        for edge, value in (("low", low), ("high", high), ("below", low - 1), ("above", high + 1)):
            fields = dict(rest, **{field: str(value)})
            add(f"{field}-{edge}", make(",".join(f'"{key}":{value}' for key, value in fields.items())))
    for token in ("", "x", "+", "-", "2147483648", "-2147483649", "999999999999999999999999"):
        add(f"buttons-token-{len(cases)}", make(f'"buttons":{token},"leftX":0,"leftY":0,"rightX":0,"rightY":0,"leftTrigger":0,"rightTrigger":0'))
    add("missing-trigger", make('"buttons":0,"leftX":0,"leftY":0,"rightX":0,"rightY":0,"leftTrigger":0'))

    (work / "inputs.jsonl").write_text("".join(json.dumps(case) + "\n" for case in cases), encoding="utf-8")
    subprocess.run([str(anything), "app", "record", ".", "--no-traps", "--name", "windows-qt-virtual-gamepad",
                    "--inputs", "inputs.jsonl", "--", "./original.exe"], cwd=work, env=env, check=True)
    with (work / "replay.json").open("w", encoding="utf-8") as report:
        subprocess.run([anything, "app", "replay", ".", "--build", "./candidate.exe", "--json"],
                       cwd=work, env=env, check=True, stdout=report)
    result = json.loads((work / "replay.json").read_text(encoding="utf-8"))
    case_count = len((work / "inputs.jsonl").read_text(encoding="utf-8").splitlines())
    if (result["passed"], result["total"], result["skipped"]) != (case_count, case_count, 0):
        raise RuntimeError(f"incomplete differential: {result}")
    print(f"{case_count} matching C++/Rust inputs; report={work / 'replay.json'}")


if __name__ == "__main__":
    main()
