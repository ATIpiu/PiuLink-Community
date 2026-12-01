"""Check Windows Rust control records and Opus decryption against pinned Moonlight."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


parser = argparse.ArgumentParser(description=__doc__)
for field in ("source", "cc", "cargo", "rust-anything", "output"):
    parser.add_argument("--" + field, type=Path, required=True)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
manifest = json.loads((audit.parents[1] / "upstream.json").read_text())
portable = audit.parents[4] / "engines/rust/integration/portable"
source = args.source.resolve()
common = source / "moonlight-common-c/moonlight-common-c"
for repo, key in ((source, "upstreamCommit"), (common, "moonlightCommonCommit")):
    actual = subprocess.check_output(["git", "-C", repo, "rev-parse", "HEAD"], text=True).strip()
    if actual != manifest[key]:
        raise ValueError(f"Expected {manifest[key]}, found {actual} in {repo}")


def original(name):
    return subprocess.check_output(["git", "-C", common, "show", f"HEAD:src/{name}"], text=True)


args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="client-control-cipher-", dir=args.output)).resolve()
env = dict(os.environ, PATH=str(args.cc.resolve().parent) + os.pathsep + os.environ["PATH"])


def run(*cmd, **options):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **options)


native = original("ControlStream.c")
begin = native.index("typedef struct _NVCTL_ENET_PACKET_HEADER_V1")
end = native.index("typedef struct _QUEUED_FRAME_INVALIDATION_TUPLE", begin)
(work / "headers.inc").write_text(native[begin:end])
begin = native.index("static bool encryptControlMessage(")
end = native.index("static void enetPacketFreeCb(", begin)
(work / "control.inc").write_text(native[begin:end])
end = native.index("// Caller must free()", begin)
host = native[begin:end]
client_role = "(unsigned char)'C'; // Client originated"
if host.count(client_role) != 1:
    raise ValueError("Unexpected native control direction")
(work / "host_seal.inc").write_text(host.replace("encryptControlMessage(", "encryptHostFixture(")
    .replace(client_role, "(unsigned char)'H'; // Host originated"))
(work / "PlatformCrypto.h").write_text(original("PlatformCrypto.h"))
(work / "platform.inc").write_text(original("PlatformCrypto.c").removeprefix('#include "Limelight-internal.h"\n'))
run(args.cc.resolve(), "-std=c11", "-O2", "-iquote", work, audit / "original.c", "-lcrypto", "-o", "original.exe")
src = work / "src"
src.mkdir()
shutil.copy(audit / "candidate.rs", src / "main.rs")
shutil.copy(portable / "client_control_cipher.rs", src)
shutil.copy(portable.parent / "wire/media_crypto.rs", src)
shutil.copy(portable / "Cargo.lock", work)
toml = (portable / "Cargo.toml").read_text().replace('[lib]\npath = "lib.rs"\ncrate-type = ["staticlib"]\n', '')
(work / "Cargo.toml").write_text(toml + "\n[workspace]\n")
build = run(args.cargo.resolve(), "build", "--locked", "--message-format=json", stdout=subprocess.PIPE, text=True)
exe = next(event["executable"] for event in map(json.loads, build.stdout.splitlines()) if event.get("executable"))
shutil.copy(exe, work / "candidate.exe")

cases = []


def add(mode, modern, seq, kind, payload):
    cases.append({"name": f"{mode}-{len(cases)}", "args": [mode, *map(str, (modern, seq, kind)), payload.hex()]})


def generate(mode, modern, seq, kind, payload):
    case = run(work / "original.exe", mode, *map(str, (modern, seq, kind)), payload.hex(), capture_output=True)
    return bytes.fromhex(case.stdout.decode().strip())


for modern in (0, 1):
    for sequence in (0, 1, 255, 256, 0x12345678, 0xffffffff):
        for size in (0, 1, 16, 63, 252):
            body = bytes((n * 37 + 11) & 255 for n in range(size))
            kind = 0x301 + size
            add("seal", modern, sequence, kind, body)
            wire = generate("fixture-host", modern, sequence, kind, body)
            add("open", modern, sequence, kind, wire)
            if size == 16:
                add("open", modern, sequence, kind, wire[:-1])
                damaged = bytearray(wire)
                damaged[8] ^= 1
                add("open", modern, sequence, kind, damaged)
for key_id, seq in ((0, 0), (0x87654321, 65535), (0xffffffff, 42)):
    for size in (1, 15, 16, 17, 31, 32, 95):
        encoded = generate("fixture-audio", 0, key_id, seq, bytes((n * 17 + 3) & 255 for n in range(size)))
        add("audio", 0, key_id, seq, encoded)
        if size == 17:
            add("audio", 0, key_id, seq, encoded[:-1])
            damaged = bytearray(encoded)
            damaged[-17] ^= 1
            add("audio", 0, key_id, seq, damaged)

(work / "inputs.jsonl").write_text("".join(json.dumps(case) + "\n" for case in cases))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "windows-client-control-cipher",
    "--inputs", "inputs.jsonl", "--", "./original.exe")
report = work / "replay.json"
with report.open("w", encoding="utf-8") as output:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
result = json.loads(report.read_text())
if (result["passed"], result["total"], result["skipped"]) != (len(cases), len(cases), 0):
    raise RuntimeError(f"Incomplete control cipher replay at {report}")
print(f"{len(cases)} matching control and audio records at {report}")
