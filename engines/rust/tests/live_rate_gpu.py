"""Verify live NVENC rate transitions using the candidate engine objects and FFmpeg."""
import argparse
import json
from pathlib import Path
import subprocess

from cuda_interop_gpu import build_and_run


def run(source, toolchain, engine, result):
    build_and_run(source, toolchain, engine, result, Path(__file__).with_suffix(".cpp").resolve())
    for codec, extension in (("h264", "h264"), ("hevc", "hevc"), ("av1", "obu")):
        path = result / ("rate." + extension)
        verify(path, codec, 90, (0, 30, 60))
    count = int((result / "adaptive-count.txt").read_text())
    verify(result / "adaptive.hevc", "hevc", count, (0, count - 1))


def verify(path, codec, count, keys):
    metadata = json.loads(subprocess.check_output(["ffprobe", "-v", "error", "-show_streams", "-show_frames",
        "-show_entries", "stream=codec_name,width,height:frame=key_frame", "-of", "json", path]))
    stream, = metadata["streams"]
    frames = metadata["frames"]
    if (stream["codec_name"], stream["width"], stream["height"], len(frames)) != (codec, 1280, 720, count):
        raise ValueError(f"{codec}: incorrect stream geometry or frame count")
    if any(not frames[i]["key_frame"] for i in keys):
        raise ValueError(f"{codec}: missing key frame")
    # Decode the original elementary stream continuously and read a marker inside each luma plane.
    output = subprocess.check_output(["ffmpeg", "-v", "error", "-xerror", "-i", path, "-vf",
        "crop=16:16:32:32,extractplanes=y", "-f", "rawvideo", "-pix_fmt", "gray", "-"])
    if len(output) != count * 256:
        raise ValueError(f"{codec}: decoder output length {len(output)}")
    peak = max(abs(sample - (48 + (i // 256 % 8) * 20)) for i, sample in enumerate(output))
    if peak > 8:
        raise ValueError(f"{codec}: frame marker error {peak}")
    print(f"{path.name}: {count} decoded frames, verified key frames {keys}, max marker error {peak}/255")


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__)
    for name in ("source", "toolchain", "engine", "result"):
        args.add_argument(name, type=lambda value: Path(value).resolve())
    run(**vars(args.parse_args()))
