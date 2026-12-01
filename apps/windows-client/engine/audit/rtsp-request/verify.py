"""Compare Windows RTSP request bytes with the original Moonlight builder."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("source", "cargo", "rust-anything", "output"):
        parser.add_argument("--" + key, type=Path, required=True)
    args = parser.parse_args()
    here = Path(__file__).resolve().parent
    portable = here.parents[4] / "engines/rust/integration/portable"
    manifest = json.loads((here.parents[1] / "upstream.json").read_text(encoding="utf-8"))
    common = args.source.resolve() / "moonlight-common-c/moonlight-common-c"

    def read(name):
        return subprocess.check_output(
            ["git", "-C", common, "show", f"{manifest['moonlightCommonCommit']}:src/{name}"], text=True,
        )

    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="windows-rtsp-request-", dir=args.output)).resolve()

    def run(*command, **options):
        return subprocess.run(command, cwd=work, check=True, **options)

    def write(name, data):
        (work / name).write_text(data, encoding="utf-8")

    native = read("RtspConnection.c")
    first = native.index("// Create RTSP Option")
    init = native[first:native.index("#define ENCRYPTED_RTSP_BIT", first)]
    first = native.index("// Send RTSP OPTIONS request")
    write("original.inc", init + native[first:native.index("static int parseOpusConfigFromParamString(", first)])
    original_parser = read("RtspParser.c")
    first = original_parser.index("static int getMessageLength(")
    end = original_parser.index("\n}", first) + len("\n}")
    constructors = original_parser.index("// Create new RTSP message struct with response data")
    write("parser.inc", original_parser[first:end] + "\n" + original_parser[constructors:])
    write("Rtsp.h", read("Rtsp.h"))
    header = read("Limelight-internal.h")
    first = header.index("#define APP_VERSION_AT_LEAST(")
    write("version.inc", header[first:header.index("\n\n", first)] + "\n")
    shutil.copyfile(portable / "client_rtsp_request.inc", work / "client_rtsp_request.inc")
    cl = shutil.which("cl.exe")
    if not cl:
        parser.error("Run from an x64 MSVC developer command prompt.")
    target = work / "target"
    run(args.cargo.resolve(), "build", "--release", "--locked", "--manifest-path",
        portable / "Cargo.toml", "--target-dir", target)
    flags = ["/nologo", "/TC", "/W3", "/MD", "/I", work]
    run(cl, *flags, "/Fooriginal.obj", "/Feoriginal.exe", here / "driver.c")
    run(cl, *flags, "/DPORTED", "/Focandidate.obj", "/Fecandidate.exe", here / "driver.c",
        "/link", target / "release/piulink_stream_core.lib", "ntdll.lib", "ws2_32.lib",
        "userenv.lib", "bcrypt.lib", "advapi32.lib", "dbghelp.lib", "synchronization.lib")

    def values(step, version=(7,1,431), enet=0, session=1, seq=1, sdp=91, failure=0, client=14):
        return list(map(str, (step, *version, client, enet, session, seq, sdp, failure)))

    cases = []

    def add(step, **kwargs):
        cases.append({"name": f"rtsp-request-{len(cases)}", "args": values(step, **kwargs)})

    for version, client in (((3,0,2),10), ((5,0,403),12), ((6,0,7),13), ((7,1,430),14), ((7,1,431),14)):
        for enet in (0, 1):
            for step in range(9):
                add(step, version=version, client=client, enet=enet)
            for step in (0, 1, 2, 3, 4):
                add(step, version=version, client=client, enet=enet, session=0, seq=257)
    for payload in (0, 1, 16, 536, 1621):
        for enet in (0, 1):
            add(5, sdp=payload, enet=enet, session=2, seq=1234)
    for step in range(9):
        add(step, failure=2, seq=777)
    add(5, failure=1, seq=44)
    add(0, seq=-2147483648, client=-2147483648)
    add(0, seq=2147483646, client=2147483647)

    write("inputs.jsonl", "".join(json.dumps(case) + "\n" for case in cases))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-client-rtsp-request",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    result = json.loads(report.read_text(encoding="utf-8"))
    if (result["passed"], result["total"], result["skipped"]) != (len(cases), len(cases), 0):
        raise ValueError(f"Incomplete RTSP request replay at {report}")

    for step, parameters, seq, sdp_calls in (
        (5, {"session": 0}, 2, 0), (6, {"session": 0}, 2, 0),
        (5, {"sdp": -1}, 2, 1), (1, {"seq": 2147483647}, 2147483647, 0),
    ):
        trace = run(work / "candidate.exe", *values(step, **parameters),
                    text=True, stdout=subprocess.PIPE).stdout.strip()
        assert trace == f"ok=0 error=-1 seq={seq} sdp_calls={sdp_calls} releases={sdp_calls} exchange_calls=0"
    print(f"{len(cases)} matching RTSP requests and four explicit rejection checks at {report}")


if __name__ == "__main__":
    main()
