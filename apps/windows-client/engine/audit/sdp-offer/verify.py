"""Replay Moonlight SDP offer bytes, warnings, and caller effects with RustAnything."""
import argparse
from itertools import product
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile


def values(version=(7, 1, 431, -1), client=14, address="192.0.2.1",
           dimensions=(1280, 720), fps=60, bitrate=8000, packet=1024, remote=0,
           refresh=5994, color=(1, 0), audio=(2, 3), ports=(48010, 47998), codec=1,
           slices=0, audio_caps=0, supported=0, requested=0, enabled=0,
           encryption=0, surround=1, invalidation=0, fail_alloc=0):
    return list(map(str, (*version, client, address, *dimensions, fps, bitrate, packet,
                          remote, refresh, *color, *audio, *ports, codec, slices << 24,
                          audio_caps, supported, requested, enabled, encryption,
                          surround, invalidation, fail_alloc)))


def cases():
    ipv6 = "[2001:db8:ffff:ffff:ffff:ffff:ffff:ffff]"
    versions = [((3, 0, 2, 0), 10), ((4, 1, 0, 0), 11),
                ((5, 0, 403, 0), 12), ((6, 0, 7, 0), 13)]
    versions.extend(((7, 1, build, 0), 14) for build in (407, 408, 430, 431, 445, 446))
    for version, client in versions:
        for address, dimensions, codec in product(("192.0.2.1", ipv6),
                                                  ((640, 480), (3840, 2160)), (1, 0x100)):
            yield values(version=version, client=client, address=address, dimensions=dimensions,
                         codec=codec, remote=int(address == ipv6), encryption=1,
                         fps=120, ports=(54321, 54322))
    for supported, requested, encryption in product((0, 1, 3, 5, 7), (0, 2, 4, 6), range(4)):
        yield values(supported=supported, requested=requested, encryption=encryption)
    for codec, slices, (color, invalidation) in product(
            (1, 4, 0x100, 0x200, 0x400, 0x800, 0x1000, 0x2000, 0x4000, 0x8000),
            (0, 4, 255), (((0, 0), 0), ((1, 1), 1), ((2, 0), 1))):
        yield values(codec=codec, slices=slices, color=color, invalidation=invalidation, enabled=1)
    for audio, caps, rate in product(((2, 3), (6, 0x3f), (8, 0x63f)), (0, 8, 16, 24),
                                     (4999, 5000, 14999, 15000)):
        yield values(audio=audio, audio_caps=caps, bitrate=rate)
    for bitrate, remote, surround in product((625, 626, 125001, 125626), (0, 1), (0, 1)):
        yield values(bitrate=bitrate, remote=remote, surround=surround, audio=(8, 0x63f))
    yield values(supported=7, encryption=3, packet=48)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("source", "cargo", "rust-anything", "output"):
        parser.add_argument("--" + key, type=Path, required=True)
    args = parser.parse_args()
    here = Path(__file__).resolve().parent
    portable = here.parents[4] / "engines/rust/integration/portable"
    manifest = json.loads((here.parents[1] / "upstream.json").read_text(encoding="utf-8"))
    common = args.source.resolve() / "moonlight-common-c/moonlight-common-c"
    cl = shutil.which("cl.exe")
    if not cl:
        parser.error("Run from an x64 MSVC developer command prompt.")
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="windows-sdp-offer-", dir=args.output)).resolve()

    def read(name):
        return subprocess.check_output(
            ["git", "-C", common, "show", f"{manifest['moonlightCommonCommit']}:src/{name}"], text=True,
        )

    def run(*command, **options):
        return subprocess.run(command, cwd=work, check=True, **options)

    def write(name, data):
        (work / name).write_text(data, encoding="utf-8")

    write("original.inc", read("SdpGenerator.c"))
    write("Limelight-internal.h", "")
    names = ("STREAM_CFG_", "ENCFLG_", "CHANNEL_COUNT_FROM_AUDIO_CONFIGURATION",
             "CHANNEL_MASK_FROM_AUDIO_CONFIGURATION", "CAPABILITY_SLOW_OPUS_DECODER",
             "CAPABILITY_SUPPORTS_ARBITRARY_AUDIO_DURATION", "VIDEO_FORMAT_MASK_", "SS_ENC_",
             "ML_FF_", "HIGH_AUDIO_BITRATE_THRESHOLD", "LOW_AUDIO_BITRATE_TRESHOLD", "IS_SUNSHINE")
    public, internal = read("Limelight.h"), read("Limelight-internal.h")
    constants = [line for line in (public + internal).splitlines()
                 if line.startswith(tuple("#define " + name for name in names))]
    constants.append(re.search(r"(?m)^#define APP_VERSION_AT_LEAST[^\n]*(?:\n[^\n]+){3}", internal)[0])
    constants.append(re.search(r"(?m)^#define URLSAFESTRING_LEN.*INET6.*$", read("PlatformSockets.h"))[0])
    constants.append(re.search(r"typedef struct _ENC_VIDEO_HEADER\b[^}]+\} ENC_VIDEO_HEADER[^\n]+", read("Video.h"))[0])
    write("constants.inc", "\n".join(constants) + "\n")
    shutil.copyfile(portable / "client_sdp_offer.inc", work / "client_sdp_offer.inc")
    target = work / "target"
    run(args.cargo.resolve(), "build", "--release", "--locked", "--manifest-path",
        portable / "Cargo.toml", "--target-dir", target)
    flags = ["/nologo", "/TC", "/W3", "/MD", "/I", work]
    run(cl, *flags, "/Fooriginal.obj", "/Feoriginal.exe", here / "driver.c", "/link", "ws2_32.lib")
    run(cl, *flags, "/DPORTED", "/Focandidate.obj", "/Fecandidate.exe", here / "driver.c",
        "/link", target / "release/piulink_stream_core.lib", "ntdll.lib", "ws2_32.lib",
        "userenv.lib", "bcrypt.lib", "advapi32.lib", "dbghelp.lib", "synchronization.lib")

    fixtures = list(dict.fromkeys(tuple(fixture) for fixture in cases()))
    write("inputs.jsonl", "".join(json.dumps({"name": f"sdp-offer-{i}", "args": fixture}) + "\n"
                                 for i, fixture in enumerate(fixtures)))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-client-sdp-offer",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    result = json.loads(report.read_text(encoding="utf-8"))
    if (result["passed"], result["total"], result["skipped"]) != (len(fixtures), len(fixtures), 0):
        raise ValueError(f"Incomplete SDP offer replay at {report}")

    for packet, fail_alloc in ((32, 0), (63, 0), (1024, 1)):
        fixture = values(packet=packet, supported=7, encryption=3, fail_alloc=fail_alloc)
        trace = run(work / "candidate.exe", *fixture, text=True, stdout=subprocess.PIPE).stdout.strip()
        assert trace == f"length=-1 packet={packet} features=0 duration=-1 audio=0 surround=1", trace
    print(f"{len(fixtures)} matching SDP offers and three transactional failure checks at {report}")


if __name__ == "__main__":
    main()
