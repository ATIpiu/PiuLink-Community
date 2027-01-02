"""Sync website catalog, SRI integrity manifest, and GitHub README from updates/channels.json."""
import argparse
import base64
from datetime import date
import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
REPO_URL = "https://github.com/ATIpiu/PiuLink-Community"


def sri_from_hex(sha256_hex: str) -> str:
    return "sha256-" + base64.b64encode(bytes.fromhex(sha256_hex)).decode("ascii")


def release_url(entry: dict) -> str:
    return f"{REPO_URL}/releases/download/{entry['tag']}/{entry['name']}"


def replace_once(text: str, pattern: str, replacement: str, label: str) -> str:
    updated, count = re.subn(pattern, replacement, text, count=1, flags=re.S)
    if count != 1:
        raise ValueError(f"Expected 1 match for {label}, got {count}")
    return updated


def update_package_block(catalog: str, pkg_id: str, entry: dict, portable: dict | None = None) -> str:
    # Locate the exact object block starting with `id: "<pkg_id>"`
    marker = f'id: "{pkg_id}"'
    start = catalog.find(marker)
    if start < 0:
        raise ValueError(f"Package id not found in catalog.js: {pkg_id}")
    # Find the enclosing `{` before marker and matching `}` after marker
    brace_start = catalog.rfind("{", 0, start)
    depth = 0
    brace_end = -1
    for i in range(brace_start, len(catalog)):
        ch = catalog[i]
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                brace_end = i + 1
                break
    if brace_end < 0:
        raise ValueError(f"Unclosed package object for {pkg_id}")

    block = catalog[brace_start:brace_end]
    portable_idx = block.find("portable:")
    head = block if portable_idx < 0 else block[:portable_idx]
    tail = "" if portable_idx < 0 else block[portable_idx:]

    head = replace_once(head, r'version:\s*"[^"]+"', f'version: "{entry["version"]}"', f"{pkg_id}.version")
    head = replace_once(head, r"bytes:\s*\d+", f'bytes: {entry["bytes"]}', f"{pkg_id}.bytes")
    if "sha256" in entry:
        if re.search(r'sha256:\s*"[0-9a-fA-F]+"', head):
            head = replace_once(head, r'sha256:\s*"[0-9a-fA-F]+"', f'sha256: "{entry["sha256"]}"', f"{pkg_id}.sha256")
        else:
            head = replace_once(
                head,
                r"(bytes:\s*\d+,)",
                rf'\1\n        sha256: "{entry["sha256"]}",',
                f"{pkg_id}.sha256.insert",
            )
    mib_label = f'{entry["bytes"] / (1024 * 1024):.2f} MiB'
    head = re.sub(
        r'(description:\s*"[^"]*?)\d+\.\d+\s*MiB([^"]*")',
        lambda m: f"{m.group(1)}{mib_label}{m.group(2)}",
        head,
        count=1,
        flags=re.S,
    )
    head = replace_once(
        head,
        r'url:\s*published\("[^"]+",\s*"[^"]+"\)',
        f'url: published("{entry["tag"]}", "{entry["name"]}")',
        f"{pkg_id}.url",
    )

    if portable is not None:
        if not tail:
            raise ValueError(f"Expected portable block for {pkg_id}")
        tail = replace_once(tail, r"bytes:\s*\d+", f'bytes: {portable["bytes"]}', f"{pkg_id}.portable.bytes")
        tail = replace_once(
            tail,
            r'url:\s*published\("[^"]+",\s*"[^"]+"\)',
            f'url: published("{portable["tag"]}", "{portable["name"]}")',
            f"{pkg_id}.portable.url",
        )

    return catalog[:brace_start] + head + tail + catalog[brace_end:]


def sync_catalog(channels: dict, release_date: str) -> None:
    path = ROOT / "sites/downloads/src/catalog.js"
    text = path.read_text("utf-8")

    display_date = release_date.replace("-", ".")
    text = replace_once(text, r'date:\s*"\d{4}-\d{2}-\d{2}"', f'date: "{release_date}"', "edition.date")
    text = replace_once(
        text, r'displayDate:\s*"\d{4}\.\d{2}\.\d{2}"', f'displayDate: "{display_date}"', "edition.displayDate"
    )
    package_specs = [
        ("win-suite", None),
        ("win-assist", None),
        ("android-client", None),
        ("android-arm64", None),
        ("mac-arm64", None),
        ("mac-x64", None),
        ("mac-assist", None),
        ("ios-client", None),
        ("harmony-client", None),
        ("linux-suite", None),
        ("linux-assist", None),
    ]
    for pkg_id, portable_id in package_specs:
        text = update_package_block(
            text,
            pkg_id,
            channels[pkg_id],
            channels[portable_id] if portable_id else None,
        )

    source_tags = [
        ("apps/macos-client", channels["mac-arm64"]["tag"]),
        ("apps/ios-client", channels["ios-client"]["tag"]),
        ("apps/harmony-client", channels["harmony-client"]["tag"]),
    ]
    for subdir, tag in source_tags:
        text = replace_once(
            text,
            rf'source:\s*repository \+ "/tree/[^/]+/{re.escape(subdir)}"',
            f'source: repository + "/tree/{tag}/{subdir}"',
            f"source:{subdir}",
        )

    path.write_text(text, "utf-8", newline="\n")


def sync_device(channels: dict) -> None:
    _ = channels


def sync_integrity(channels: dict) -> None:
    keys = [
        "win-suite",
        "win-assist",
        "android-client",
        "android-arm64",
        "mac-arm64",
        "mac-x64",
        "mac-assist",
        "ios-client",
        "harmony-client",
        "linux-suite",
        "linux-assist",
    ]
    integrity = {}
    for key in keys:
        entry = channels[key]
        integrity[release_url(entry)] = sri_from_hex(entry["sha256"])

    path = ROOT / "sites/downloads/src/release-integrity.json"
    ordered = {k: integrity[k] for k in sorted(integrity)}
    path.write_text(json.dumps(ordered, indent=2) + "\n", "utf-8", newline="\n")


def sync_readme(channels: dict) -> None:
    path = ROOT / "README.md"
    text = path.read_text("utf-8")

    def release_link(key: str, label: str) -> str:
        entry = channels[key]
        return f'[{label} {entry["version"]}]({REPO_URL}/releases/tag/{entry["tag"]})'

    table_rows = [
        (
            r"(?m)^\| 远程诊断助手 \| [^\n]+$",
            "| 远程诊断助手 | [Windows / macOS / Linux（官网各平台页）](https://blog.atipiu.org/piulink/#downloads) | "
            + " · ".join(release_link(key, name) for key, name in (
                ("win-assist", "Windows"), ("mac-assist", "macOS"), ("linux-assist", "Linux")
            )) + " |",
            "README assist row",
        ),
        (
            r"\| Windows x64 \| \[[^\]]+\]\([^)]+\) \| \[[^\]]+\]\([^)]+\) \|",
            f'| Windows x64 | [一体化整合版 EXE](https://blog.atipiu.org/piulink/?platform=windows#downloads) | [{channels["win-suite"]["version"]}]({REPO_URL}/releases/tag/{channels["win-suite"]["tag"]}) |',
            "README Windows row",
        ),
        (
            r"\| Android \| \[[^\]]+\]\([^)]+\) \| \[[^\]]+\]\([^)]+\) \|",
            f'| Android | [通用或 ARM64 APK](https://blog.atipiu.org/piulink/?platform=android#downloads) | [{channels["android-client"]["version"]}]({REPO_URL}/releases/tag/{channels["android-client"]["tag"]}) |',
            "README Android row",
        ),
        (
            r"\| iPhone / iPad \| \[[^\]]+\]\([^)]+\) \| \[[^\]]+\]\([^)]+\) \|",
            f'| iPhone / iPad | [ARM64 未签名 IPA](https://blog.atipiu.org/piulink/?platform=ios#downloads) | [{channels["ios-client"]["version"]}]({REPO_URL}/releases/tag/{channels["ios-client"]["tag"]}) |',
            "README iOS row",
        ),
        (
            r"(?m)^\| macOS \| \[Apple Silicon / Intel ZIP\][^\n]+$",
            "| macOS | [Apple Silicon / Intel ZIP](https://blog.atipiu.org/piulink/?platform=macos#downloads) | "
            + release_link("mac-arm64", "Apple Silicon") + " · " + release_link("mac-x64", "Intel") + " |",
            "README macOS row",
        ),
        (
            r"\| Linux \| \[[^\]]+\]\([^)]+\) \| \[[^\]]+\]\([^)]+\)(?: / \[[^\]]+\]\([^)]+\))? \|",
            f'| Linux | [一体化整合版 DEB](https://blog.atipiu.org/piulink/?platform=linux#downloads) | [{channels["linux-suite"]["version"]}]({REPO_URL}/releases/tag/{channels["linux-suite"]["tag"]}) |',
            "README Linux row",
        ),
        (
            r"\| HarmonyOS（鸿蒙原生） \| \[[^\]]+\]\([^)]+\) \| \[[^\]]+\]\([^)]+\) \|",
            f'| HarmonyOS（鸿蒙原生） | [未签名 HAP（ARM64 / x86_64）](https://blog.atipiu.org/piulink/?platform=harmony#downloads) | [{channels["harmony-client"]["version"]}]({REPO_URL}/releases/tag/{channels["harmony-client"]["tag"]}) |',
            "README HarmonyOS row",
        ),
    ]
    for pattern, replacement, label in table_rows:
        text = replace_once(text, pattern, replacement, label)

    optional_updates = [
        (
            r"(\| macOS \| )\d+\.\d+\.\d+",
            rf'\g<1>{channels["mac-arm64"]["version"]}',
            "README macOS capability version",
        ),
        (
            r"(\| iOS / iPadOS \| )\d+\.\d+\.\d+",
            rf'\g<1>{channels["ios-client"]["version"]}',
            "README iOS capability version",
        ),
        (
            r"(\| HarmonyOS NEXT \| 原生客户端 )\d+\.\d+\.\d+",
            rf'\g<1>{channels["harmony-client"]["version"]}',
            "README HarmonyOS NEXT capability version",
        ),
    ]
    for pattern, replacement, label in optional_updates:
        text, count = re.subn(pattern, replacement, text, count=1)
        if count == 0:
            print(f"warning: optional README pattern did not match: {label}", file=sys.stderr)

    path.write_text(text, "utf-8", newline="\n")


def main() -> None:
    parser = argparse.ArgumentParser(description="Sync website catalog, SRI integrity, and README from updates/channels.json.")
    parser.add_argument("--date", default=date.today().isoformat(), help="Edition date YYYY-MM-DD (default: today)")
    args = parser.parse_args()

    channels = json.loads((ROOT / "updates/channels.json").read_text("utf-8"))
    sync_catalog(channels, args.date)
    sync_device(channels)
    sync_integrity(channels)
    sync_readme(channels)
    print(
        "Synced public surfaces from updates/channels.json:",
        f"win={channels['win-suite']['version']}",
        f"android={channels['android-client']['version']}",
        f"mac={channels['mac-arm64']['version']}",
        f"ios={channels['ios-client']['version']}",
        f"harmony={channels['harmony-client']['version']}",
        f"linux-suite={channels['linux-suite']['version']}",
    )


if __name__ == "__main__":
    main()
