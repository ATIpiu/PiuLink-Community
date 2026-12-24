#!/usr/bin/env python3
"""Build (or re-sign) and install PiuLink.app to /Applications with a persistent
code-signing identity so macOS Screen Recording and Accessibility (TCC)
permissions are inherited automatically across reinstalls."""

from __future__ import annotations

import argparse
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile

INSTALLERS = Path(__file__).resolve().parent
BUNDLE_ID = "labs.atipiu.piulink.mac"


def detect_signing_identity() -> str | None:
    """Return the SHA-1 hash of the best persistent code-signing identity in Login Keychain."""
    proc = subprocess.run(
        ["security", "find-identity", "-v", "-p", "codesigning"],
        capture_output=True,
        text=True,
    )
    if proc.returncode != 0:
        return None
    identities: list[tuple[str, str]] = []
    for line in proc.stdout.splitlines():
        m = re.search(r'\)\s+([0-9A-Fa-f]{40})\s+"([^"]+)"', line)
        if m:
            identities.append((m.group(1), m.group(2)))
    for prefix in ("Developer ID Application:", "Apple Development:", "PiuLink Local Sign"):
        for sha1, name in identities:
            if name.startswith(prefix):
                print(f"[install-local] Using persistent signing identity: {name} ({sha1})")
                return sha1
    if identities:
        sha1, name = identities[0]
        print(f"[install-local] Using signing identity: {name} ({sha1})")
        return sha1
    return None


def sign_one(path: Path, identity: str, identifier: str | None = None) -> None:
    if not path.exists():
        return
    cmd = ["codesign", "--force", "--timestamp=none", "--sign", identity]
    if identifier:
        cmd.extend(["--identifier", identifier])
    cmd.append(str(path))
    subprocess.run(cmd, check=True)


def resign_bundle_inside_out(app: Path, identity: str) -> None:
    """Sign all nested helpers, dylibs, sub-bundles, and finally PiuLink.app."""
    host = app / "Contents/Helpers/PiuLinkHost.app"
    host_mac = host / "Contents/MacOS"
    helpers = app / "Contents/Helpers"

    targets: list[tuple[Path, str | None]] = [
        (host_mac / "PiuLinkCapture", f"{BUNDLE_ID}.capture"),
        (host_mac / "PiuLinkAudioCapture", f"{BUNDLE_ID}.audio-capture"),
        (host_mac / "PiuLinkClipboard", f"{BUNDLE_ID}.clipboard"),
        (host_mac / "PiuLinkDirectoryTransfer", f"{BUNDLE_ID}.directory-transfer"),
        (host_mac / "PiuLinkMicrophone", f"{BUNDLE_ID}.microphone"),
        (host_mac / "PiuLinkVirtualDisplay", f"{BUNDLE_ID}.virtual-display"),
        (host_mac / "libSvtAv1Enc.dylib", None),
        (host, f"{BUNDLE_ID}.host"),
        (helpers / "PiuLinkStream.app", f"{BUNDLE_ID}.stream"),
        (helpers / "piulink-direct", f"{BUNDLE_ID}.direct-tunnel"),
        (helpers / "PiuLinkMicrophoneCapture", f"{BUNDLE_ID}.microphone-capture"),
        (helpers / "PiuLinkDeviceSigner", f"{BUNDLE_ID}.device-signer"),
        (app, BUNDLE_ID),
    ]
    for path, ident in targets:
        sign_one(path, identity, ident)
    subprocess.run(["codesign", "--verify", "--deep", "--strict", str(app)], check=True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--app",
        type=Path,
        help="Path to an existing PiuLink.app to sign and install (skips build)",
    )
    parser.add_argument(
        "--output",
        type=Path,
        default=Path.home() / "Library/Caches/piulink-mac-local-out",
        help="Build output directory when building from source",
    )
    parser.add_argument(
        "--identity",
        help="Explicit codesign identity SHA-1 or name (auto-detected if omitted)",
    )
    parser.add_argument(
        "--dest",
        type=Path,
        default=Path("/Applications/PiuLink.app"),
        help="Destination app path (default: /Applications/PiuLink.app)",
    )
    args = parser.parse_args()

    identity = args.identity or detect_signing_identity()
    if not identity:
        print(
            "[install-local] ERROR: No valid code-signing identity found in Login Keychain.\n"
            "Create a 'PiuLink Local Sign' Code Signing cert in Keychain Access or sign in to Xcode.",
            file=sys.stderr,
        )
        return 1

    if args.app is not None:
        built_app = args.app.resolve(strict=True)
        resign_bundle_inside_out(built_app, identity)
    else:
        arch = platform.machine()
        rid = "osx-arm64" if arch == "arm64" else "osx-x64"
        out = args.output.resolve()
        if (out / rid).exists():
            shutil.rmtree(out / rid)
        for old in out.glob("PiuLink-Mac-*"):
            old.unlink(missing_ok=True)
        out.mkdir(parents=True, exist_ok=True)
        cache = Path.home() / "Library/Caches/piulink-rust-target"
        cache.mkdir(parents=True, exist_ok=True)
        target_link = out / "rust-target"
        if target_link.is_symlink() or target_link.exists():
            if target_link.is_symlink():
                target_link.unlink()
        if not target_link.exists():
            target_link.symlink_to(cache)
        subprocess.run(
            [
                sys.executable,
                str(INSTALLERS / "build-bundle.py"),
                str(out),
                "--pure-rust",
                "--runtime",
                rid,
                "--sign-identity",
                identity,
                "--no-timestamp",
                "--no-hardened-runtime",
            ],
            check=True,
        )
        built_app = out / rid / "PiuLink.app"

    # Stop running PiuLink instances and all helper binaries before replacing /Applications/PiuLink.app
    for proc_name in (
        "piulink-mac",
        "PiuLink.Mac",
        "PiuLinkHost",
        "PiuLinkStream",
        "PiuLinkCapture",
        "PiuLinkAudioCapture",
        "PiuLinkClipboard",
        "PiuLinkDirectoryTransfer",
        "PiuLinkMicrophone",
        "PiuLinkVirtualDisplay",
        "PiuLinkMicrophoneCapture",
        "PiuLinkDeviceSigner",
        "piulink-direct",
    ):
        subprocess.run(["pkill", "-x", proc_name], check=False)

    dest = args.dest
    tmp_dest = dest.with_name(dest.name + ".staging")
    if tmp_dest.exists():
        shutil.rmtree(tmp_dest)
    subprocess.run(["ditto", str(built_app), str(tmp_dest)], check=True)
    if dest.exists():
        shutil.rmtree(dest)
    tmp_dest.rename(dest)

    subprocess.run(["codesign", "--verify", "--deep", "--strict", str(dest)], check=True)
    req = subprocess.run(["codesign", "-d", "-r-", str(dest)], capture_output=True, text=True)
    print(f"[install-local] Installed {dest}")
    print(req.stdout.strip() or req.stderr.strip())
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
