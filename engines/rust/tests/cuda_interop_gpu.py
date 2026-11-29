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


def run(source, toolchain, engine, result):
    build = source / "build-piulink"
    result.mkdir(exist_ok=True, parents=True)
    env = dict(os.environ, PATH=os.pathsep.join((str(engine), str(toolchain), os.environ["PATH"])))
    db = json.loads(subprocess.check_output([toolchain / "ninja", "-C", build, "-t", "compdb", "-x"], env=env))
    # Use the production class definition and exactly the objects compiled into the candidate.
    entry, = (e for e in db if e["file"].endswith("/nvenc_d3d11_on_cuda.cpp"))
    fixture = Path(__file__).with_name("cuda_interop_gpu.cpp").resolve()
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
    test = result / "cuda-interop-test.exe"
    rsp = result / "gpu.rsp"
    rsp.write_text(link.replace(output, f' -o "{test.as_posix()}"') + " -ld3d11")
    subprocess.run([toolchain / "c++.exe", "@" + rsp.as_posix()], cwd=build, env=env, check=True)
    subprocess.run([test], cwd=result, env=env, check=True)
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


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("source", "toolchain", "engine", "result"):
        parser.add_argument(arg, type=lambda value: Path(value).resolve())
    run(**vars(parser.parse_args()))
