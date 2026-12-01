"""Verify the three paired guest receipts and their decoded SDL float PCM files."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", type=Path)
    parser.add_argument("tag")
    args = parser.parse_args()
    marker = Path(__file__).resolve().parent.parent / "audio-route/speaker_probe.py"
    summary = {"hostRevision": "298d3c8", "stereoHz": [419, 529], "runs": []}
    for ms in (20, 40, 60):
        receipt = args.results / f"{args.tag}-{ms}-53419.json"
        run = json.loads(receipt.read_text(encoding="utf-8-sig"))
        pcm = receipt.with_suffix(".raw")
        close = run["Disconnect"]
        audio = "\n".join(run["AudioClient"])
        paired = run["PreviousAudioPairing"]
        checks = (
            run["Status"] == "DisconnectPassed", not run["NewPairing"],
            paired["HostHasQtCertificate"], paired["QtPinnedExactHost"], run["PackagedOpus"],
            run["OriginalQtHash"] == "3A15FDB75A59A3ABA71E96FB98723CEC1E51FCC23193A64CA442D668A78E7C52",
            run["AudioNativeHash"] == "B53CAD6DA0F41F601855096CAFFB49C07CCCF38D35B200858E004689D9FA2CB6",
            run["DiagnosticOfferMs"] == ms, f"Diagnostic audio duration request: {ms} ms" in audio,
            "SDL audio driver: disk" in audio, "Received first audio packet" in audio,
            f"48 kHz 2-channel Opus at 96000 bps, {ms} ms, encrypted RTP" in "\n".join(run["AudioHost"]),
            run["DecodedBytes"] == pcm.stat().st_size > 0, run["PositiveRendererFps"] > 0,
            close["HostBusyBeforeClose"], close["QtHandledClose"], close["ClientExitCode"] == 0,
            close["HostIdleMs"] > 0, close["SdlWindowGoneMs"] > 0,
        )
        if not all(checks):
            raise ValueError(f"{receipt.name}: negotiation, playback, identity or cleanup did not pass")
        tones = subprocess.check_output(
            [sys.executable, marker, "verify", pcm, "--channels", "2"], text=True
        ).splitlines()
        summary["originalReceiverSha256"] = run["OriginalQtHash"]
        summary["diagnosticReceiverSha256"] = run["DiagnosticQtHash"]
        summary["hostSha256"] = run["AudioNativeHash"]
        summary["runs"].append({
            "receipt": receipt.name, "durationMs": ms, "samplesPerChannelPerPacket": 48 * ms,
            "decodedBytes": pcm.stat().st_size, "decodedSha256": hashlib.sha256(pcm.read_bytes()).hexdigest(),
            "markers": tones, "rendererFps": run["PositiveRendererFps"],
            "closeToWindowGoneMs": round(close["SdlWindowGoneMs"]),
            "closeToHostIdleMs": round(close["HostIdleMs"]),
            "closeToClientExitMs": round(close["ClientExitedMs"]),
        })
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
