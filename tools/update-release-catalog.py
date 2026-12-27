"""Index supported installers from a GitHub release after verifying their GitHub digests."""
import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import shutil, subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
REPO = "ATIpiu/PiuLink-Community"
DEFAULT_MIN_COMPATIBLE_PROTOCOL_VERSION = "0.7.0"
VERSION = r"(?P<v>\d+\.\d+\.\d+)"
FORMATS = {
    "win-suite": (
        rf"PiuLink-v{VERSION}-win-x64\.exe",
        rf"PiuLink-Windows-{VERSION}-win-x64\.exe",
    ),
    "android-client": (
        rf"PiuLink-v{VERSION}-android-universal\.apk",
        rf"PiuLink-Android-{VERSION}-nonRoot-universal-release\.apk",
    ),
    "android-arm64": (
        rf"PiuLink-v{VERSION}-android-arm64-v8a\.apk",
        rf"PiuLink-Android-{VERSION}-nonRoot-arm64-v8a-release\.apk",
    ),
    "harmony-client": (
        rf"PiuLink-v{VERSION}-harmonyos-unsigned\.hap",
        rf"PiuLink-HarmonyOS-{VERSION}-unsigned\.hap",
    ),
    "ios-client": (
        rf"PiuLink-v{VERSION}-ios-arm64-unsigned\.ipa",
        rf"PiuLink-iOS-{VERSION}-arm64-unsigned\.ipa",
    ),
    "mac-universal": (
        rf"PiuLink-v{VERSION}-macos-universal-unsigned\.zip",
        rf"PiuLink-Mac-{VERSION}-universal-unsigned\.zip",
    ),
    "linux-universal": (rf"PiuLink-Client-{VERSION}-linux-universal\.tar\.gz",),
    "linux-suite": (
        rf"PiuLink-v{VERSION}-linux-amd64\.deb",
        rf"piulink-suite_{VERSION}(?:-1)?_amd64\.deb",
    ),
    "linux-host": (rf"piulink-host_{VERSION}-1_amd64\.deb",),
    "linux-host-portable": (rf"PiuLink-Host-{VERSION}-ubuntu26\.04-x64\.tar\.gz",),
    "win-assist": (
        rf"PiuLink-v{VERSION}-assist-win-x64\.exe",
        rf"PiuLink-RemoteAssist-{VERSION}-win-x64\.exe",
    ),
    "mac-assist": (
        rf"PiuLink-v{VERSION}-assist-macos-universal\.zip",
        rf"PiuLink-RemoteAssist-{VERSION}-macos-universal\.zip",
    ),
    "linux-assist": (
        rf"PiuLink-v{VERSION}-assist-linux-x64\.tar\.gz",
        rf"PiuLink-RemoteAssist-{VERSION}-linux-x64\.tar\.gz",
    ),
}
for arch, deb in [("arm64", "arm64"), ("x64", "amd64")]:
    FORMATS["mac-" + arch] = (
        rf"PiuLink-v{VERSION}-macos-{arch}-unsigned\.zip",
        rf"PiuLink-Mac-{VERSION}-osx-{arch}-unsigned\.zip",
    )
    FORMATS["linux-" + arch] = (rf"piulink-client_{VERSION}-1_{deb}\.deb",)
    FORMATS["linux-" + arch + "-portable"] = (rf"PiuLink-Client-{VERSION}-linux-{arch}\.tar\.gz",)


def harmony_compatible_map(record, maps):
    # 0.1.3/0.1.4 read the entire 4 MiB inflate buffer on some HarmonyOS
    # versions. JSON whitespace keeps those installed clients upgradeable.
    blocks = gzip.decompress((maps / (record["mapSha256"] + ".gz")).read_bytes())
    if len(blocks) > 4 << 20:
        raise ValueError("HarmonyOS block map exceeds the client limit")
    packed = gzip.compress(blocks.ljust(4 << 20, b" "), compresslevel=6, mtime=0)
    digest = hashlib.sha256(packed).hexdigest()
    (maps / (digest + ".gz")).write_bytes(packed)
    return {**record, "mapSha256": digest}


def resolve_tunnel_target_dir() -> Path:
    cache_root = os.environ.get("PIULINK_RUST_CACHE_ROOT", "").strip()
    if cache_root:
        return Path(cache_root) / "tunnel"
    cargo_target = os.environ.get("CARGO_TARGET_DIR", "").strip()
    if cargo_target:
        return Path(cargo_target)
    return ROOT / "work" / "rust-tunnel-target"


def sha256_file(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def find_verified_local_asset(name: str, expected_digest: str, expected_size: int, local_dirs: list[Path]) -> Path | None:
    for directory in local_dirs:
        candidate = directory / name
        if not candidate.is_file() or candidate.stat().st_size != expected_size:
            continue
        if "sha256:" + sha256_file(candidate) == expected_digest:
            return candidate
    return None


def resolve_signing_key(explicit_path: str | None) -> tuple[str, dict[str, str]] | None:
    if explicit_path:
        path = Path(explicit_path).expanduser().resolve()
        if not path.is_file():
            raise FileNotFoundError(f"Signing key file not found: {path}")
        return str(path), os.environ.copy()
    if os.environ.get("PIULINK_UPDATE_SIGNING_KEY", "").strip():
        return "-", os.environ.copy()
    env_file = os.environ.get("PIULINK_UPDATE_SIGNING_KEY_FILE", "").strip()
    if env_file:
        path = Path(env_file).expanduser().resolve()
        if not path.is_file():
            raise FileNotFoundError(f"PIULINK_UPDATE_SIGNING_KEY_FILE not found: {path}")
        return str(path), os.environ.copy()
    default_key = Path.home() / ".piulink-keys" / "update-signing-ed25519.pkcs8.b64"
    if default_key.is_file():
        return str(default_key), os.environ.copy()
    return None


def main(
    tags: list[str],
    local_dirs: list[Path] | None = None,
    signing_key: str | None = None,
    require_signature: bool = False,
    min_protocol: str = DEFAULT_MIN_COMPATIBLE_PROTOCOL_VERSION,
):
    local_dirs = [d.resolve() for d in (local_dirs or [])]
    for tag in tags:
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,150}", tag):
            raise ValueError(f"Invalid release tag: {tag}")

    resolved_key = resolve_signing_key(signing_key)
    if require_signature and resolved_key is None:
        raise RuntimeError(
            "No update signing key available. Provide --signing-key, PIULINK_UPDATE_SIGNING_KEY, "
            "or place the key at ~/.piulink-keys/update-signing-ed25519.pkcs8.b64."
        )

    dist = ROOT / "updates"
    catalog = dist / "channels.json"
    channels = json.loads(catalog.read_text("utf-8"))
    target_dir = resolve_tunnel_target_dir()
    exe_name = "piulink-update-map.exe" if sys.platform == "win32" else "piulink-update-map"

    subprocess.run(
        [
            "cargo",
            "build",
            "--release",
            "--locked",
            "--manifest-path",
            str(ROOT / "engines/rust/tunnel/Cargo.toml"),
            "--bin",
            "piulink-update-map",
            "--target-dir",
            str(target_dir),
        ],
        check=True,
    )
    builder = target_dir / "release" / exe_name
    if not builder.is_file():
        raise FileNotFoundError(f"Built piulink-update-map not found at {builder}")

    with tempfile.TemporaryDirectory() as folder:
        temp = Path(folder)
        for tag in tags:
            release = json.loads(
                subprocess.check_output(["gh", "release", "view", tag, "-R", REPO, "--json", "assets,isDraft"])
            )
            if release["isDraft"]:
                raise ValueError(f"Publish the release before indexing: {tag}")
            for asset in release["assets"]:
                name = asset["name"]
                for channel, patterns in FORMATS.items():
                    match = next((m for p in patterns if (m := re.fullmatch(p, name))), None)
                    if not match:
                        continue
                    version = match["v"]
                    old = channels.get(channel)
                    if (
                        old
                        and old.get("mapSha256")
                        and tuple(map(int, old["version"].split("."))) >= tuple(map(int, version.split(".")))
                    ):
                        old_ver = tuple(map(int, old["version"].split(".")))
                        new_ver = tuple(map(int, version.split(".")))
                        incoming_digest = (asset.get("digest") or "").strip().lower()
                        incoming_sha = incoming_digest.removeprefix("sha256:")
                        existing_sha = (old.get("sha256") or "").strip().lower()
                        if old_ver == new_ver and incoming_sha and existing_sha and incoming_sha != existing_sha:
                            raise ValueError(
                                f"Channel '{channel}' already has version {old['version']} indexed with "
                                f"sha256 {existing_sha}, but release asset '{name}' in {tag} has "
                                f"sha256 {incoming_sha}. Release tags are immutable; bump the version number "
                                f"and publish a new release tag instead."
                            )
                        break
                    if not 0 < asset["size"] <= 1 << 30:
                        raise ValueError("Unexpected asset size")
                    file = find_verified_local_asset(name, asset["digest"], asset["size"], local_dirs)
                    if file is None:
                        subprocess.run(
                            ["gh", "release", "download", tag, "-R", REPO, "--pattern", name, "--dir", temp],
                            check=True,
                        )
                        file = temp / name
                        digest = sha256_file(file)
                        if "sha256:" + digest != asset["digest"] or file.stat().st_size != asset["size"]:
                            raise ValueError(f"GitHub digest mismatch for {name}")
                    else:
                        print(f"Reusing verified local asset for {tag}: {file}")
                    record = json.loads(subprocess.check_output([builder, file, dist / "maps", version, tag]))
                    if min_protocol and "minCompatibleProtocolVersion" not in record:
                        record["minCompatibleProtocolVersion"] = min_protocol
                    channels[channel] = (
                        harmony_compatible_map(record, dist / "maps") if channel == "harmony-client" else record
                    )
                    if channel == "win-suite":
                        # Earlier standalone installations still request their original channel.
                        for legacy in ("win-host", "win-client"):
                            channels[legacy] = record
                    break
    # Keep previous maps available to downloads that are already in progress.
    # Always write LF line endings so Ed25519 signatures match GitHub raw bytes across OSes.
    catalog_tmp = dist / "channels.json.tmp"
    sig_path = dist / "channels.json.sig"
    sig_tmp = dist / "channels.json.sig.tmp"
    catalog_bak = dist / "channels.json.bak"
    try:
        catalog_tmp.write_text(json.dumps(channels, indent=2) + "\n", encoding="utf-8", newline="\n")
        if resolved_key is not None:
            key_arg, env = resolved_key
            subprocess.run([str(builder), "sign", str(catalog_tmp), key_arg, str(sig_tmp)], check=True, env=env)
            if not sig_tmp.is_file() or not sig_tmp.read_bytes().strip():
                raise RuntimeError(f"Signing produced an empty signature file: {sig_tmp}")
            subprocess.run([str(builder), "verify", str(catalog_tmp), str(sig_tmp)], check=True)

            had_catalog = catalog.exists()
            if had_catalog:
                shutil.copy2(catalog, catalog_bak)
            catalog_tmp.replace(catalog)
            try:
                sig_tmp.replace(sig_path)
            except BaseException:
                if had_catalog and catalog_bak.exists():
                    catalog_bak.replace(catalog)
                elif not had_catalog and catalog.exists():
                    catalog.unlink(missing_ok=True)
                raise
            else:
                catalog_bak.unlink(missing_ok=True)
            print(f"Signed and verified {sig_path}")
        else:
            catalog_tmp.replace(catalog)
            print(
                "WARNING: updates/channels.json was updated WITHOUT refreshing updates/channels.json.sig "
                "(no Ed25519 signing key configured). Run `piulink-update-map sign updates/channels.json <key>` "
                "before publishing so new clients accept the catalog.",
                file=sys.stderr,
            )
    except BaseException:
        catalog_tmp.unlink(missing_ok=True)
        sig_tmp.unlink(missing_ok=True)
        raise


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tags", nargs="+", help="One or more GitHub release tags to index.")
    parser.add_argument(
        "--local-dir",
        dest="local_dirs",
        action="append",
        default=[],
        help="Optional local directory containing built installers to reuse if SHA-256 and size match GitHub.",
    )
    parser.add_argument(
        "--signing-key",
        default=None,
        help="Optional path to Ed25519 PKCS#8 signing key file (defaults to PIULINK_UPDATE_SIGNING_KEY or ~/.piulink-keys/update-signing-ed25519.pkcs8.b64).",
    )
    parser.add_argument(
        "--require-signature",
        action="store_true",
        help="Fail if no Ed25519 signing key is available to sign updates/channels.json.",
    )
    parser.add_argument(
        "--min-protocol",
        default=DEFAULT_MIN_COMPATIBLE_PROTOCOL_VERSION,
        help="Optional minCompatibleProtocolVersion to emit in generated channel entries.",
    )
    parsed = parser.parse_args()
    main(
        parsed.tags,
        [Path(p) for p in parsed.local_dirs],
        parsed.signing_key,
        parsed.require_signature,
        parsed.min_protocol,
    )
