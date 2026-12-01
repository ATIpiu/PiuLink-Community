"""Check stereo markers in the SDL disk output of the two-paired-viewer Sandbox trial."""
import argparse
import json
from pathlib import Path

import numpy as np


def markers(path, pair):
    raw = np.fromfile(path, dtype="<f4")
    if raw.size % 2:
        raise ValueError(f"incomplete stereo sample in {path.name}")
    pcm = raw.reshape(-1, 2)
    block = 4800
    window = np.hanning(block)[:, None]
    found = [[], []]
    for start in range(0, len(pcm) - block + 1, block):
        spectrum = np.abs(np.fft.rfft(pcm[start:start + block] * window, axis=0))
        for channel, hz in enumerate(pair):
            center = round(hz / 10)
            band = spectrum[center-1:center+2]
            signal = band[:, channel].max()
            floor = np.median(spectrum[15:300, channel])
            leakage = band[:, 1-channel].max()
            if signal > max(0.1, 20 * floor, 4 * leakage) and abs(spectrum[:, channel].argmax() - center) <= 1:
                found[channel].append(start // block)
    return found


def check_file(path, pair, expected):
    hits = markers(path, pair)
    counts = list(map(len, hits))
    if expected and (min(counts) < 4 or hits[0][-1] >= hits[1][0]):
        raise ValueError(f"{path.name}: missing or unordered {pair} markers, windows {counts}")
    if not expected and max(counts) != 0:
        raise ValueError(f"{path.name}: decoded post-fault markers {pair}, windows {counts}")
    return counts


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("report", type=Path)
    args = parser.parse_args()
    report = json.loads(args.report.read_text(encoding="utf-8-sig"))
    if report["Status"] != "StreamsCompleted":
        raise ValueError(f"guest stage {report['Stage']} did not complete")
    prefix = args.report.with_suffix("")
    waves = {name: prefix.with_name(f"{prefix.name}-{name}.raw")
             for name in ("affected", "survivor", "reconnected")}
    result = {
        "affectedPreFault311And677Hz": check_file(waves["affected"], (311, 677), True),
        "survivorPreFault311And677Hz": check_file(waves["survivor"], (311, 677), True),
        "affectedPostFault419And529Hz": check_file(waves["affected"], (419, 529), False),
        "survivorPostFault419And529Hz": check_file(waves["survivor"], (419, 529), True),
        "reconnected733And977Hz": check_file(waves["reconnected"], (733, 977), True),
    }
    print(json.dumps(result, indent=2))
