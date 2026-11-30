"""Compare the Windows RTSP handshake against the pinned Moonlight C session."""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("source", "rustc", "rust-anything", "output"):
        parser.add_argument("--" + key, type=Path, required=True)
    args = parser.parse_args()
    here = Path(__file__).resolve().parent
    portable = here.parents[4] / "engines/rust/integration/portable"
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(portable))
    from client import rtsp_handshake, rtsp_record

    manifest = json.loads((here.parents[1] / "upstream.json").read_text(encoding="utf-8"))
    common = args.source.resolve() / "moonlight-common-c/moonlight-common-c"

    def read(name):
        return subprocess.check_output(
            ["git", "-C", common, "show", f"{manifest['moonlightCommonCommit']}:src/{name}"],
            text=True,
        )

    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="windows-rtsp-handshake-", dir=args.output)).resolve()

    def run(*command, directory=work, **options):
        return subprocess.run(command, cwd=directory, check=True, **options)

    def write(name, data):
        (work / name).write_text(data, encoding="utf-8")

    native = read("RtspConnection.c")
    start = native.index("static bool parseUrlAddrFromRtspUrlString(")
    write("url.inc", native[start:native.index("// SDP attributes are in the form", start)])
    defines = read("Limelight.h")
    defines = [line for line in defines.splitlines()
               if re.match(r"^#define (STREAM_CFG_|CHANNEL_COUNT_FROM_AUDIO_|VIDEO_FORMAT_|SCM_|CAPABILITY_SLOW_OPUS_DECODER)", line)]
    internal = read("Limelight-internal.h")
    start = internal.index("#define APP_VERSION_AT_LEAST(")
    defines.append(internal[start:internal.index("\n\n", start)])
    defines.append(re.search(r"^#define HIGH_AUDIO_BITRATE_THRESHOLD .*$", internal, re.M)[0])
    write("constants.inc", "\n".join(defines) + "\n")
    original = work / "original"
    candidate = work / "candidate"
    original.mkdir()
    candidate.mkdir()
    (original / "handshake.inc").write_text(native[native.index("// Perform RTSP Handshake"):], encoding="utf-8")
    source = rtsp_handshake(rtsp_record(native))
    (candidate / "handshake.inc").write_text(
        source[source.index("extern uint32_t pl_client_rtsp_video_format("):], encoding="utf-8",
    )
    shutil.copyfile(portable / "client_rtsp_handshake.inc", candidate / "piulink_rtsp_handshake.inc")
    lib = work / "client_rtsp_handshake.lib"
    run(args.rustc.resolve(), "--edition=2021", "--crate-type=staticlib", "-C", "panic=abort",
        "-O", portable / "client_rtsp_handshake.rs", "-o", lib)
    cl = shutil.which("cl.exe")
    if not cl:
        parser.error("Run from an x64 MSVC developer command prompt.")
    flags = ["/nologo", "/TC", "/W3", "/I", work]
    run(cl, *flags, "/I", original, "/Fooriginal.obj", "/Feoriginal.exe", here / "driver.c")
    run(cl, *flags, "/I", candidate, "/DPORTED", "/Focandidate.obj", "/Fecandidate.exe",
        here / "driver.c", "/link", lib, "ntdll.lib", "ws2_32.lib", "userenv.lib", "bcrypt.lib",
        "advapi32.lib", "dbghelp.lib", "synchronization.lib")

    default = (7, 1, 431)
    session_url = "rtspenc://[2001:db8::1]:48010/"

    def args_for(version=default, bitrate=15000, channels=2, remote=0, slow=0, url=session_url,
                 client=0xff05, server=0x7f0300, sdp=15, failure=0, step=0, free_trace=0):
        return list(map(str, (*version, bitrate, channels, remote, slow, url,
                              client, server, sdp, failure, step, free_trace)))

    cases = []
    seen = set()

    def add(label, **kwargs):
        values = args_for(**kwargs)
        key = tuple(values)
        if key not in seen:
            seen.add(key)
            cases.append({"name": f"{label}-{len(cases)}", "args": values})

    for version in ((3,0,0), (4,0,0), (5,0,403), (5,0,404), (6,9,1), (7,0,431),
                    (7,1,430), default, (8,0,0)):
        for mode in ({}, {"bitrate": 14999}, {"url": "-"}, {"url": "invalid"},
                     {"channels": 6, "remote": 1}, {"slow": 1},
                     {"url": "rtsp://m.dev/" + "x" * 300}):
            add("version", version=version, **mode)
    for client in (1, 5, 0x100, 0xf00, 0x1000, 0xf000, 0xff05, 0x8000, 0x0a01):
        for server in (0, 0x7f0300, 0x020200, 0x280000, 0x140000):
            for sdp in (0, 1, 2, 15):
                add("codec", client=client, server=server, sdp=sdp)
    for step in range(9):
        version = (7,1,430) if step > 6 else default
        add("socket-error", version=version, failure=1, step=step)
        add("rtsp-status", version=version, failure=2, step=step)
    for failure in (3, 4, 5, 6):
        add("response-effect", failure=failure, step=-1)
    for failure in (7, 8, 9):
        add("enet-open", version=(7,1,403), failure=failure, url="rtsp://192.0.2.1:48010/")

    write("inputs.jsonl", "".join(json.dumps(case) + "\n" for case in cases))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-client-rtsp-handshake",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    result = json.loads(report.read_text(encoding="utf-8"))
    if (result["passed"], result["total"], result["skipped"]) != (len(cases), len(cases), 0):
        raise ValueError(f"Incomplete RTSP handshake replay at {report}")

    def measure(exe, failure, step):
        raw = run(work / exe, *args_for(failure=failure, step=step, free_trace=1),
                  text=True, stdout=subprocess.PIPE).stdout
        counts = re.search(r"responses=(\d+) releases=(\d+)", raw)
        return raw, tuple(map(int, counts.groups()))

    for failure, step in ((2, 2), (3, 1), (4, 2)):
        _, (old_responses, old_releases) = measure("original.exe", failure, step)
        _, (responses, releases) = measure("candidate.exe", failure, step)
        assert old_responses == responses == releases == old_releases + 1
    for failure, step in ((10, 2), (11, 1), (12, 2), (13, 2)):
        trace, (responses, releases) = measure("candidate.exe", failure, step)
        assert "result=-1" in trace and responses == releases and "request 3 " not in trace
    print(f"{len(cases)} matching RTSP handshakes and seven explicit cleanup or rejection checks at {report}")


if __name__ == "__main__":
    main()
