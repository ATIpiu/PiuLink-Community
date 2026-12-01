"""Compare pinned Qt receiver loss-recovery advertisements and FFmpeg threading with patch 0028."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("source", "rustc", "qt", "vcvars", "rust-anything", "output"):
        parser.add_argument("--" + option, type=Path, required=True)
    args = parser.parse_args()
    audit = Path(__file__).resolve().parent
    engine = audit.parents[1]
    portable = engine.parents[2] / "engines/rust/integration/portable"
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="decoder-caps-", dir=args.output)).resolve()
    qt = args.qt.resolve()
    anything = args.rust_anything.resolve()
    env = dict(os.environ, PATH=os.pathsep.join([str(qt / "bin"), str(anything.parent), os.environ["PATH"]]))

    def run(*cmd, **options):
        return subprocess.run(cmd, cwd=work, env=env, check=True, **options)

    upstream = "f786e94c7b2f943e24e65d7d74deb539b827fc84"
    common = "8599b6042a4ba27749b0f94134dd614b4328a9bc"
    def extract(repo, ref, path):
        return run("git", "-C", repo, "show", f"{ref}:{path}", capture_output=True, encoding="utf-8").stdout

    path = "app/streaming/video/ffmpeg.cpp"
    driver = audit / "driver.cpp"
    cpp = work / path
    cpp.parent.mkdir(parents=True)
    cpp.write_text(extract(args.source.resolve(), upstream, path), encoding="utf-8")
    protocol = extract(args.source.resolve() / "moonlight-common-c/moonlight-common-c", common, "src/Limelight.h")
    decoder = extract(args.source.resolve(), upstream, "app/streaming/video/decoder.h")
    macros = ["MAX_SLICES", "CAPABILITY_REFERENCE_FRAME_INVALIDATION_HEVC", "CAPABILITY_REFERENCE_FRAME_INVALIDATION_AV1",
              "CAPABILITY_PULL_RENDERER", "CAPABILITY_SLICES_PER_FRAME"]
    (work / "protocol.inc").write_text("\n".join(re.search(r"^#define " + name + r"\b.*$", protocol + decoder,
                                                        flags=re.MULTILINE)[0] for name in macros), encoding="utf-8")
    run("git", "init", "-q")
    for candidate in (False, True):
        if candidate:
            patches = json.loads((engine / "upstream.json").read_text(encoding="utf-8"))["patches"]
            for patch in patches:
                run("git", "apply", "--allow-empty", "--ignore-space-change", "--include=" + path, engine / patch)
                if Path(patch).name.startswith("0028-"):
                    break
            shutil.copy2(portable / "piulink_client_decoder.h", work)
            run(args.rustc.resolve(), "--edition=2021", "--crate-type=cdylib", "-O", portable / "client_decoder.rs",
                "-o", "caps.dll")
        code = cpp.read_text(encoding="utf-8")
        table = "" if candidate else code[code.index("static const QMap"):code.index("bool FFmpegVideoDecoder::isHardwareAccelerated")]
        caps = code[code.index("int FFmpegVideoDecoder::getDecoderCapabilities"):code.index("int FFmpegVideoDecoder::getDecoderColorspace")]
        threads = code[code.index("    const bool hardwareDecode =" if candidate else "    // Enable slice multi-threading"):code.index("    // Setup decoding parameters")]
        (work / "caps.inc").write_text(table + caps, encoding="utf-8")
        (work / "threads.inc").write_text(threads, encoding="utf-8")
        flags = ["/nologo", "/std:c++17", "/Zc:__cplusplus", "/permissive-", "/O2", "/EHsc", "/MD", "/DQT_NO_DEBUG",
                 f"/I{work}", f"/I{qt / 'include'}", f"/I{qt / 'include/QtCore'}"]
        if candidate:
            flags += ["/DRUST_CAPS", "caps.dll.lib"]
        name = "candidate" if candidate else "original"
        flags += [str(driver), f"/Fe:{name}.exe", "/link", f"/LIBPATH:{qt / 'lib'}", "Qt6Core.lib"]
        cmd = f'call "{args.vcvars.resolve()}" amd64 >nul && ' + subprocess.list2cmdline(["cl.exe", *flags])
        (work / "compile.cmd").write_text("@echo off\n" + cmd + "\n", encoding="utf-8")
        run("cmd.exe", "/d", "/c", "compile.cmd")

    cases = []
    def add(kind, base, count, codec, override):
        cases.append({"name": "caps-" + str(len(cases)), "args": list(map(str, (kind, base, count, codec, override)))})
    for kind in range(3):
        for base in (0, 2, 32, -2147483646):
            for count in (1, 3, 4, 8, 128):
                for override in ("unset", "bogus", "0", "-1", "196"):
                    add(kind, base, count, "hevc_nvv4l2", override)
    for name in ("h264_mmal", "h264_rkmpp", "h264_nvv4l2", "h264_nvmpi", "h264_v4l2m2m", "h264_omx",
                 "hevc_rkmpp", "hevc_nvmpi", "hevc_v4l2m2m", "hevc_omx", "HEVC_NVV4L2", "unknown"):
        add(2, 68, 4, name, "unset")
    (work / "inputs.jsonl").write_text("".join(json.dumps(c) + "\n" for c in cases), encoding="utf-8")
    run(anything, "app", "record", ".", "--no-traps", "--name", "windows-decoder-capabilities", "--inputs",
        "inputs.jsonl", "--", "./original.exe")
    with (work / "replay.json").open("w") as log:
        run(anything, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=log)
    result = json.loads((work / "replay.json").read_text(encoding="utf-8"))
    if (result["passed"], result["total"], result["skipped"]) != (len(cases), len(cases), 0):
        raise RuntimeError(f"incomplete replay: {work / 'replay.json'}")
    print(f"{len(cases)} matching Windows C++/Rust capability and thread traces: {work}")


if __name__ == "__main__":
    main()
