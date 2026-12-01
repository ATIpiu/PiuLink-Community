"""Link the production Android sender and ENet objects into a device-local socket test."""
import argparse
from pathlib import Path
import subprocess
import tempfile

p = argparse.ArgumentParser(description=__doc__)
p.add_argument("--ndk", type=Path, required=True)
p.add_argument("--abi", choices=("arm64-v8a", "x86_64"), required=True)
p.add_argument("--output", type=Path, required=True)
a = p.parse_args()
audit = Path(__file__).resolve().parent
repo = audit.parents[5]
app = repo / "piulink-android/app"
core = app / "src/main/jni/moonlight-core"
common = core / "moonlight-common-c"
objects = app / "build/intermediates/cxx/Release"
found = list(objects.glob(f"*/obj/local/{a.abi}/objs/moonlight-core/moonlight-common-c/src/ControlStream.o"))
if len(found) != 1:
    p.error("expected one compiled nonRootRelease ControlStream.o; build this configuration first")
object_root = found[0].parents[2]
bin_dir = a.ndk.resolve() / "toolchains/llvm/prebuilt/windows-x86_64/bin"
target = {"arm64-v8a": "aarch64", "x86_64": "x86_64"}[a.abi] + "-linux-android26"
a.output.parent.mkdir(parents=True, exist_ok=True)
# Reuse the production NDK objects, but compile ControlStream.c with the test's main
# in the same translation unit so its private send entry point can be called directly.
with tempfile.TemporaryDirectory(dir=a.output.parent) as tmp:
    archive = Path(tmp).resolve() / "common.a"
    inputs = sorted(path for path in object_root.rglob("*.o") if path != found[0])
    response = archive.with_suffix(".rsp")
    response.write_text("\n".join('"' + path.as_posix() + '"' for path in inputs))
    subprocess.run([bin_dir / "llvm-ar.exe", "rcs", archive, "@" + str(response)], check=True)
    include = [common / "src", common / "enet/include", common / "reedsolomon", core / "openssl/include",
               repo / "engines/rust/integration/portable"]
    subprocess.run([bin_dir / "clang.exe", "--target=" + target, "-Os", "-ffunction-sections",
                    "-fdata-sections", "-DLC_ANDROID", "-DHAS_SOCKLEN_T=1", "-DHAVE_CLOCK_GETTIME=1",
                    *["-I" + str(path) for path in include], audit / "device.c",
                    "-Wl,--gc-sections", "-Wl,--start-group", archive,
                    core / "rust-wire" / a.abi / "libpiulink_wire.a",
                    core / "openssl" / a.abi / "libcrypto.a", "-Wl,--end-group",
                    "-llog", "-landroid", "-ldl", "-lm", "-o", a.output.resolve()], check=True)
