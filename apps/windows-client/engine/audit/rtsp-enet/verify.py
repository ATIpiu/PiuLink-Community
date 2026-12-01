"""Replay the pinned Moonlight ENet RTSP exchange against the Windows Rust binding."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("source", "rustc", "rust-anything", "output"):
        parser.add_argument("--" + key, type=Path, required=True)
    parser.add_argument("--enet-lib", type=Path, help="Built Moonlight common static library for loopback tests")
    args = parser.parse_args()
    here = Path(__file__).resolve().parent
    portable = here.parents[4] / "engines/rust/integration/portable"
    manifest = json.loads((here.parents[1] / "upstream.json").read_text(encoding="utf-8"))
    common = args.source.resolve() / "moonlight-common-c/moonlight-common-c"
    native = subprocess.check_output(
        ["git", "-C", common, "show", f"{manifest['moonlightCommonCommit']}:src/RtspConnection.c"], text=True,
    )
    start = native.index("static bool transactRtspMessageEnet(")
    end = native.index("// Send RTSP message and get response over TCP", start)
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="windows-rtsp-enet-", dir=args.output)).resolve()

    def run(*command, **options):
        return subprocess.run(command, cwd=work, check=True, **options)

    def write(name, data):
        (work / name).write_text(data, encoding="utf-8")

    write("original.inc", native[start:end])
    shutil.copyfile(portable / "client_rtsp_enet.inc", work / "client_rtsp_enet.inc")
    lib = work / "client_rtsp_enet.lib"
    run(args.rustc.resolve(), "--edition=2021", "--crate-type=staticlib", "-C", "panic=abort",
        "-O", portable / "client_rtsp_enet.rs", "-o", lib)
    cl = shutil.which("cl.exe")
    if not cl:
        parser.error("Run from an x64 MSVC developer command prompt.")
    flags = ["/nologo", "/TC", "/W3", "/MD", "/I", work]
    rust_link = [lib, "ntdll.lib", "ws2_32.lib", "userenv.lib", "bcrypt.lib",
                 "advapi32.lib", "dbghelp.lib", "synchronization.lib"]
    run(cl, *flags, "/Fooriginal.obj", "/Feoriginal.exe", here / "driver.c")
    run(cl, *flags, "/DPORTED", "/Focandidate.obj", "/Fecandidate.exe", here / "driver.c", "/link", *rust_link)

    cases = []

    def add(failure=0, step=0, expects=1, sends=1, head=32768, body=1569):
        cases.append({"name": f"enet-{len(cases)}",
                      "args": list(map(str, (failure, step, expects, sends, head, body, 0)))})

    for expects in (0, 1):
        for sends in (0, 1):
            for head, body in ((17, 4), (0, 2), (9001, 0), (173, 60000), (65536, 983040)):
                add(expects=expects, sends=sends, head=head, body=body)
    for failure, step in ((1, 0), (2, 1), (2, 2), (3, 1), (3, 2),
                          (4, 1), (4, 2), (5, 1), (5, 2), (6, 0)):
        add(failure, step)
    write("inputs.jsonl", "".join(json.dumps(case) + "\n" for case in cases))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-client-rtsp-enet",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    result = json.loads(report.read_text(encoding="utf-8"))
    if (result["passed"], result["total"], result["skipped"]) != (len(cases), len(cases), 0):
        raise ValueError(f"Incomplete RTSP ENet replay at {report}")

    def run_candidate(*values):
        return run(work / "candidate.exe", *map(str, values), text=True, stdout=subprocess.PIPE).stdout

    for header, body, expected in ((1048577, 0, "destroy 101"), (1048576, 1, "destroy 102")):
        bounded = run_candidate(0, 0, 1, 1, header, body, 0)
        assert expected in bounded and "parse " not in bounded and "result=0 error=-1" in bounded
    encrypted = run_candidate(0, 0, 1, 1, 19, 10, 1)
    assert encrypted == "Encrypted RTSP requires TCP\nresult=0 error=-1\n"
    print(f"{len(cases)} matching RTSP ENet exchanges and three explicit rejection checks at {report}")

    if args.enet_lib:
        includes = ["/I", common / "enet/include"]
        native_link = [args.enet_lib.resolve(), "ws2_32.lib", "winmm.lib", "iphlpapi.lib"]
        run(cl, *flags, *includes, "/Foloopback-original.obj", "/Feloopback-original.exe",
            here / "loopback.c", "/link", *native_link)
        run(cl, *flags, *includes, "/DPORTED", "/Foloopback-candidate.obj", "/Feloopback-candidate.exe",
            here / "loopback.c", "/link", *native_link, *rust_link)
        for executable in ("loopback-original.exe", "loopback-candidate.exe"):
            run(work / executable, timeout=25)


if __name__ == "__main__":
    main()
