"""Build a universal PiuLink streaming process for the macOS app bundle."""
import argparse
import json
import os
import plistlib
from pathlib import Path
import re
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]
CORE = ROOT / "engines/rust/integration/portable"


def run(*args, cwd=None, env=None):
    subprocess.run(args, cwd=cwd, env=env, check=True)


def brand_engine(source, iconset):
    app = source / "app"
    project = app / "app.pro"
    text = project.read_text()
    if text.count("    TARGET = Moonlight") != 1:
        raise ValueError("Unexpected macOS qmake target")
    project.write_text(text.replace("    TARGET = Moonlight", "    TARGET = PiuLinkStream"))
    plist = app / "Info.plist"
    with plist.open("rb") as f:
        info = plistlib.load(f)
    info.update(CFBundleExecutable="PiuLinkStream", CFBundleDisplayName="PiuLink",
                CFBundleName="PiuLink", CFBundleIdentifier="labs.atipiu.piulink.mac.stream",
                NSLocalNetworkUsageDescription="PiuLink connects to your streaming host on the local network.")
    with plist.open("wb") as f:
        plistlib.dump(info, f)
    icon = ROOT / "apps/ios-client/PiuLink.png"
    iconset.mkdir()
    for size in (16, 32, 128, 256, 512):
        for scale in (1, 2):
            suffix = "@2x" if scale == 2 else ""
            run("sips", "-z", str(size * scale), str(size * scale), icon,
                "--out", iconset / f"icon_{size}x{size}{suffix}.png")
    run("iconutil", "-c", "icns", iconset, "-o", app / "moonlight.icns")
    # Keep QSettings identifiers compatible with existing client credentials.
    main = app / "main.cpp"
    anchor = "QGuiApplication app(argc, argv);"
    content = main.read_text()
    if content.count(anchor) != 1 or content.count('app.setWindowIcon(QIcon(":/res/moonlight.svg"));') != 1:
        raise ValueError("Unexpected Qt window initialization")
    main.write_text(content.replace(anchor, anchor + '\n    app.setApplicationDisplayName("PiuLink");')
        .replace('app.setWindowIcon(QIcon(":/res/moonlight.svg"));',
                 'app.setWindowIcon(QIcon(QCoreApplication::applicationDirPath() + "/../Resources/moonlight.icns"));'))
    session = app / "streaming/session.cpp"
    session.write_text(session.read_text().replace(' + " - Moonlight"', ' + " - PiuLink"'))


def compile_receiver(source, build, out):
    build.mkdir()
    qmake_options = ["QMAKE_APPLE_DEVICE_ARCHS=x86_64 arm64"]
    make_env = None
    if sdk := os.environ.get("SDKROOT"):
        sdk_path = subprocess.check_output(["xcrun", "--sdk", sdk, "--show-sdk-path"], text=True).strip()
        sdk_version = subprocess.check_output(["xcrun", "--sdk", sdk, "--show-sdk-version"], text=True).strip()
        qmake_options.extend((f"QMAKE_MAC_SDK.macosx.Path={sdk_path}",
                              f"QMAKE_MAC_SDK.macosx.SDKVersion={sdk_version}"))
        # Qt compares against xcrun's default SDK even when qmake was explicitly given another.
        make_env = dict(os.environ, QT_MAC_SDK_NO_VERSION_CHECK="1")
    run("qmake", source / "moonlight-qt.pro", *qmake_options, cwd=build)
    run("make", "-j4", "release", cwd=build, env=make_env)
    app = build / "app/PiuLinkStream.app"
    # Check both slices of the actual process before shipping its dependencies.
    binary = app / "Contents/MacOS/PiuLinkStream"
    for arch in ("x86_64", "arm64"):
        run("xcrun", "lipo", binary, "-verify_arch", arch)
        symbols = subprocess.check_output(["xcrun", "nm", "-arch", arch, "-gU", binary], text=True)
        if not all(name in symbols.split() for name in ("_pl_video_recover", "_pl_rtsp_parse", "_pl_block_readiness", "_pl_audio_recover", "_pl_frame_stage", "_pl_nal_fragment_policy")):
            raise RuntimeError(f"Rust media symbols missing from {arch} client")
    run("macdeployqt", app, "-qmldir=" + str(source / "app"), "-appstore-compliant")
    # The deployed receiver must resolve Qt from its bundle, even on a machine
    # that happens to have the build SDK at the original absolute path.
    qt_libs = Path(subprocess.check_output(["qmake", "-query", "QT_INSTALL_LIBS"], text=True).strip()).resolve()
    commands = subprocess.check_output(["xcrun", "otool", "-l", binary], text=True)
    rpaths = re.findall(r"^\s*cmd LC_RPATH\s*\n\s*cmdsize \d+\s*\n\s*path (.+?) \(offset \d+\)$", commands, re.MULTILINE)
    for rpath in dict.fromkeys(rpaths):
        if rpath.startswith("/") and Path(rpath).resolve() == qt_libs:
            run("xcrun", "install_name_tool", "-delete_rpath", rpath, binary)
    # The offscreen platform is used only by the isolated loopback fixture.
    qt_plugins = Path(subprocess.check_output(["qmake", "-query", "QT_INSTALL_PLUGINS"], text=True).strip())
    offscreen = app / "Contents/PlugIns/platforms/libqoffscreen.dylib"
    shutil.copy2(qt_plugins / "platforms/libqoffscreen.dylib", offscreen)
    run("xcrun", "install_name_tool", "-rpath", "@loader_path/../../lib", "@loader_path/../../Frameworks", offscreen)
    for arch in ("x86_64", "arm64"):
        run("xcrun", "lipo", binary, "-verify_arch", arch)
        run("xcrun", "lipo", offscreen, "-verify_arch", arch)
    run("codesign", "--force", "--deep", "--sign", "-", app)
    run("ditto", app, out / "PiuLinkStream.app")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=False)
    source = out / "source"
    manifest = json.loads(Path(__file__).with_name("receiver-upstream.json").read_text())
    run("git", "init", "-q", source)
    run("git", "fetch", "--depth=1", manifest["repository"], manifest["commit"], cwd=source)
    run("git", "checkout", "--detach", "FETCH_HEAD", cwd=source)
    run("git", "submodule", "update", "--init", "--recursive", "--depth=1", cwd=source)
    run("git", "apply", Path(__file__).with_name("receiver-geometry.patch").resolve(), cwd=source)
    run(sys.executable, ROOT / "packages/client-security/prepare.py", "macos", source)
    run(sys.executable, CORE / "client.py", "macos", source / "moonlight-common-c/moonlight-common-c/src")
    run(sys.executable, ROOT / "packages/client-core/qt-access/prepare.py", source)
    run(sys.executable, ROOT / "packages/client-core/key-mapping/prepare-qt.py", source)
    brand_engine(source, out / "PiuLink.iconset")
    run("git", "apply", Path(__file__).with_name("receiver-headless-loopback.patch").resolve(), cwd=source)
    run("git", "apply", Path(__file__).with_name("receiver-ipv6.patch").resolve(), cwd=source)
    run("git", "apply", Path(__file__).with_name("receiver-hdr-loopback.patch").resolve(), cwd=source)
    run("git", "apply", Path(__file__).with_name("receiver-surround-loopback.patch").resolve(), cwd=source)
    run("git", "apply", Path(__file__).with_name("receiver-yuv444-loopback.patch").resolve(), cwd=source)
    run("git", "apply", Path(__file__).with_name("receiver-av1-loopback.patch").resolve(), cwd=source)
    lib = source / "PiuLinkCore"
    run(sys.executable, CORE / "apple.py", "macos", lib)
    with (source / "app/app.pro").open("a") as f:
        f.write('\nmacx: LIBS += "$$PWD/../PiuLinkCore/libpiulink_stream_core.a"\n')
    compile_receiver(source, out / "qt", out)


if __name__ == "__main__":
    main()
