"""Generate independent speaker markers or verify 48 kHz float PCM from the Windows client."""
import argparse
from pathlib import Path
import struct

import numpy as np

RATE = 48000

def write_tones(path, channels):
    samples = int(RATE * 0.75)
    track = np.zeros((RATE * channels, channels), dtype="<f4")
    for index in range(channels):
        tone = np.sin(2 * np.pi * (419 + index * 110) * np.arange(samples) / RATE)
        track[RATE * index:RATE * index + samples, index] = 0.07 * tone
    mask = {2: 3, 6: 0x3f, 8: 0x63f}[channels]
    fmt = struct.pack("<HHIIHHHHII", 0xfffe, channels, RATE, RATE * channels * 4,
                      channels * 4, 32, 22, 32, mask, 3) + bytes.fromhex("00001000800000aa00389b71")
    data = track.tobytes()
    wave = b"WAVEfmt " + struct.pack("<I", len(fmt)) + fmt + b"data" + struct.pack("<I", len(data)) + data
    path.write_bytes(b"RIFF" + struct.pack("<I", len(wave)) + wave)

def verify_pcm(path, channels):
    raw = np.fromfile(path, dtype="<f4")
    pcm = raw[:raw.size // channels * channels].reshape(-1, channels)
    size = RATE // 10
    window = np.hanning(size)[:, None]
    last = -1
    for ch in range(channels):
        hz = 419 + ch * 110
        center = round(hz * size / RATE)
        hits = []
        for i in range(0, len(pcm) - size + 1, size):
            fft = abs(np.fft.rfft(pcm[i:i+size] * window, axis=0))
            band = fft[center-1:center+2]
            other = np.delete(band, ch, axis=1).max()
            if (band[:, ch].max() > max(.1, 20 * np.median(fft[15:300, ch]), 4 * other)
                    and abs(np.argmax(fft[:, ch]) - center) <= 1):
                hits.append(i)
        if len(hits) < 4 or hits[0] <= last:
            raise ValueError(f"missing or out-of-order marker on channel {ch}, {hz} Hz")
        last = hits[-1]
        print(f"channel {ch}, {hz} Hz, {len(hits)} matching 100 ms windows")

if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("action", choices=("write", "verify"))
    parser.add_argument("file", type=Path)
    parser.add_argument("--channels", type=int, choices=(2,6,8), required=True)
    args = parser.parse_args()
    (write_tones if args.action == "write" else verify_pcm)(args.file, args.channels)
