"""Run after sunshine/build.py. Requires the configured Windows Ninja build, an NVIDIA GPU and FFmpeg."""
import argparse
from tempfile import TemporaryFile
from mmap import mmap, ACCESS_READ
from struct import unpack_from
import json
import os
from pathlib import Path
import re
import subprocess


def build_and_run(source, toolchain, engine, result, fixture):
    build = source / "build-piulink"
    result.mkdir(exist_ok=True, parents=True)
    env = dict(os.environ, PATH=os.pathsep.join((str(engine), str(toolchain), os.environ["PATH"])))
    db = json.loads(subprocess.check_output([toolchain / "ninja", "-C", build, "-t", "compdb", "-x"], env=env))
    # Use the production class definition and exactly the objects compiled into the candidate.
    entry, = (e for e in db if e["file"].endswith("/nvenc_d3d11_on_cuda.cpp"))
    command = re.sub(r" -MD -MT .*? -o ", " -o ", entry["command"])
    command = command[:command.index(" -o ")] + f' -I"{engine.as_posix()}/overlay" -o "{result.as_posix()}/gpu.obj" -c "{fixture.as_posix()}"'
    command = command.replace("-I" + source.as_posix() + " ", '-I"' + engine.as_posix() + '/overlay" -I' + source.as_posix() + " ")
    subprocess.run(command, cwd=build, env=env, check=True)
    link = (engine / "link.rsp").read_text()
    main_object, = (e["output"] for e in db if e["file"].endswith("/src/main.cpp") and e["output"].startswith("CMakeFiles/sunshine.dir/"))
    main_arg = (f'"{(engine / "src/main.cpp.obj").as_posix()}"'
                if f'"{(engine / "src/main.cpp.obj").as_posix()}"' in link else main_object)
    if link.count(main_arg + " ") != 1:
        raise ValueError("Unknown engine entry point")
    # Keep helpers used by the production objects while giving the test its own main.
    renamed = result / "original-main.obj"
    subprocess.run([toolchain / "objcopy", "--redefine-sym", "main=piulink_original_main",
                    main_arg.strip('"'), renamed], cwd=build, env=env, check=True)
    link = link.replace(main_arg + " ", f'"{renamed.as_posix()}" "{(result / "gpu.obj").as_posix()}" ')
    output = f' -o "{(engine / "sunshine.exe").as_posix()}"'
    if link.count(output) != 1:
        raise ValueError("Unknown engine link output")
    test = result / (fixture.stem + ".exe")
    rsp = result / "gpu.rsp"
    rsp.write_text(link.replace(output, f' -o "{test.as_posix()}"') + " -ld3d11")
    subprocess.run([toolchain / "c++.exe", "@" + rsp.as_posix()], cwd=build, env=env, check=True)
    subprocess.run([test], cwd=result, env=env, check=True)


def run(source, toolchain, engine, result):
    build_and_run(source, toolchain, engine, result, Path(__file__).with_suffix(".cpp").resolve())
    for name, w, h in (("first", 640, 360), ("resized", 854, 480), ("uhd", 3840, 2160), ("restored", 640, 360), ("fresh", 854, 480)):
        path = result / (name + ".hevc")
        stream, = json.loads(subprocess.check_output(["ffprobe", "-v", "error", "-show_streams",
                                                      "-of", "json", path]))["streams"]
        metadata = (stream["codec_name"], stream["pix_fmt"], stream["width"], stream["height"])
        if metadata != ("hevc", "yuv444p10le", w, h):
            raise ValueError(f"{name}: unexpected stream {metadata}")
        with TemporaryFile(dir=result) as raw:
            subprocess.run(["ffmpeg", "-v", "error", "-i", path, "-f", "rawvideo", "-pix_fmt", "yuv444p10le", "-"], stdout=raw, check=True)
            if raw.tell() != 6 * 3 * w * h * 2:
                raise ValueError(f"{name}: expected six complete frames")
            max_error = 0
            with mmap(raw.fileno(), 0, access=ACCESS_READ) as frames:
                for f in range(6):
                    for p in range(3):
                        for y in (4, h // 2 - 8, h - 5):
                            for x in (4, w // 2 - 8, w - 5):
                                expected = 101 + 201*p + 33*f + 80*(x >= w//2) + 35*(y >= h//2)
                                offset = ((f*3+p)*h + y)*w + x
                                actual, = unpack_from("<H", frames, 2 * offset)
                                max_error = max(max_error, abs(expected-actual))
        if max_error > 8:
            raise ValueError(f"{name}: decoded sample error {max_error}")
        print(f"{name}: HEVC {w}x{h} 4:4:4 10-bit, 6 frames, max sample error {max_error}/1023")

    for name, w, h in (("first.h264", 640, 360), ("resized.h264", 854, 480), ("p010.hevc", 854, 480), ("restored.h264", 640, 360)):
        verify_native(result / name, w, h)


def verify_native(path, w, h):
    ten_bit = path.suffix == ".hevc"
    codec, fmt = ("hevc", "yuv420p10le") if ten_bit else ("h264", "yuv420p")
    stream, = json.loads(subprocess.check_output(["ffprobe", "-v", "error", "-show_streams", "-of", "json", path]))["streams"]
    if (stream["codec_name"], stream["pix_fmt"], stream["width"], stream["height"]) != (codec, fmt, w, h):
        raise ValueError(f"{path.name}: wrong format or dimensions")
    raw = subprocess.check_output(["ffmpeg", "-v", "error", "-i", path, "-f", "rawvideo", "-pix_fmt", fmt, "-"])
    samples = memoryview(raw).cast("H" if ten_bit else "B")
    area = w * h
    stride = area * 3 // 2
    if len(samples) != stride * 6:
        raise ValueError(f"{path.name}: unexpected frame count")
    peak = 0
    for f in range(6):
        start = f * stride
        for offset, size, value in ((0, area, 44 + f*13), (area, area//4, 88 + f*5), (area+area//4, area//4, 178 - f*7)):
            plane = samples[start + offset : start + offset + size]
            expected = value * 4 + 1 if ten_bit else value
            peak = max(peak, abs(min(plane)-expected), abs(max(plane)-expected))
    if peak > (8 if ten_bit else 2):
        raise ValueError(f"{path.name}: pixel error {peak}")
    print(f"{path.name}: {fmt} {w}x{h}, 6 frames, max sample error {peak}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("source", "toolchain", "engine", "result"):
        parser.add_argument(arg, type=lambda value: Path(value).resolve())
    run(**vars(parser.parse_args()))
