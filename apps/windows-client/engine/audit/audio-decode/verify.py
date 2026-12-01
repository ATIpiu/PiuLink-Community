"""Replay the Windows receive-side audio decoder input against pinned Moonlight C."""
import argparse
from itertools import product
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("source", "cargo", "rust-anything", "output"):
        parser.add_argument("--" + key, type=Path, required=True)
    args = parser.parse_args()
    here = Path(__file__).resolve().parent
    portable = here.parents[4] / "engines/rust/integration/portable"
    wire = portable.parent / "wire"
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(portable))
    from client import windows_audio_decode

    manifest = json.loads((here.parents[1] / "upstream.json").read_text(encoding="utf-8"))
    qt = args.source.resolve()
    common = qt / "moonlight-common-c/moonlight-common-c"
    libs = qt / "libs/windows"

    def read(name):
        return subprocess.check_output(
            ["git", "-C", common, "show", f"{manifest['moonlightCommonCommit']}:src/{name}"],
            text=True,
        )

    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="windows-audio-decode-", dir=args.output)).resolve()

    def run(*command, **options):
        return subprocess.run(command, cwd=work, check=True, **options)

    def write(name, data):
        (work / name).write_text(data, encoding="utf-8")

    cl = shutil.which("cl.exe")
    if not cl:
        parser.error("Run from an x64 MSVC developer command prompt.")
    native = read("AudioStream.c")
    start = native.index("static void decodeInputData(")
    write("original.inc", native[start:native.index("static void AudioReceiveThreadProc(", start)])
    video = read("Video.h")
    start = video.index("typedef struct _RTP_PACKET {")
    rtp = video[start:video.index("} RTP_PACKET, *PRTP_PACKET;", start) + len("} RTP_PACKET, *PRTP_PACKET;")]
    start = native.index("#define MAX_PACKET_SIZE")
    end = "} QUEUED_AUDIO_PACKET, *PQUEUED_AUDIO_PACKET;"
    write("packets.inc", rtp + "\n" + native[start:native.index(end, start) + len(end)])
    write("PlatformCrypto.h", read("PlatformCrypto.h"))
    write("platform.inc", read("PlatformCrypto.c").removeprefix('#include "Limelight-internal.h"\n'))
    generated = windows_audio_decode(native)
    assert '#include "piulink_audio_decode.inc"' in generated and "PltDecryptMessage" not in generated
    assert "audioDecryptionCtx" not in generated and generated.count("decodeInputData(") == 3
    shutil.copyfile(portable / "client_audio_decode.inc", work / "piulink_audio_decode.inc")
    shutil.copyfile(wire / "android_audio_decode.h", work / "piulink_audio_decode.h")
    shutil.copyfile(libs / "lib/x64/libcrypto-3-x64.dll", work / "libcrypto-3-x64.dll")
    openssl = libs / "lib/x64/libcrypto.lib"
    flags = ["/nologo", "/TC", "/W3", "/I", work, "/I", libs / "include/x64",
             "/I", libs / "include"]
    run(cl, *flags, "/Fooriginal.obj", "/Feoriginal.exe", here / "driver.c", "/link", openssl)
    target = work / "target"
    run(args.cargo.resolve(), "build", "--locked", "--offline", "--release", "--manifest-path",
        portable / "Cargo.toml", "--target-dir", target)
    run(cl, *flags, "/DPORTED", "/Focandidate.obj", "/Fecandidate.exe", here / "driver.c",
        "/link", openssl, target / "release/piulink_stream_core.lib", "ntdll.lib",
        "ws2_32.lib", "userenv.lib", "bcrypt.lib", "advapi32.lib", "dbghelp.lib", "synchronization.lib")

    cases = []

    def args_for(encrypted, sunshine, before, key, *packets):
        return [str(value) for value in (encrypted, sunshine, before, key, *packets)]

    def add(name, *values):
        cases.append({"name": f"{name}-{len(cases)}", "args": args_for(*values)})

    for encrypted, sunshine, key, size in product(
            (0, 1), (0, 1), (0, 0x12345678, 0xfffffff0, 0xffffffff), (1, 15, 16, 17, 66, 536, 1024, 1375)):
        add("sample", encrypted, sunshine, 65534, key, f"G:65535:{size}:39",
            "P:0:0:0", f"G:0:{size}:51", "G:4:7:39", "G:7:4:39")

    for encrypted, sunshine in product((0, 1), (0, 1)):
        add("gap-past-wrap", encrypted, sunshine, 65535, 0xfffffff0, "G:2:8:70")
        add("missing-and-first-sequence", encrypted, sunshine, 0, 2,
            "P:0:0:0", "G:255:2:39", "P:0:0:0", "G:257:2:0", "G:259:2:55")
    for size in (17, 31, 32, 63, 1200):
        add("truncated-cbc", 1, 1, 33, 0xffffffff, f"T:36:{size}:39",
            "P:0:0:0", f"G:38:{size}:39", "G:39:7:39")
        add("bad-padding", 1, 1, 33, 0x1234, f"B:37:{size}:39", f"G:38:{size}:39")
    add("max-clear", 0, 1, 1, 0, "G:2:1388:39")

    write("inputs.jsonl", "".join(json.dumps(case) + "\n" for case in cases))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-audio-decode",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    result = json.loads(report.read_text(encoding="utf-8"))
    assert (result["passed"], result["total"], result["skipped"]) == (len(cases), len(cases), 0)

    for kind in ("H", "N", "O"):
        raw = run(work / "candidate.exe", *args_for(0, 1, 100, 55, f"{kind}:101:0:0"),
                  capture_output=True, text=True).stdout
        assert "Discarding malformed audio packet" in raw and "state seq=100 header=0" in raw
        assert "sample" not in raw and "plc" not in raw
    raw = run(work / "candidate.exe", *args_for(1, 1, 100, 55, "G:101:0:0"),
              capture_output=True, text=True).stdout
    assert "Failed to decrypt audio packet (sequence number: 101)" in raw and "state seq=101 header=0" in raw
    assert "sample" not in raw and "plc" not in raw
    print(f"{len(cases)} matching audio input streams and four malformed-input checks at {report}")


if __name__ == "__main__":
    main()
