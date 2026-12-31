"""Package PiuLink's single integrated pure-Rust Linux Suite DEB.

Going forward, Linux ships ONLY ONE integrated suite package
(`piulink-suite_<version>_<arch>.deb`) bundling the pure-Rust binaries:
  - piulink-linux-client
  - piulink-linux-player
  - piulink-linux-host
  - piulink-stream-host
  - piulink-direct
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
    "piulink-direct",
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
ExecStartPre=-/usr/bin/piulink-linux-host repair-desktop
ExecStart=/usr/bin/piulink-linux-host run
KillMode=control-group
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
    "gstreamer1.0-tools, gstreamer1.0-pipewire, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good, "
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
    icon_src = ROOT / "assets/brand/exports/google-play/piulink-google-play-512.png"
    if icon_src.is_file():
        cmd.extend(["--icon", str(icon_src)])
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
        if not icon_src.is_file():
            icon_src = ROOT / "apps/linux-suite/rust-suite/assets/piulink.png"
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
        postinst = root / "DEBIAN/postinst"
        write_text(
            postinst,
            "#!/bin/sh\nset -e\n"
            "if [ \"$1\" = \"configure\" ]; then\n"
            "  if command -v udevadm >/dev/null 2>&1; then\n"
            "    udevadm control --reload-rules >/dev/null 2>&1 || true\n"
            "    udevadm trigger /dev/uinput >/dev/null 2>&1 || true\n"
            "  fi\n"
            "  if command -v setcap >/dev/null 2>&1 && [ -x /usr/bin/piulink-stream-host ]; then\n"
            "    setcap cap_sys_admin+p /usr/bin/piulink-stream-host >/dev/null 2>&1 || true\n"
            "  fi\n"
            "  if command -v gtk-update-icon-cache >/dev/null 2>&1; then\n"
            "    gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor >/dev/null 2>&1 || true\n"
            "  fi\n"
            "  if command -v update-desktop-database >/dev/null 2>&1; then\n"
            "    update-desktop-database -q /usr/share/applications >/dev/null 2>&1 || true\n"
            "  fi\n"
            "  clean_user() {\n"
            "    u=\"$1\"; uid=\"$2\"; home=\"$3\"\n"
            "    [ -n \"$u\" ] && [ -n \"$home\" ] && [ -d \"$home\" ] || return 0\n"
            "    link=\"$home/.local/bin/piulink-host\"\n"
            "    if [ -L \"$link\" ] && [ ! -e \"$link\" ]; then rm -f \"$link\" >/dev/null 2>&1 || true; fi\n"
            "    unit=\"$home/.config/systemd/user/piulink-host.service\"\n"
            "    if [ -L \"$unit\" ] && [ ! -e \"$unit\" ]; then\n"
            "      rm -f \"$unit\" >/dev/null 2>&1 || true\n"
            "    elif [ -f \"$unit\" ]; then\n"
            "      if grep -qE '^ExecStart=.*piulink-host( |$)' \"$unit\" 2>/dev/null || grep -qE '^ExecStart=.*/\\.local/bin/piulink-linux-host( |$)' \"$unit\" 2>/dev/null; then\n"
            "        rm -f \"$unit\" >/dev/null 2>&1 || true\n"
            "      fi\n"
            "    fi\n"
            "    if [ -n \"$uid\" ] && [ -d \"/run/user/$uid\" ] && command -v systemctl >/dev/null 2>&1; then\n"
            "      if [ \"$(id -u)\" -eq 0 ] && command -v runuser >/dev/null 2>&1; then\n"
            "        runuser -u \"$u\" -- env XDG_RUNTIME_DIR=\"/run/user/$uid\" DBUS_SESSION_BUS_ADDRESS=\"unix:path=/run/user/$uid/bus\" systemctl --user daemon-reload >/dev/null 2>&1 || true\n"
            "        runuser -u \"$u\" -- env XDG_RUNTIME_DIR=\"/run/user/$uid\" DBUS_SESSION_BUS_ADDRESS=\"unix:path=/run/user/$uid/bus\" systemctl --user try-restart piulink-host.service >/dev/null 2>&1 || true\n"
            "      elif [ \"$(id -u)\" -eq \"$uid\" ]; then\n"
            "        XDG_RUNTIME_DIR=\"/run/user/$uid\" systemctl --user daemon-reload >/dev/null 2>&1 || true\n"
            "        XDG_RUNTIME_DIR=\"/run/user/$uid\" systemctl --user try-restart piulink-host.service >/dev/null 2>&1 || true\n"
            "      fi\n"
            "    fi\n"
            "  }\n"
            "  if [ -n \"${SUDO_USER:-}\" ] && [ \"$SUDO_USER\" != \"root\" ]; then\n"
            "    suid=$(id -u \"$SUDO_USER\" 2>/dev/null || true)\n"
            "    shome=$(getent passwd \"$SUDO_USER\" 2>/dev/null | cut -d: -f6 || true)\n"
            "    clean_user \"$SUDO_USER\" \"$suid\" \"$shome\"\n"
            "  fi\n"
            "  if command -v loginctl >/dev/null 2>&1; then\n"
            "    loginctl list-users --no-legend 2>/dev/null | while read -r uid u _; do\n"
            "      [ \"$uid\" -ge 1000 ] 2>/dev/null || continue\n"
            "      [ \"$u\" = \"${SUDO_USER:-}\" ] && continue\n"
            "      uhome=$(getent passwd \"$u\" 2>/dev/null | cut -d: -f6 || true)\n"
            "      clean_user \"$u\" \"$uid\" \"$uhome\"\n"
            "    done || true\n"
            "  fi\n"
            "fi\nexit 0\n",
        )
        postinst.chmod(0o755)
        prerm = root / "DEBIAN/prerm"
        write_text(
            prerm,
            "#!/bin/sh\nset -e\n"
            "if [ \"$1\" = \"remove\" ] || [ \"$1\" = \"deconfigure\" ]; then\n"
            "  stop_user() {\n"
            "    u=\"$1\"; uid=\"$2\"\n"
            "    [ -n \"$u\" ] && [ -n \"$uid\" ] && [ -d \"/run/user/$uid\" ] && command -v systemctl >/dev/null 2>&1 || return 0\n"
            "    if [ \"$(id -u)\" -eq 0 ] && command -v runuser >/dev/null 2>&1; then\n"
            "      runuser -u \"$u\" -- env XDG_RUNTIME_DIR=\"/run/user/$uid\" DBUS_SESSION_BUS_ADDRESS=\"unix:path=/run/user/$uid/bus\" systemctl --user stop piulink-host.service >/dev/null 2>&1 || true\n"
            "    elif [ \"$(id -u)\" -eq \"$uid\" ]; then\n"
            "      XDG_RUNTIME_DIR=\"/run/user/$uid\" systemctl --user stop piulink-host.service >/dev/null 2>&1 || true\n"
            "    fi\n"
            "  }\n"
            "  if [ \"$(id -u)\" -ne 0 ] && [ -n \"${XDG_RUNTIME_DIR:-}\" ] && command -v systemctl >/dev/null 2>&1; then\n"
            "    systemctl --user stop piulink-host.service >/dev/null 2>&1 || true\n"
            "  fi\n"
            "  if [ -n \"${SUDO_USER:-}\" ] && [ \"$SUDO_USER\" != \"root\" ]; then\n"
            "    suid=$(id -u \"$SUDO_USER\" 2>/dev/null || true)\n"
            "    stop_user \"$SUDO_USER\" \"$suid\"\n"
            "  fi\n"
            "  if command -v loginctl >/dev/null 2>&1; then\n"
            "    loginctl list-users --no-legend 2>/dev/null | while read -r uid u _; do\n"
            "      [ \"$uid\" -ge 1000 ] 2>/dev/null || continue\n"
            "      stop_user \"$u\" \"$uid\"\n"
            "    done || true\n"
            "  fi\n"
            "fi\nexit 0\n",
        )
        prerm.chmod(0o755)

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
