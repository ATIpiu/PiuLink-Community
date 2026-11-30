"""Compare Windows RTSP records with the pinned Moonlight C and OpenSSL implementation."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("source", "cc", "cargo", "rust-anything", "output"):
        parser.add_argument("--" + key, type=Path, required=True)
    args = parser.parse_args()
    here = Path(__file__).resolve().parent
    portable = here.parents[4] / "engines/rust/integration/portable"
    manifest = json.loads((here.parents[1] / "upstream.json").read_text(encoding="utf-8"))
    common = args.source.resolve() / "moonlight-common-c/moonlight-common-c"
    cc = args.cc.resolve()
    env = dict(os.environ, PATH=str(cc.parent) + os.pathsep + os.environ["PATH"])

    def read(name):
        return subprocess.check_output(
            ["git", "-C", common, "show", f"{manifest['moonlightCommonCommit']}:src/{name}"],
            text=True,
        )

    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="windows-rtsp-record-", dir=args.output)).resolve()

    def run(*command, **options):
        return subprocess.run(command, cwd=work, env=env, check=True, **options)

    original = read("RtspConnection.c")
    first = original.index("#define ENCRYPTED_RTSP_BIT")
    end = original.index("// Send RTSP message and get response over ENet", first)
    records = original[first:end]
    (work / "original.inc").write_text(records, encoding="utf-8")
    first = records.index("static char* sealRtspMessage(")
    end = records.index("static bool unsealRtspMessage(", first)
    host = records[first:end]
    marker = "iv[10] = (uint8_t)'C';"
    if host.count(marker) != 1:
        raise ValueError("Unexpected RTSP direction marker")
    (work / "host_fixture.inc").write_text(
        host.replace("sealRtspMessage(", "sealHostFixture(").replace(marker, "iv[10] = (uint8_t)'H';"),
        encoding="utf-8",
    )
    (work / "PlatformCrypto.h").write_text(read("PlatformCrypto.h"), encoding="utf-8")
    (work / "platform.inc").write_text(
        read("PlatformCrypto.c").removeprefix('#include "Limelight-internal.h"\n'), encoding="utf-8",
    )
    run(cc, "-std=c11", "-O2", "-iquote", work, here / "driver.c", "-lcrypto", "-o", "original.exe")

    cl = shutil.which("cl.exe")
    if cl is None:
        parser.error("Run this verifier from an x64 MSVC developer command prompt.")
    target = work / "target"
    run(args.cargo.resolve(), "build", "--locked", "--release", "--manifest-path",
        portable / "Cargo.toml", "--target-dir", target)
    shutil.copyfile(portable / "client_rtsp_record.inc", work / "client_rtsp_record.inc")
    run(cl, "/nologo", "/TC", "/W3", "/I", work, "/DPORTED", "/Fecandidate.exe", here / "driver.c",
        "/link", target / "release/piulink_stream_core.lib", "ntdll.lib", "ws2_32.lib",
        "userenv.lib", "bcrypt.lib", "advapi32.lib", "dbghelp.lib", "synchronization.lib")

    cases = []

    def inputs(operation, encrypted, before, failure, key, data):
        return [operation, str(int(encrypted)), str(before), failure, str(key), data.hex()]

    def add(operation, encrypted, before, failure, key, data):
        cases.append({"name": f"{operation}-{len(cases)}",
                      "args": inputs(operation, encrypted, before, failure, key, data)})

    def measure(exe, *values):
        return run(work / exe, *inputs(*values), text=True, stdout=subprocess.PIPE).stdout.splitlines()

    for seq in (0, 1, 254, 255, 65534, 65535, 0x12345678, 0xfffffffe):
        for size in (1, 15, 16, 17, 129, 536, 1101):
            data = bytes((index * 37 + 19) % 256 for index in range(size))
            key = (seq + size) & 255
            add("seal", True, seq, "-", key, data)
            packet = bytes.fromhex(measure("original.exe", "host-fixture", True, seq, "-", key, data)[0])
            add("open", True, 77, "-", key, packet)
            if size == 16:
                for offset in (0, 4, 8, 23, 24):
                    damaged = bytearray(packet)
                    damaged[offset] ^= 128 if offset == 0 else 1
                    add("open", True, 77, "-", key, damaged)
                add("open", True, 77, "-", key, packet[:-1])
                add("open", True, 77, "-", key, packet + b"\0")
                add("open", True, 77, "-", key ^ 1, packet)
                add("open", True, 77, "parse", key, packet)
    sample = b"OPTIONS / RTSP/1.0\r\nCSeq: 2\r\n\r\n"
    add("seal", False, 44, "-", 9, sample)
    add("seal", False, 44, "-", 9, b"")
    add("open", False, 44, "-", 9, sample)
    add("open", False, 44, "parse", 9, sample)
    for length in (0, 1, 23, 24):
        add("open", True, 44, "-", 9, bytes(length))
    add("seal", True, 44, "serialize", 9, sample)
    add("seal", True, 44, "allocate", 9, sample)
    wrong_direction = bytes.fromhex(measure("original.exe", "seal", True, 1, "-", 9, sample)[0])
    add("open", True, 44, "-", 9, wrong_direction)

    (work / "inputs.jsonl").write_text("".join(json.dumps(case) + "\n" for case in cases), encoding="utf-8")
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-client-rtsp-record",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    path = work / "replay.json"
    with path.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    result = json.loads(path.read_text(encoding="utf-8"))
    if (result["passed"], result["total"], result["skipped"]) != (len(cases), len(cases), 0):
        raise ValueError(f"Incomplete RTSP record replay at {path}")

    wrapped = measure("original.exe", "seal", True, 0xffffffff, "-", 9, sample)
    assert bytes.fromhex(wrapped[0])[4:8] == b"\0" * 4
    exhausted = measure("candidate.exe", "seal", True, 0xffffffff, "-", 9, sample)
    assert exhausted == ["reject", "sequence=4294967295 calls=0"]
    empty = measure("candidate.exe", "seal", True, 1, "-", 9, b"")
    assert empty == ["reject", "sequence=1 calls=0"]
    print(f"{len(cases)} matching RTSP records plus explicit exhaustion and empty-record checks at {path}")


if __name__ == "__main__":
    main()
