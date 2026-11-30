"""Compare the Windows RTSP TCP exchange with the pinned Moonlight implementation."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("source", "rustc", "rust-anything", "output"):
        parser.add_argument("--" + key, type=Path, required=True)
    args = parser.parse_args()
    here = Path(__file__).resolve().parent
    portable = here.parents[4] / "engines/rust/integration/portable"
    manifest = json.loads((here.parents[1] / "upstream.json").read_text())
    common = args.source.resolve() / "moonlight-common-c/moonlight-common-c"

    def read(name):
        return subprocess.check_output(
            ["git", "-C", common, "show", f"{manifest['moonlightCommonCommit']}:src/{name}"],
            text=True,
        )

    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="windows-rtsp-tcp-", dir=args.output)).resolve()
    env = dict(os.environ)

    def run(*command, **options):
        return subprocess.run(command, cwd=work, env=env, check=True, **options)

    original = read("RtspConnection.c")
    first = original.index("static bool transactRtspMessageTcp(")
    transaction = original[first:original.index("static bool transactRtspMessage(", first)]
    sockets = read("PlatformSockets.c")
    first = sockets.index("int sendMtuSafe(")
    send = sockets[first:sockets.index("int enableNoDelay(", first)]
    (work / "original.inc").write_text(send + transaction, encoding="utf-8")
    shutil.copyfile(portable / "client_rtsp_tcp.inc", work / "client_rtsp_tcp.inc")
    lib = work / "client_rtsp_tcp.lib"
    run(args.rustc.resolve(), "--edition=2021", "--crate-type=staticlib", "-C", "panic=abort",
        "-O", portable / "client_rtsp_tcp.rs", "-o", lib)
    flags = ["/nologo", "/TC", "/W3", "/I", work]
    cl = shutil.which("cl.exe")
    if not cl:
        parser.error("Run this verifier from an x64 MSVC developer command prompt.")
    run(cl, *flags, "/Fooriginal.obj", "/Feoriginal.exe", here / "driver.c")
    run(cl, *flags, "/DPORTED", "/Focandidate.obj", "/Fecandidate.exe", here / "driver.c",
        "/link", lib, "ntdll.lib", "ws2_32.lib", "userenv.lib", "bcrypt.lib", "advapi32.lib",
        "dbghelp.lib", "synchronization.lib")

    cases = []

    def add(scenario, request=1100, reply=32781, fragment=1501):
        cases.append({"name": f"{scenario}-{len(cases)}",
                      "args": [scenario, *map(str, (request, reply, fragment))]})

    for size in (0, 1, 535, 536, 537, 1072, 1100, 16000):
        add("ok", request=size)
    for size in (0, 1, 16383, 16384, 16385, 32768, 1048576):
        add("ok", reply=size, fragment=16384)
    for outcome in ("retry", "refused", "connect-error", "cancel", "cancel-late",
                    "seal-error", "send-error", "send-late-error", "timeout", "timeout-late",
                    "poll-error", "poll-late-error", "read-error", "read-late-error",
                    "parse-error", "local-address-present", "local-address-error"):
        add(outcome)
    (work / "inputs.jsonl").write_text("".join(json.dumps(case) + "\n" for case in cases), encoding="utf-8")
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-client-rtsp-tcp",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    result = json.loads(report.read_text(encoding="utf-8"))
    if (result["passed"], result["total"], result["skipped"]) != (len(cases), len(cases), 0):
        raise ValueError(f"Incomplete RTSP TCP replay at {report}")

    def measure(exe, scenario, reply=19):
        raw = run(work / exe, scenario, "1100", str(reply), "16384",
                  text=True, stdout=subprocess.PIPE).stdout
        return [int(field) for field in raw.split()]

    expected = measure("original.exe", "ok")
    old_short = measure("original.exe", "short-send")
    short = measure("candidate.exe", "short-send")
    assert old_short[14] < 1100 and short[14] == 1100 and short[17] == expected[17]
    assert short[0] == 1 and short[7] > expected[7] and short[12] == 1
    zero = measure("candidate.exe", "send-zero")
    assert zero[:2] == [0, 10054] and zero[7:13] == [1, 0, 0, 0, 0, 1]
    oversized = measure("candidate.exe", "ok", 1048577)
    assert oversized[0] == 0 and oversized[10:13] == [0, 0, 1]
    print(f"{len(cases)} matching RTSP TCP exchanges and three deliberate corrections at {report}")


if __name__ == "__main__":
    main()
