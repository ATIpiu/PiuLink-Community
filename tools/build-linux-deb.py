"""Package PiuLink's single integrated pure-Rust Linux Suite DEB.

Going forward, Linux ships ONLY ONE integrated suite package
(`piulink-suite_<version>_<arch>.deb`) bundling the pure-Rust binaries:
  - piulink-linux-client
  - piulink-linux-player
  - piulink-linux-host
  - piulink-stream-host
  - piulink-suite
  - (optional) piulink-linux

No .NET, Qt, Sunshine, or C native shim (`libpiulink-x11-input.so`) artifacts
are packaged. When `piulink-suite` is present in `--bin-dir`, this script
delegates directly to `piulink-suite package-deb`; otherwise it stages the
same pure-Rust Debian layout and calls `dpkg-deb`.
"""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
REQUIRED_BINARIES = (
    "piulink-linux-client",
    "piulink-linux-player",
    "piulink-linux-host",
    "piulink-stream-host",
    "piulink-suite",
)
OPTIONAL_BINARIES = ("piulink-linux",)
FORBIDDEN_LEGACY = {
    "sunshine",
    "PiuLink-Stream",
    "libpiulink-x11-input.so",
    "PiuLink.Linux",
    "PiuLink.Host.Linux",
    "piulink-suite-setup",
    "piulink-host-setup-user",
    "bootstrap-ubuntu-26.04-x64.sh",
}

DESKTOP = """[Desktop Entry]
Type=Application
Name=PiuLink
Name[zh_CN]=PiuLink
Comment=PiuLink integrated remote desktop and streaming suite
Comment[zh_CN]=PiuLink 跨平台远程桌面与串流整合端
Exec=/usr/bin/piulink-linux-client
Icon=piulink
Terminal=false
Categories=Network;RemoteAccess;
StartupWMClass=piulink-linux-client
"""

SYSTEMD_UNIT = """[Unit]
Description=PiuLink Host for Linux
After=graphical-session.target pipewire-pulse.service

[Service]
Type=simple
ExecStart=/usr/bin/piulink-linux-host run
Restart=on-failure
RestartSec=3
TimeoutStopSec=15
UMask=0077

[Install]
WantedBy=default.target
"""

DEB_DEPENDS = "libc6 (>= 2.31)"
DEB_RECOMMENDS = (
    "libgtk-3-0t64 | libgtk-3-0, libwebkit2gtk-4.1-0, "
    "libavcodec62 | libavcodec61 | libavcodec60 | libavcodec-extra, "
    "libpipewire-0.3-0t64 | libpipewire-0.3-0, libpulse0, pulseaudio-utils, "
    "libx11-6, libxtst6, libva2, fonts-noto-cjk | fonts-wqy-microhei"
)


def write_text(path: Path, text: str, mode: int = 0o644) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text.replace("\r\n", "\n"), encoding="utf-8", newline="\n")
    path.chmod(mode)


def verify_elf(path: Path, arch: str) -> None:
    with path.open("rb") as binary:
        header = binary.read(20)
    expected = {"amd64": 62, "arm64": 183}[arch]
    if len(header) < 20 or header[:6] != b"\x7fELF\x02\x01" or struct.unpack_from("<H", header, 18)[0] != expected:
        raise ValueError(f"{path.name} is not a valid {arch} Linux ELF64 binary")


def build_via_rust_suite(bin_dir: Path, out_dir: Path, version: str, arch: str, licenses: Path | None) -> bool:
    suite_bin = bin_dir / "piulink-suite"
    if not suite_bin.is_file() or not os.access(suite_bin, os.X_OK):
        return False
    cmd = [
        str(suite_bin),
        "package-deb",
        "--bin-dir", str(bin_dir),
        "--out", str(out_dir),
        "--version", version,
        "--arch", arch,
    ]
    if licenses and licenses.is_dir():
        cmd.extend(["--licenses", str(licenses)])
    subprocess.run(cmd, check=True)
    return True


def build_via_dpkg_deb(bin_dir: Path, out_dir: Path, version: str, arch: str, licenses: Path | None) -> None:
    for entry in bin_dir.iterdir():
        name = entry.name
        if name in FORBIDDEN_LEGACY or name.lower().endswith((".dll", ".appimage")):
            raise ValueError(f"Refusing to package legacy non-Rust artifact: {name}")

    missing = [name for name in REQUIRED_BINARIES if not (bin_dir / name).is_file()]
    if missing:
        raise ValueError(f"Missing required pure-Rust suite binaries in {bin_dir}: {', '.join(missing)}")

    out_dir.mkdir(parents=True, exist_ok=True)
    output = out_dir / f"piulink-suite_{version}_{arch}.deb"

    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp) / "root"
        usr_bin = root / "usr/bin"
        usr_bin.mkdir(parents=True)

        for name in REQUIRED_BINARIES + OPTIONAL_BINARIES:
            src = bin_dir / name
            if not src.is_file():
                continue
            verify_elf(src, arch)
            dst = usr_bin / name
            shutil.copy2(src, dst)
            dst.chmod(0o755)

        write_text(root / "usr/share/applications/piulink.desktop", DESKTOP)
        write_text(root / "usr/lib/systemd/user/piulink-host.service", SYSTEMD_UNIT)
        write_text(root / "usr/share/piulink-suite/version", version + "\n")

        icon_src = ROOT / "assets/brand/exports/google-play/piulink-google-play-512.png"
        if icon_src.is_file():
            icon_dst = root / "usr/share/icons/hicolor/512x512/apps/piulink.png"
            icon_dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(icon_src, icon_dst)
            icon_dst.chmod(0o644)

        docs = root / "usr/share/doc/piulink-suite"
        docs.mkdir(parents=True)
        shutil.copyfile(ROOT / "apps/linux-suite/README.md", docs / "README.md")
        lic_dir = licenses if (licenses and licenses.is_dir()) else (ROOT / "licenses")
        notice = lic_dir / "PiuLink-Notice.txt"
        terms = lic_dir / "PolyForm-Noncommercial-1.0.0.txt"
        if notice.is_file() and terms.is_file():
            write_text(docs / "copyright", notice.read_text("utf-8").rstrip() + "\n" + terms.read_text("utf-8"))
        else:
            write_text(docs / "copyright", "PiuLink Integrated Suite for Linux (Pure Rust)\n")

        files = sorted(p for p in root.rglob("*") if p.is_file() and not p.is_symlink())
        write_text(
            root / "DEBIAN/md5sums",
            "".join(f"{hashlib.md5(p.read_bytes()).hexdigest()}  {p.relative_to(root).as_posix()}\n" for p in files),
        )
        size_kib = (sum(p.stat().st_size for p in files) + 1023) // 1024
        write_text(
            root / "DEBIAN/control",
            f"Package: piulink-suite\n"
            f"Version: {version}\n"
            f"Architecture: {arch}\n"
            f"Maintainer: ATIPiu Labs <51857097+ATIpiu@users.noreply.github.com>\n"
            f"Section: net\n"
            f"Priority: optional\n"
            f"Installed-Size: {size_kib}\n"
            f"Depends: {DEB_DEPENDS}\n"
            f"Recommends: {DEB_RECOMMENDS}\n"
            f"Provides: piulink-client, piulink-host\n"
            f"Conflicts: piulink-client, piulink-host\n"
            f"Replaces: piulink-client, piulink-host\n"
            f"Homepage: https://github.com/ATIpiu/PiuLink-Community\n"
            f"Description: PiuLink integrated pure-Rust remote desktop and streaming suite for Linux\n",
        )

        with tempfile.TemporaryDirectory(dir=out_dir) as staging:
            pending = Path(staging) / output.name
            subprocess.run(
                ["dpkg-deb", "--root-owner-group", "-Zxz", "-z6", "--build", str(root), str(pending)],
                check=True,
            )
            os.replace(pending, output)

    print(output.name, output.stat().st_size, flush=True)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--bin-dir", "--suite-apps", dest="bin_dir", type=Path, required=True,
        help="Directory containing the compiled pure-Rust Linux suite binaries",
    )
    parser.add_argument(
        "--packages", "--out", dest="packages", type=Path, required=True,
        help="Output directory for piulink-suite_<version>_<arch>.deb",
    )
    parser.add_argument("--licenses", type=Path, help="Optional licenses directory")
    parser.add_argument("--arch", choices=("amd64", "arm64"), default="amd64", help="Target Debian architecture")
    parser.add_argument("--version", help="Override suite version (defaults to apps/linux-suite/VERSION)")
    args = parser.parse_args()

    version = (args.version or (ROOT / "apps/linux-suite/VERSION").read_text("utf-8")).strip()
    if not build_via_rust_suite(args.bin_dir, args.packages, version, args.arch, args.licenses):
        build_via_dpkg_deb(args.bin_dir, args.packages, version, args.arch, args.licenses)


if __name__ == "__main__":
    main()
