"""Compile the shared Rust wire codec for every Android ABI and link it into Moonlight."""
import os
from pathlib import Path
import re
import shutil
import subprocess

TARGETS = {
    "arm64-v8a": ("aarch64-linux-android", "aarch64-linux-android26-clang"),
    "armeabi-v7a": ("armv7-linux-androideabi", "armv7a-linux-androideabi26-clang"),
    "x86": ("i686-linux-android", "i686-linux-android26-clang"),
    "x86_64": ("x86_64-linux-android", "x86_64-linux-android26-clang"),
}


def _find_ndk_llvm_bin(project):
    ndk_version = "27.0.12077973"
    candidates = []
    if os.environ.get("ANDROID_NDK_ROOT"):
        candidates.append(Path(os.environ["ANDROID_NDK_ROOT"]))
    if os.environ.get("ANDROID_NDK_HOME"):
        candidates.append(Path(os.environ["ANDROID_NDK_HOME"]))
    local_props = project / "local.properties"
    if local_props.is_file():
        for line in local_props.read_text(encoding="utf-8", errors="ignore").splitlines():
            if line.startswith("sdk.dir="):
                raw = line[len("sdk.dir="):].strip().replace("\\:", ":").replace("\\\\", "\\")
                candidates.append(Path(raw) / "ndk" / ndk_version)
    for var in ("ANDROID_HOME", "ANDROID_SDK_ROOT"):
        if os.environ.get(var):
            candidates.append(Path(os.environ[var]) / "ndk" / ndk_version)
    for ndk in candidates:
        prebuilt = ndk / "toolchains/llvm/prebuilt"
        if prebuilt.is_dir():
            for host_dir in sorted(prebuilt.iterdir()):
                bin_dir = host_dir / "bin"
                if bin_dir.is_dir():
                    return bin_dir
    raise RuntimeError("Could not locate Android NDK 27.0.12077973 LLVM toolchain")


def build_archives(project):
    wire = Path(__file__).resolve().parents[1] / "wire"
    core = project / "app/src/main/jni/moonlight-core"
    suffix = ".exe" if os.name == "nt" else ""
    clang_suffix = ".cmd" if os.name == "nt" else ""
    cargo = shutil.which("cargo") or Path.home() / ".cargo/bin" / ("cargo" + suffix)
    llvm_bin = _find_ndk_llvm_bin(project)
    ar_path = str(llvm_bin / ("llvm-ar" + suffix))
    env = os.environ.copy()
    for _abi, (target, clang_base) in TARGETS.items():
        key = target.replace("-", "_")
        clang_path = str(llvm_bin / (clang_base + clang_suffix))
        env[f"CC_{key}"] = clang_path
        env[f"AR_{key}"] = ar_path
        env[f"CARGO_TARGET_{key.upper()}_LINKER"] = clang_path
    target_dir = (project / ".rust-build").resolve()
    for abi, (target, _clang_base) in TARGETS.items():
        output = core / "rust-wire" / abi
        output.mkdir(parents=True, exist_ok=True)
        subprocess.run([cargo, "build", "--locked", "--release", "--target", target,
                        "--manifest-path", wire / "Cargo.toml", "--target-dir", target_dir],
                       env=env, check=True)
        shutil.copy2(target_dir / target / "release/libpiulink_wire.a", output)


def integrate(project):
    build_archives(project)
    wire = Path(__file__).resolve().parents[1] / "wire"
    core = project / "app/src/main/jni/moonlight-core"
    native = core / "moonlight-common-c/src"
    shutil.copy2(wire / "fec.h", native / "piulink_fec.h")
    queue = native / "RtpVideoQueue.c"
    code = queue.read_text()
    anchor = "uint32_t fecIndex = (nvPacket->fecInfo & 0x3FF000) >> 12;"
    if code.count(anchor) != 1:
        raise RuntimeError("Unexpected Moonlight video queue")
    code = code.replace(anchor, "PlVideoFec fec = pl_fec_read(nvPacket->fecInfo, nvPacket->multiFecBlocks);\n    uint32_t fecIndex = fec.index;")
    for expr, field in [("(nvPacket->fecInfo & 0xFFC00000) >> 22", "data"),
                        ("(nvPacket->fecInfo & 0xFF0) >> 4", "percentage"),
                        ("(nvPacket->multiFecBlocks >> 4) & 0x3", "current"),
                        ("(nvPacket->multiFecBlocks >> 6) & 0x3", "last")]:
        if expr not in code:
            raise RuntimeError("Incompatible Moonlight FEC field " + field)
        code = code.replace(expr, "fec." + field)
    from block import integrate_block
    code = integrate_block(native, wire, code)
    from frame import integrate_frame, integrate_audio
    import sys
    sys.path.insert(0, str(wire.parent / "portable"))
    from annexb import integrate_nal
    integrate_audio(native)
    integrate_nal(native)
    code = integrate_frame(native, code)
    from client import readiness
    shutil.copy2(wire.parent / "portable/piulink_portable.h", native)
    queue.write_text('#include "piulink_fec.h"\n#include "piulink_portable.h"\n' + readiness(code))
    shutil.copy2(wire / "rtsp_adapter.h", native / "piulink_rtsp.h")
    parser = native / "RtspParser.c"
    original = parser.read_text()
    a = original.index("// Check if String s begins")
    b = original.index("// Create new RTSP message struct", a)
    original = original[:a] + """#include "piulink_rtsp.h"
int parseRtspMessage(PRTSP_MESSAGE msg, char *data, int len) {
    return pl_rtsp_parse(msg, data, len, malloc, free);
}
""" + original[b:]
    a = original.index("bool appendString(")
    b = original.index("// Free everything", a)
    parser.write_text(original[:a] + """char *serializeRtspMessage(PRTSP_MESSAGE msg, int *len) {
    return pl_rtsp_serialize(msg, len, malloc);
}
""" + original[b:])
    from session import client as integrate_session
    integrate_session(native)
    from connection import integrate as integrate_connection
    integrate_connection(native)
    from opus import integrate as integrate_opus
    integrate_opus(core, wire)
    from decode_unit import integrate as integrate_decode_unit
    integrate_decode_unit(core)
    from presentation import integrate as integrate_presentation
    integrate_presentation(project, core)
    from decoder import integrate as integrate_decoder
    integrate_decoder(project, core)
    from decoder_recovery import integrate as integrate_decoder_recovery
    integrate_decoder_recovery(project, core)
    from enet import integrate as integrate_enet
    integrate_enet(native)
    from client_pair import integrate as integrate_pair
    integrate_pair(project, core)
    from media import integrate as integrate_media
    integrate_media(native)
    from video_lifecycle import integrate as integrate_video_lifecycle
    integrate_video_lifecycle(native)
    from audio_lifecycle import integrate as integrate_audio_lifecycle
    integrate_audio_lifecycle(native)
    from audio_decode import integrate as integrate_audio_decode
    integrate_audio_decode(native)
    from video_reconstruct import integrate as integrate_video_reconstruct
    integrate_video_reconstruct(native)
    from video_transition import integrate as integrate_video_transition
    integrate_video_transition(native)
    from video_rfi import integrate as integrate_video_rfi
    integrate_video_rfi(native)
    from video_recovery import integrate as integrate_video_recovery
    integrate_video_recovery(native)
    from video_header_state import integrate as integrate_video_header_state
    integrate_video_header_state(native)
    from video_packet_sequence import integrate as integrate_video_packet_sequence
    integrate_video_packet_sequence(native)
    from video_packet_stats import integrate as integrate_video_packet_stats
    integrate_video_packet_stats(native)
    from video_final_gate import integrate as integrate_video_final_gate
    integrate_video_final_gate(native)
    from video_reassembly import integrate as integrate_video_reassembly
    integrate_video_reassembly(native)
    from auto_bitrate import integrate as integrate_auto_bitrate
    integrate_auto_bitrate(project, core)
    from feedback import integrate as integrate_feedback
    integrate_feedback(native)
    from async_feedback import integrate as integrate_async_feedback
    integrate_async_feedback(native)
    from control_route import integrate as integrate_control_route
    integrate_control_route(native)
    from control_poll import integrate as integrate_control_poll
    integrate_control_poll(native)
    from control_stop import integrate as integrate_control_stop
    integrate_control_stop(native)
    makefile = core / "Android.mk"
    source = native / "InputStream.c"
    import sys
    sys.path.insert(0, str(wire))
    from input_adapter import client_inputs, client_keyboard
    source.write_text(client_keyboard(source.read_text()))
    from record_adapter import client as integrate_rtsp_record
    integrate_rtsp_record(native, wire)
    from media_crypto_adapter import client as integrate_media_crypto
    integrate_media_crypto(native)
    from hardening import android as harden_android
    harden_android(project, native)
    from pointer_adapter import client
    source.write_text(client_inputs(client(source.read_text())))
    code = makefile.read_text()
    lines = code.splitlines(keepends=True)
    if sum("moonlight-common-c/src/ByteBuffer.c" in line for line in lines) != 1:
        raise RuntimeError("Unexpected Moonlight control buffer build")
    code = "".join(line for line in lines if "moonlight-common-c/src/ByteBuffer.c" not in line)
    anchor = "LOCAL_PATH := $(MY_LOCAL_PATH)"
    if code.count(anchor) != 1 or code.count("LOCAL_STATIC_LIBRARIES := libopus") != 1:
        raise RuntimeError("Unexpected Moonlight native build")
    makefile.write_text(code.replace(anchor, anchor + """
include $(CLEAR_VARS)
LOCAL_MODULE := piulink_wire
LOCAL_SRC_FILES := rust-wire/$(TARGET_ARCH_ABI)/libpiulink_wire.a
include $(PREBUILT_STATIC_LIBRARY)
""").replace("LOCAL_STATIC_LIBRARIES := libopus", "LOCAL_STATIC_LIBRARIES := piulink_wire libopus"))
