"""Record decisions of the shipped Sunshine policy DLL for actual NVENC access units."""
import argparse
import ctypes as C
import json
from pathlib import Path
import subprocess
import sys
import tempfile


def project_trace(side, path, dll=None):
    current = ceiling = 13000
    if side == "original":
        lib = C.CDLL(str(dll))
        pointer, u32 = C.c_void_p, C.c_uint32
        for name, result, arguments in (
            ("new", pointer, []), ("free", None, [pointer]),
            ("reset", None, [pointer, u32, u32]), ("enable", None, [pointer, C.c_uint8]),
            ("ceiling", None, [pointer, u32]), ("applied", None, [pointer, u32]),
            ("observe", u32, [pointer, C.c_uint64, u32, C.c_uint8]),
        ):
            func = getattr(lib, "pl_rate_" + name)
            func.restype, func.argtypes = result, arguments
        state = lib.pl_rate_new()
        assert state
        lib.pl_rate_reset(state, ceiling, 60)
    try:
        for line in Path(path).read_text().splitlines():
            frame, cmd, size, qp, idr, decision, applied = line.split()
            if side == "original":
                if cmd == "manual":
                    current = ceiling = 10000
                    lib.pl_rate_ceiling(state, ceiling)
                elif cmd in ("enable", "disable"):
                    lib.pl_rate_enable(state, cmd == "enable")
                    if cmd == "disable" and current != ceiling:
                        current = ceiling
                        lib.pl_rate_applied(state, current)
                decision = lib.pl_rate_observe(state, int(size), int(qp), int(idr))
                if decision:
                    current = decision
                    lib.pl_rate_applied(state, current)
                applied = current
            print(frame, decision, applied)
    finally:
        if side == "original":
            lib.pl_rate_free(state)


def verify():
    parser = argparse.ArgumentParser()
    for key in ("dll", "candidate", "rust-anything", "output"):
        parser.add_argument("--" + key, required=True, type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="content-rate-", dir=args.output)).resolve()
    cases = []
    for codec in range(3):
        path = work / f"codec-{codec}.txt"
        with path.open("w") as trace:
            subprocess.run([args.candidate.resolve(), str(codec), "13000", "trace", "0"],
                           stdout=trace, check=True)
        rows = [line.split() for line in path.read_text().splitlines()]
        assert len(rows) == 1080 and all(int(row[2]) > 0 for row in rows)
        assert [int(row[5]) for row in rows if int(row[5])] == [7800, 6000, 10000]
        assert int(rows[400][6]) == 13000 and int(rows[-1][6]) == 10000
        cases.append({"name": f"nvenc-content-{codec}", "args": [str(path)]})
    (work / "inputs.jsonl").write_text("".join(json.dumps(case) + "\n" for case in cases))
    tool = args.rust_anything.resolve()
    command = [sys.executable, str(Path(__file__).resolve())]
    subprocess.run([tool, "app", "record", ".", "--name", "nvenc-content", "--no-traps",
                    "--inputs", "inputs.jsonl", "--", *command, "original", str(args.dll.resolve())],
                   check=True, cwd=work)
    with (work / "replay.json").open("w") as output:
        subprocess.run([tool, "app", "replay", ".", "--build",
                        subprocess.list2cmdline([*command, "candidate"]), "--json"],
                       check=True, cwd=work, stdout=output)
    result = json.loads((work / "replay.json").read_text())
    assert result["passed"] == result["total"] == 3 and not result["skipped"]
    print(work)


if __name__ == "__main__":
    if sys.argv[1:2] == ["original"]:
        project_trace("original", sys.argv[3], sys.argv[2])
    elif sys.argv[1:2] == ["candidate"]:
        project_trace("candidate", sys.argv[2])
    else:
        verify()
