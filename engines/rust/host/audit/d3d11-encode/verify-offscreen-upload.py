"""Test Host FFmpeg arguments with synthetic two-frame markers. No display capture."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import struct
import subprocess

parser = argparse.ArgumentParser()
for name in ("candidate", "ffmpeg", "vendor-ffmpeg", "output"):
    parser.add_argument("--" + name, required=True, type=Path)
parser.add_argument("--control-vendor", default="0x10de")
parser.add_argument("--control-encoder", default="hevc_nvenc")
parser.add_argument("--skip-control", action="store_true")
parser.add_argument("--require-vendor", action="append", choices=("amf", "qsv"), default=[])
opts = parser.parse_args()
width, height = 320, 240
out = opts.output.resolve()
out.mkdir(parents=True, exist_ok=True)


def invoke(exe, args):
    return subprocess.run([exe.resolve(), "-nostdin", "-hide_banner", "-loglevel", "error", "-y", *args],
                          capture_output=True, timeout=20)


def check_stream(stream, bits):
    decoded = out / (stream.stem + ".yuv")
    fmt = "yuv420p" if bits == 8 else "yuv420p10le"
    proc = invoke(opts.ffmpeg, ["-i", stream, "-pix_fmt", "+" + fmt, "-c:v", "rawvideo", "-f", "rawvideo", decoded])
    assert proc.returncode == 0, proc.stderr
    pixels = decoded.read_bytes()
    frame_size = width * height * 3 // 2
    sample_bytes = 1 if bits == 8 else 2
    assert len(pixels) == 2 * frame_size * sample_bytes
    center = height // 2 * width + width // 2
    offsets = [(i * frame_size + center) * sample_bytes for i in range(2)]
    samples = [int.from_bytes(pixels[n:n + sample_bytes], "little") for n in offsets]
    scale = 1 << (bits - 8)
    assert all(abs(a - b * scale) <= 3 * scale for a, b in zip(samples, [36, 192])), samples
    return {"decoded_format": fmt, "decoded_luma": samples, "encoded_bytes": stream.stat().st_size}


def packet_sizes(proc, stream):
    packets = re.findall(rb"(?m)^PLFRAME (\d+) (\S+) (-?\d+) (\d+/\d+)\r?$", proc.stderr)
    assert len(packets) == 2 and packets[0][1] == b"K", proc.stderr
    sizes = [int(row[0]) for row in packets]
    assert all(sizes) and sum(sizes) == stream.stat().st_size, sizes
    return sizes


def runtime(exe):
    banner = subprocess.check_output([exe.resolve(), "-version"], text=True).splitlines()[0]
    return {"version": banner, "exe_sha256": hashlib.sha256(exe.read_bytes()).hexdigest()}


report = {"decoder_and_control": runtime(opts.ffmpeg), "vendor_runtime": runtime(opts.vendor_ffmpeg),
          "control": [], "vendor": []}
for bits, fmt in [(8, "nv12"), (10, "p010le")]:
    source = out / (fmt + ".raw")
    values = []
    for i, luma in enumerate([36, 192]):
        values.extend([luma] * (width * height))
        values.extend([140 - 30 * i, 110 + 40 * i] * (width * height // 4))
    data = bytes(values) if bits == 8 else b"".join(struct.pack("<H", v << 8) for v in values)
    source.write_bytes(data)
    raw = ["-f", "rawvideo", "-pixel_format", fmt, "-video_size", f"{width}x{height}", "-framerate", "30", "-i", source]
    mux = ["-g", "30", "-bf", "0", "-frames:v", "2", "-map", "0:v:0", "-fps_mode", "passthrough",
           "-enc_time_base", "1:90000", "-stats_mux_pre", "pipe:2", "-stats_mux_pre_fmt",
           "PLFRAME {size} {key} {pts} {tb}", "-flush_packets", "1", "-f", "data"]
    for vendor in ("amf", "qsv"):
        flags = subprocess.check_output([opts.candidate.resolve(), vendor, str(bits), "--args"], text=True).splitlines()
        split = flags.index("-vf")
        device, filters = flags[:split], flags[split:]
        if vendor == "amf" and not opts.skip_control:
            # Keep the production D3D11 input graph and select the available control GPU.
            control = [v.replace("vendor_id=0x1002", "vendor_id=" + opts.control_vendor) for v in device]
            copy = out / (fmt + "-readback.raw")
            proc = invoke(opts.ffmpeg, [*control, *raw, "-vf", "hwupload,hwdownload,format=" + fmt,
                                        "-frames:v", "2", "-c:v", "rawvideo", "-f", "rawvideo", copy])
            assert proc.returncode == 0 and copy.read_bytes() == data, proc.stderr
            stream = out / (fmt + "-control.hevc")
            proc = invoke(opts.ffmpeg, [*control, *raw, *filters, "-c:v", opts.control_encoder, *mux, stream])
            assert proc.returncode == 0, proc.stderr
            report["control"].append({"fmt": fmt, "gpu_readback_sha256": hashlib.sha256(data).hexdigest(),
                                      "encoder": opts.control_encoder, "vendor_id": opts.control_vendor,
                                      "packet_sizes": packet_sizes(proc, stream), **check_stream(stream, bits)})
        # These requests retain the actual AMD/Intel vendor IDs and FFmpeg frame type.
        stream = out / f"{vendor}-{fmt}.hevc"
        proc = invoke(opts.vendor_ffmpeg, [*device, *raw, *filters, "-c:v", "hevc_" + vendor, *mux, stream])
        result = {"encoder": vendor, "fmt": fmt, "exit": proc.returncode}
        if proc.returncode:
            errors = re.sub(r"(?<= @ )[0-9a-fA-F]+(?=\])", "<context>", proc.stderr.decode(errors="replace"))
            result["error"] = errors.splitlines()[:5]
            assert not stream.exists() or stream.stat().st_size == 0
            assert vendor not in opts.require_vendor, result
            expected_vendor = "0x1002" if vendor == "amf" else "0x8086"
            assert any("Failed to find d3d11va adapter by vendor id " + expected_vendor in line
                       for line in result["error"]), result
        else:
            result["packet_sizes"] = packet_sizes(proc, stream)
            result.update(check_stream(stream, bits))
        report["vendor"].append(result)
(out / "receipt.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
print(out / "receipt.json")
