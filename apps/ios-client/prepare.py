"""Prepare the PiuLink iPhone Xcode project from its exact upstream revision."""
import argparse
import os
import sys
from pathlib import Path
import shutil
import subprocess
import tempfile


UPSTREAM = "https://github.com/moonlight-stream/moonlight-ios.git"
REVISION = "02dc9780496eeeac6d01c8bbdccb8b6fe71ef28a"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new directory for the editable Xcode project")
    parser.add_argument("--sources-only", action="store_true", help="apply patches without building the Apple transport framework")
    parser.add_argument("--app-store", action="store_true",
                        help="configure for App Store distribution (removes in-app IPA updater UI and defines PIULINK_APP_STORE=1)")
    parser.add_argument("--bundle-id", help="override the iOS app PRODUCT_BUNDLE_IDENTIFIER (default: labs.atipiu.piulink.ios)")
    parser.add_argument("--team-id", help="set DEVELOPMENT_TEAM in the generated Xcode project")
    args = parser.parse_args()
    dest = args.output.resolve()
    if dest.exists():
        parser.error(f"Choose a new directory to preserve existing work: {dest}")
    sources = Path(__file__).resolve().parent
    dest.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dest.parent) as temp:
        checkout = Path(temp) / "src"
        subprocess.run(["git", "init", "-q", str(checkout)], check=True)

        def git(*args):
            subprocess.run(["git", "-C", str(checkout), *args], check=True)

        git("config", "core.autocrlf", "false")
        git("remote", "add", "origin", UPSTREAM)
        git("fetch", "--depth=1", "origin", REVISION)
        git("checkout", "--detach", REVISION)
        git("submodule", "update", "--init", "--recursive", "--depth", "1")
        def apply_patch(name, *options):
            patch = Path(temp) / (name + ".patch")
            patch.write_bytes((sources / patch.name).read_bytes().replace(b"\r\n", b"\n"))
            git("apply", *options, str(patch))

        for name in ("piulink-ios", "rendezvous", "p2p", "diagnostics", "updates", "peer-confirmation"):
            apply_patch(name)
        subprocess.run([sys.executable, sources.parents[1] / "packages/client-security/prepare.py", "ios", checkout], check=True)
        apply_patch("device-access")
        apply_patch("presentation")
        apply_patch("video-size", "--unidiff-zero")
        apply_patch("scene-lifecycle")
        apply_patch("android-home")
        subprocess.run([sys.executable, sources / "prepare-key-mapping.py", checkout], check=True)
        apply_patch("android-settings")
        apply_patch("video-mode-persistence")
        apply_patch("android-stream-menu")
        apply_patch("android-stream-touchpad")
        apply_patch("android-device-layout")
        apply_patch("display-selection")
        apply_patch("android-stream-video-mode")
        apply_patch("video-mode-reconnect")
        apply_patch("ui-audit")
        apply_patch("trackpad-zoom")
        apply_patch("super-screen")
        apply_patch("live-mode-preference")
        apply_patch("shared-rust-session")
        apply_patch("companion-port")
        apply_patch("manual-host-port")
        apply_patch("focus-added-host")
        apply_patch("prepair-companion-route", "--unidiff-zero")
        apply_patch("host-reachability")
        apply_patch("host-help")
        apply_patch("published-app-label")
        apply_patch("stream-keyboard-focus", "--unidiff-zero")
        apply_patch("direct-first-invite")
        apply_patch("scan-host-invitation", "--unidiff-zero")
        apply_patch("scan-host-invitation-localization", "--unidiff-zero")
        apply_patch("live-host-display", "--unidiff-zero")
        apply_patch("shared-rust-eligible", "--unidiff-zero")
        apply_patch("space-gray-bento", "--unidiff-zero")
        apply_patch("bento-accessibility", "--unidiff-zero")
        apply_patch("cloud-home", "--unidiff-zero")
        apply_patch("settings-preset-selection", "--unidiff-zero")
        apply_patch("shared-rust-audio-diagnostics", "--unidiff-zero")
        apply_patch("live-bitrate", "--unidiff-zero")
        apply_patch("picture-in-picture", "--unidiff-zero")
        apply_patch("picture-in-picture-opt-in", "--unidiff-zero")
        apply_patch("picture-in-picture-manual", "--unidiff-zero")
        apply_patch("prepared-resume", "--unidiff-zero")
        apply_patch("library-layout", "--unidiff-zero")
        apply_patch("titanium-stream-menu", "--unidiff-zero")
        apply_patch("windows-live-super-screen", "--unidiff-zero")
        apply_patch("windows-physical-mode", "--unidiff-zero")
        apply_patch("windows-capture-feedback")
        apply_patch("stream-keyboard-accessibility", "--unidiff-zero")
        apply_patch("titanium-home", "--unidiff-zero")
        apply_patch("device-remarks", "--unidiff-zero")
        apply_patch("dedicated-host-port", "--unidiff-zero")
        apply_patch("lan-only-invitations", "--unidiff-zero")
        apply_patch("matte-glass")
        apply_patch("matte-device-workspace")
        apply_patch("matte-connection-pages")
        apply_patch("matte-native-parity")
        apply_patch("matte-saved-routes")
        apply_patch("matte-host-tools")
        apply_patch("matte-web-home")
        apply_patch("stream-keyboard-compact")
        apply_patch("stream-viewport-layout")
        apply_patch("bonjour-lan-probe")
        apply_patch("paired-lan-port-recovery")
        apply_patch("dualsense-capability")
        import plistlib
        info = checkout / "Limelight/Limelight-Info.plist"
        info_data = plistlib.loads(info.read_bytes())
        info_data["UIRequiredDeviceCapabilities"] = ["arm64"]
        info_data["NSMicrophoneUsageDescription"] = (
            "When you turn on microphone sharing, PiuLink sends audio from your device to your paired streaming host."
        )
        info.write_bytes(plistlib.dumps(info_data, sort_keys=False))
        zh_strings = checkout / "Limelight/zh-Hans.lproj/InfoPlist.strings"
        if zh_strings.is_file():
            zh_text = zh_strings.read_text(encoding="utf-8")
            if "NSMicrophoneUsageDescription" not in zh_text:
                if zh_text and not zh_text.endswith("\n"):
                    zh_text += "\n"
                zh_text += '"NSMicrophoneUsageDescription" = "点按共享麦克风后，PiuLink 将本机声音发送给当前配对的串流主机。";\n'
                zh_strings.write_text(zh_text, encoding="utf-8")
        for name in ("PLAndroidTheme.h", "PLAndroidHome.h", "PLDiagnostics.h", "PLDiagnostics.m", "PLUpdate.h", "PLUpdate.m",
                     "PLDeviceAccess.h", "PLDeviceAccess.m", "PLMobileBridge.h", "PLMobileBridge.m", "PLHostDevices.h", "PLHostDevices.m",
                     "PLStreamEngine.h", "PLStreamEngine.m", "PLSharedRustRoute.h", "PLInviteScanner.h", "PLInviteScanner.m",
                     "PLPictureInPicture.h", "PLPreparedResume.h", "PLSendFile.h", "PLMatteWebHome.h", "PLMatteWebActions.inc",
                     "PLRightDock.h", "PLRightDock.m", "PLVirtualWasd.h", "PLVirtualWasd.m",
                     "PLShortcutBar.h", "PLShortcutBar.m", "PLCustomButtons.h", "PLCustomButtons.m",
                     "PLGamepadLayout.h", "PLGamepadLayout.m", "PLGesturesGuide.h", "PLGesturesGuide.m",
                     "PLFileTransfer.h", "PLFileTransfer.m", "PrivacyInfo.xcprivacy"):
            shutil.copyfile(sources / name, checkout / "Limelight" / name)
        for asset in ("PLHostCover.imageset", "PLRailMark.imageset"):
            shutil.copytree(sources / asset, checkout / "Limelight/Images.xcassets" / asset)
        for ext in ("h", "m"):
            key = "PLAppleDeviceKey." + ext
            shutil.copyfile(sources.parents[1] / "packages/client-core/qt-access" / key, checkout / "Limelight" / key)
        rust_root = sources.parents[1] / "engines/rust"
        rust_staged = checkout / "PiuLinkRust"
        staged = rust_staged / "integration"
        shutil.copytree(rust_root / "integration", staged, ignore=shutil.ignore_patterns("target", "__pycache__", "*.pyc"))
        for sibling in ("apple-app", "client-core", "client-engine", "tunnel"):
            shutil.copytree(rust_root / sibling, rust_staged / sibling, ignore=shutil.ignore_patterns("target", "__pycache__", "*.pyc"))
        subprocess.run([sys.executable, staged / "portable/client.py", "ios",
                        checkout / "moonlight-common/moonlight-common-c/src"], check=True)
        xcode = checkout / "Moonlight.xcodeproj/project.pbxproj"
        lines = xcode.read_text().splitlines(keepends=True)
        # Mirror the iOS target membership of the existing update helper.
        lines = [entry for line in lines for entry in
                 ([line, line.replace("PLUpdate.m", "PLDeviceAccess.m").replace("504C55504454", "504C41434353"),
                   line.replace("PLUpdate.m", "PLAppleDeviceKey.m").replace("504C55504454", "504C41504B59"),
                   line.replace("PLUpdate.m", "PLKeyMappings.m").replace("504C55504454", "504C4B45594D"),
                   line.replace("PLUpdate.m", "PLMobileBridge.m").replace("504C55504454", "504C4D4F424C"),
                   line.replace("PLUpdate.m", "PLStreamEngine.m").replace("504C55504454", "504C5354524D"),
                   line.replace("PLUpdate.m", "PLHostDevices.m").replace("504C55504454", "504C48444556"),
                   line.replace("PLUpdate.m", "PLInviteScanner.m").replace("504C55504454", "504C51525343"),
                   line.replace("PLUpdate.m", "PLRightDock.m").replace("504C55504454", "504C5244434B"),
                   line.replace("PLUpdate.m", "PLVirtualWasd.m").replace("504C55504454", "504C56574153"),
                   line.replace("PLUpdate.m", "PLShortcutBar.m").replace("504C55504454", "504C53484252"),
                   line.replace("PLUpdate.m", "PLCustomButtons.m").replace("504C55504454", "504C4342544E"),
                   line.replace("PLUpdate.m", "PLGamepadLayout.m").replace("504C55504454", "504C47504C59"),
                   line.replace("PLUpdate.m", "PLGesturesGuide.m").replace("504C55504454", "504C47535447"),
                   line.replace("PLUpdate.m", "PLFileTransfer.m").replace("504C55504454", "504C4654524E")]
                  if "PLUpdate.m" in line else [line])]
        # Set the iOS build number in the editable project as well as CI.
        project_text = "".join(lines)
        import re
        project_text, count = re.subn(
            r"(CURRENT_PROJECT_VERSION = )1(;(?:(?![{}]).)*?MARKETING_VERSION = 0\.1\.6;)",
            r"\g<1>128\2", project_text, flags=re.DOTALL)
        if count != 2:
            raise ValueError("Unexpected iOS build version settings")
        project_text = project_text.replace("MARKETING_VERSION = 0.1.6;", "MARKETING_VERSION = 0.1.27;")
        # Xcode's recommended deployment target changes across SDKs. Keep the iOS
        # app target in sync with the Rust library and documented minimum.
        project_text, count = re.subn(
            r'IPHONEOS_DEPLOYMENT_TARGET = "\$\(RECOMMENDED_IPHONEOS_DEPLOYMENT_TARGET\)";'
            r'(?=(?:(?![{}]).)*?PRODUCT_BUNDLE_IDENTIFIER = labs\.atipiu\.piulink\.ios;)',
            'IPHONEOS_DEPLOYMENT_TARGET = 15.0;', project_text, flags=re.DOTALL)
        if count != 2:
            raise ValueError("Unexpected iOS deployment target settings")
        project_text = project_text.replace("Mobile.xcframework", "PiuLinkCore.xcframework")
        if "PrivacyInfo.xcprivacy" not in project_text:
            project_text = project_text.replace(
                "/* Begin PBXBuildFile section */",
                "/* Begin PBXBuildFile section */\n\t\t504C50524956000000000001 /* PrivacyInfo.xcprivacy in Resources */ = {isa = PBXBuildFile; fileRef = 504C50524956000000000002 /* PrivacyInfo.xcprivacy */; };",
                1,
            )
            project_text = project_text.replace(
                "/* Begin PBXFileReference section */",
                "/* Begin PBXFileReference section */\n\t\t504C50524956000000000002 /* PrivacyInfo.xcprivacy */ = {isa = PBXFileReference; lastKnownFileType = text.xml; path = Limelight/PrivacyInfo.xcprivacy; sourceTree = SOURCE_ROOT; };",
                1,
            )
            resource_anchor = "FB290E7919B37D81004C83CF /* iPad.storyboard in Resources */,"
            if project_text.count(resource_anchor) != 1:
                raise ValueError("Unexpected iOS resources phase anchor for PrivacyInfo.xcprivacy")
            project_text = project_text.replace(
                resource_anchor,
                resource_anchor + "\n\t\t\t\t504C50524956000000000001 /* PrivacyInfo.xcprivacy in Resources */,",
                1,
            )
        if args.app_store:
            project_text, macro_count = re.subn(
                r'(PRODUCT_BUNDLE_IDENTIFIER = labs\.atipiu\.piulink\.ios;)',
                r'\1\n\t\t\t\tGCC_PREPROCESSOR_DEFINITIONS = (\n\t\t\t\t\t"$(inherited)",\n\t\t\t\t\t"PIULINK_APP_STORE=1",\n\t\t\t\t);',
                project_text,
            )
            if macro_count != 2:
                raise ValueError("Unexpected iOS target configurations for PIULINK_APP_STORE macro")
        if args.bundle_id:
            project_text, bid_count = re.subn(
                r'PRODUCT_BUNDLE_IDENTIFIER = labs\.atipiu\.piulink\.ios;',
                f'PRODUCT_BUNDLE_IDENTIFIER = {args.bundle_id};',
                project_text,
            )
            if bid_count != 2:
                raise ValueError("Unexpected iOS bundle identifier settings")
        if args.team_id:
            project_text, team_count = re.subn(
                r'DEVELOPMENT_TEAM = "";',
                f'DEVELOPMENT_TEAM = {args.team_id};',
                project_text,
            )
            if team_count < 2:
                raise ValueError("Unexpected iOS development team settings")
        xcode.write_text(project_text)
        # The GameStream static library is compiled by its own Xcode project.
        common_project = checkout / "moonlight-common/moonlight-common.xcodeproj/project.pbxproj"
        common_text = common_project.read_text()
        recommended_target = 'IPHONEOS_DEPLOYMENT_TARGET = "$(RECOMMENDED_IPHONEOS_DEPLOYMENT_TARGET)";'
        if common_text.count(recommended_target) != 2:
            raise ValueError("Unexpected Moonlight library iOS deployment target settings")
        common_project.write_text(common_text.replace(recommended_target, 'IPHONEOS_DEPLOYMENT_TARGET = 15.0;'))
        matte_cmd = [sys.executable, sources / "prepare-matte-web.py", checkout]
        if args.app_store:
            matte_cmd.append("--app-store")
        subprocess.run(matte_cmd, check=True)
        if args.app_store:
            settings_vc = checkout / "Limelight/ViewControllers/SettingsViewController.m"
            settings_text = settings_vc.read_text(encoding="utf-8")
            settings_text = settings_text.replace(
                "@[appearance, clientHeading, updates, diagnostics, guide,",
                "@[appearance, clientHeading, diagnostics, guide,",
            )
            settings_vc.write_text(settings_text, encoding="utf-8")
        stream_vc = checkout / "Limelight/ViewControllers/StreamFrameViewController.m"
        vc_text = stream_vc.read_text(encoding="utf-8")
        vc_text = vc_text.replace(
            'PLClientText(@"Physical display resolution", @"实体屏幕分辨率")',
            'PLClientText(@"Resolution", @"分辨率")',
        ).replace(
            'PLClientText(@"Video resolution", @"视频分辨率")',
            'PLClientText(@"Resolution", @"分辨率")',
        ).replace(
            '[NSString stringWithFormat:@"%@ × %@ · %ld Hz", current[@"width"], current[@"height"], (long)rate]',
            'rate > 0 ? [NSString stringWithFormat:@"%@ × %@ · %ld Hz", current[@"width"], current[@"height"], (long)rate] : [NSString stringWithFormat:@"%@ × %@", current[@"width"], current[@"height"]]',
        ).replace(
            '            if (self.applyVideoMode) {\n                [_streamMenuContent addArrangedSubview:[self streamVideoModePickerForFrameRates:NO]];',
            '            if (self.applyVideoMode) {\n                if (!physicalDisplay) [_streamMenuContent addArrangedSubview:[self streamVideoModePickerForFrameRates:NO]];',
        )
        stream_vc.write_bytes(vc_text.encode("utf-8"))
        apply_patch("live-session-video-mode")
        apply_patch("host-devices")
        apply_patch("apple-audit-fixes")
        apply_patch("stream-connecting-matte")
        apply_patch("plan1-landscape-screen-off")
        stream_vc = checkout / "Limelight/ViewControllers/StreamFrameViewController.m"
        vc_text = stream_vc.read_text(encoding="utf-8")
        if "PLRightDock.h" not in vc_text:
            imports = '#import "../PLRightDock.h"\n#import "../PLVirtualWasd.h"\n'
            if "PLStreamEngine.h" not in vc_text:
                imports += '#import "../PLStreamEngine.h"\n'
            vc_text = imports + vc_text
            ivar_anchor = "    UIButton *_streamMenuHandle;"
            if ivar_anchor not in vc_text:
                raise ValueError("Missing _streamMenuHandle ivar anchor for PLRightDockView")
            vc_text = vc_text.replace(
                ivar_anchor,
                ivar_anchor + """
    PLRightDockView *_rightDockView;
    PLVirtualWasdView *_virtualWasdView;
    UIView *_gameLookOverlay;
    UIPanGestureRecognizer *_gameLookPan;
    BOOL _gameLookActive;
    CGFloat _gameLookAccumX;
    CGFloat _gameLookAccumY;""",
                1,
            )
            install_anchor = "    [self.view addSubview:_streamMenuHandle];"
            if install_anchor not in vc_text:
                raise ValueError("Missing _streamMenuHandle subview anchor for PLRightDockView")
            vc_text = vc_text.replace(
                install_anchor,
                install_anchor + """

    _gameLookOverlay = [[UIView alloc] initWithFrame:self.view.bounds];
    _gameLookOverlay.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    _gameLookOverlay.backgroundColor = UIColor.clearColor;
    _gameLookOverlay.multipleTouchEnabled = YES;
    _gameLookOverlay.hidden = YES;
    _gameLookOverlay.accessibilityLabel = @"Game Look Area";
    _gameLookPan = [[UIPanGestureRecognizer alloc] initWithTarget:self action:@selector(handleGameLookPan:)];
    _gameLookPan.minimumNumberOfTouches = 1;
    _gameLookPan.maximumNumberOfTouches = 1;
    [_gameLookOverlay addGestureRecognizer:_gameLookPan];
    [self.view insertSubview:_gameLookOverlay belowSubview:_streamMenuHandle];

    _virtualWasdView = [[PLVirtualWasdView alloc] initWithFrame:self.view.bounds];
    _virtualWasdView.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    _virtualWasdView.hidden = YES;
    _virtualWasdView.onKeyEvent = ^(short vkCode, BOOL pressed) {
        PLSendKeyboardEvent((short)(0x8000 | (vkCode & 0xFF)), pressed ? KEY_ACTION_DOWN : KEY_ACTION_UP, 0);
    };
    __weak typeof(self) weakWasdSelf = self;
    _virtualWasdView.onEditFinished = ^{
        typeof(self) strongWasdSelf = weakWasdSelf;
        if (!strongWasdSelf) return;
        [strongWasdSelf->_rightDockView setAction:@"edit_wasd" active:NO];
        [strongWasdSelf->_rightDockView setAction:@"virtual_wasd" active:strongWasdSelf->_virtualWasdView.config.visible];
    };
    [self.view insertSubview:_virtualWasdView belowSubview:_streamMenuHandle];

    _rightDockView = [[PLRightDockView alloc] initWithFrame:CGRectZero];
    _rightDockView.hidden = YES;
    __weak typeof(self) weakDockSelf = self;
    _rightDockView.onAction = ^(PLRightDockItem *item) {
        [weakDockSelf executeRightDockItem:item];
    };
    _rightDockView.onEditRequested = ^{
        [weakDockSelf openRightDockEditor];
    };
    [self.view addSubview:_rightDockView];
    [_rightDockView setAction:@"virtual_wasd" active:_virtualWasdView.config.visible];""",
                1,
            )
            constraint_anchor = "        [_streamMenuHandle.heightAnchor constraintEqualToConstant:80],"
            if constraint_anchor not in vc_text:
                raise ValueError("Missing _streamMenuHandle constraint anchor for PLRightDockView")
            vc_text = vc_text.replace(
                constraint_anchor,
                constraint_anchor + """
        [_rightDockView.rightAnchor constraintEqualToAnchor:safe.rightAnchor constant:-4],
        [_rightDockView.centerYAnchor constraintEqualToAnchor:safe.centerYAnchor],""",
                1,
            )
            # Keep visibility synced with _streamMenuHandle
            vc_text = vc_text.replace(
                "    _streamMenuHandle.hidden = YES;\n",
                "    _streamMenuHandle.hidden = YES;\n    _rightDockView.hidden = YES;\n    _gameLookOverlay.hidden = YES;\n    [_virtualWasdView releaseAllKeys];\n    _virtualWasdView.hidden = YES;\n",
            )
            vc_text = vc_text.replace(
                "    _streamMenuHandle.hidden = !_streamMenuReady;",
                "    _streamMenuHandle.hidden = !_streamMenuReady;\n    _rightDockView.hidden = !_streamMenuReady;\n    _gameLookOverlay.hidden = !_streamMenuReady || !_gameLookActive;\n    _virtualWasdView.hidden = !_streamMenuReady || (!_virtualWasdView.config.visible && !_virtualWasdView.editing);",
            )
            vc_text = vc_text.replace(
                "        strongSelf->_streamMenuHandle.hidden = NO;",
                "        strongSelf->_streamMenuHandle.hidden = NO;\n        strongSelf->_rightDockView.hidden = NO;\n        strongSelf->_gameLookOverlay.hidden = !strongSelf->_gameLookActive;\n        strongSelf->_virtualWasdView.hidden = (!strongSelf->_virtualWasdView.config.visible && !strongSelf->_virtualWasdView.editing);",
            )
            vc_text = vc_text.replace(
                "[_streamView releaseAllStreamInput];",
                "[_streamView releaseAllStreamInput]; [_virtualWasdView releaseAllKeys];",
            )
            vc_text = vc_text.replace(
                "[self->_streamView releaseAllStreamInput];",
                "[self->_streamView releaseAllStreamInput]; [self->_virtualWasdView releaseAllKeys];",
            )
            helper_anchor = "- (void)openStreamMenu {"
            if helper_anchor not in vc_text:
                raise ValueError("Missing openStreamMenu anchor for PLRightDockView")
            dock_methods = """- (void)sendRightDockChordWithKeyCode:(short)vk modifiers:(char)mods {
    const struct { char mask; short vk; } modTable[4] = {
        { MODIFIER_CTRL,  0xA2 },
        { MODIFIER_SHIFT, 0xA0 },
        { MODIFIER_ALT,   0xA4 },
        { MODIFIER_META,  0x5B },
    };
    short keyWithPrefix = (short)(0x8000 | (vk & 0xFF));
    char activeMods = 0;
    for (int i = 0; i < 4; i++) {
        if (mods & modTable[i].mask) {
            activeMods |= modTable[i].mask;
            PLSendKeyboardEvent((short)(0x8000 | modTable[i].vk), KEY_ACTION_DOWN, activeMods);
        }
    }
    PLSendKeyboardEvent(keyWithPrefix, KEY_ACTION_DOWN, mods);
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(0.08 * NSEC_PER_SEC)), dispatch_get_main_queue(), ^{
        PLSendKeyboardEvent(keyWithPrefix, KEY_ACTION_UP, mods);
        char remainingMods = mods;
        const struct { char mask; short vk; } releaseTable[4] = {
            { MODIFIER_META,  0x5B },
            { MODIFIER_ALT,   0xA4 },
            { MODIFIER_SHIFT, 0xA0 },
            { MODIFIER_CTRL,  0xA2 },
        };
        for (int i = 0; i < 4; i++) {
            if (mods & releaseTable[i].mask) {
                remainingMods &= (char)~releaseTable[i].mask;
                PLSendKeyboardEvent((short)(0x8000 | releaseTable[i].vk), KEY_ACTION_UP, remainingMods);
            }
        }
    });
}

- (void)toggleGameLookMode {
    _gameLookActive = !_gameLookActive;
    _gameLookAccumX = 0;
    _gameLookAccumY = 0;
    _gameLookOverlay.hidden = !_streamMenuReady || !_gameLookActive;
    [_rightDockView setAction:@"game_look" active:_gameLookActive];
}

- (void)handleGameLookPan:(UIPanGestureRecognizer *)pan {
    if (!_gameLookActive) return;
    if (pan.state == UIGestureRecognizerStateBegan) {
        _gameLookAccumX = 0;
        _gameLookAccumY = 0;
        return;
    }
    if (pan.state == UIGestureRecognizerStateChanged) {
        CGPoint delta = [pan translationInView:_gameLookOverlay];
        [pan setTranslation:CGPointZero inView:_gameLookOverlay];
        const CGFloat sensitivity = 1.8;
        _gameLookAccumX += delta.x * sensitivity;
        _gameLookAccumY += delta.y * sensitivity;
        short wholeX = (short)MAX(-32767.0, MIN(32767.0, trunc(_gameLookAccumX)));
        short wholeY = (short)MAX(-32767.0, MIN(32767.0, trunc(_gameLookAccumY)));
        if (wholeX != 0 || wholeY != 0) {
            _gameLookAccumX -= wholeX;
            _gameLookAccumY -= wholeY;
            PLSendMouseMoveEvent(wholeX, wholeY);
        }
        return;
    }
    if (pan.state == UIGestureRecognizerStateEnded ||
        pan.state == UIGestureRecognizerStateCancelled ||
        pan.state == UIGestureRecognizerStateFailed) {
        _gameLookAccumX = 0;
        _gameLookAccumY = 0;
    }
}

- (void)toggleVirtualWasd {
    if (_virtualWasdView.editing) {
        [_virtualWasdView setEditing:NO animated:YES];
        [_rightDockView setAction:@"edit_wasd" active:NO];
    }
    BOOL nextVisible = !_virtualWasdView.config.visible;
    _virtualWasdView.config.visible = nextVisible;
    [_virtualWasdView.config save];
    if (!nextVisible) {
        [_virtualWasdView releaseAllKeys];
    }
    [_virtualWasdView applyConfig];
    _virtualWasdView.hidden = !_streamMenuReady || !nextVisible;
    [_rightDockView setAction:@"virtual_wasd" active:nextVisible];
}

- (void)toggleEditVirtualWasd {
    BOOL nextEditing = !_virtualWasdView.editing;
    if (nextEditing) {
        _virtualWasdView.hidden = NO;
    }
    [_virtualWasdView setEditing:nextEditing animated:YES];
    [_rightDockView setAction:@"edit_wasd" active:nextEditing];
    [_rightDockView setAction:@"virtual_wasd" active:_virtualWasdView.config.visible];
}

- (void)executeRightDockItem:(PLRightDockItem *)item {
    if (!item) return;
    if (item.type == PLRightDockItemTypeShortcut) {
        char mods = (char)((item.modifiers & 1 ? MODIFIER_SHIFT : 0) |
                           (item.modifiers & 2 ? MODIFIER_CTRL : 0) |
                           (item.modifiers & 4 ? MODIFIER_ALT : 0) |
                           (item.modifiers & 8 ? MODIFIER_META : 0));
        [self sendRightDockChordWithKeyCode:(short)item.keyCode modifiers:mods];
        return;
    }
    NSString *action = item.action;
    if ([action isEqualToString:@"keyboard"]) {
        [_streamView toggleStreamKeyboard];
    } else if ([action isEqualToString:@"show_desktop"]) {
        [self sendRightDockChordWithKeyCode:0x44 modifiers:MODIFIER_META];
    } else if ([action isEqualToString:@"screenshot"]) {
        [self sendRightDockChordWithKeyCode:0x53 modifiers:(char)(MODIFIER_META | MODIFIER_SHIFT)];
    } else if ([action isEqualToString:@"print_screen"]) {
        [self sendRightDockChordWithKeyCode:0x2C modifiers:0];
    } else if ([action isEqualToString:@"task_view"]) {
        [self sendRightDockChordWithKeyCode:0x09 modifiers:MODIFIER_META];
    } else if ([action isEqualToString:@"window_next"]) {
        [self sendRightDockChordWithKeyCode:0x09 modifiers:MODIFIER_ALT];
    } else if ([action isEqualToString:@"window_previous"]) {
        [self sendRightDockChordWithKeyCode:0x09 modifiers:(char)(MODIFIER_ALT | MODIFIER_SHIFT)];
    } else if ([action isEqualToString:@"close_window"]) {
        [self sendRightDockChordWithKeyCode:0x73 modifiers:MODIFIER_ALT];
    } else if ([action isEqualToString:@"task_manager"]) {
        [self sendRightDockChordWithKeyCode:0x1B modifiers:(char)(MODIFIER_CTRL | MODIFIER_SHIFT)];
    } else if ([action isEqualToString:@"stats"]) {
        UISwitch *toggle = [UISwitch new];
        toggle.on = (_statsUpdateTimer == nil);
        [self changeStreamMenuStats:toggle];
    } else if ([action isEqualToString:@"game_look"]) {
        [self toggleGameLookMode];
    } else if ([action isEqualToString:@"virtual_wasd"]) {
        [self toggleVirtualWasd];
    } else if ([action isEqualToString:@"edit_wasd"]) {
        [self toggleEditVirtualWasd];
    } else if ([action isEqualToString:@"menu"]) {
        [self openStreamMenu];
    }
}

- (void)openRightDockEditor {
    [_streamView releaseAllStreamInput];
    [_virtualWasdView releaseAllKeys];
    PLRightDockEditorViewController *editor = [[PLRightDockEditorViewController alloc] initWithStyle:UITableViewStyleInsetGrouped];
    __weak typeof(self) weakSelf = self;
    editor.onSaved = ^{
        typeof(self) strongSelf = weakSelf;
        if (!strongSelf) return;
        [strongSelf->_rightDockView reloadButtons];
        [strongSelf->_rightDockView setAction:@"game_look" active:strongSelf->_gameLookActive];
        [strongSelf->_rightDockView setAction:@"virtual_wasd" active:strongSelf->_virtualWasdView.config.visible];
        [strongSelf->_rightDockView setAction:@"edit_wasd" active:strongSelf->_virtualWasdView.editing];
    };
    UINavigationController *nav = [[UINavigationController alloc] initWithRootViewController:editor];
    [self presentViewController:nav animated:YES completion:nil];
}

"""
            vc_text = vc_text.replace(helper_anchor, dock_methods + helper_anchor, 1)
            stream_vc.write_bytes(vc_text.encode("utf-8"))
        apply_ios_parity_wiring(checkout)
        if not args.sources_only:
            if sys.platform != "darwin":
                parser.error("Building the iOS transport requires Xcode. Use --sources-only to inspect the sources.")
            subprocess.run([sys.executable, rust_root / "integration/portable/apple.py", "ios", Path(temp) / "apple-core"], check=True)
            shutil.copytree(Path(temp) / "apple-core/PiuLinkCore.xcframework", checkout / "PiuLinkCore.xcframework")
            transport = sources.parents[1] / "engines/rust/tunnel"
            shutil.copytree(transport / "licenses", checkout / "PiuLink-Transport-Licenses")
        shutil.copyfile(sources / "PiuLink.png", checkout / "Limelight/Images.xcassets/AppIcon.appiconset/PiuLink.png")
        shutil.move(str(checkout), str(dest))
    print(dest / "Moonlight.xcodeproj")


def apply_ios_parity_wiring(checkout: Path) -> None:
    """Wire Ticket #66 custom screen buttons, collapsible shortcut bar, gamepad layout editor,
    floating handle auto-dim/hide/orientation, trackpad 3-finger pan & direct-touch 2-finger scroll,
    gestures guide, and bidirectional file transfer into the prepared Xcode project."""
    # 1. MainFrameViewController.m: import PLFileTransfer & PLGesturesGuide for PLMatteWebActions.inc
    main_vc = checkout / "Limelight/ViewControllers/MainFrameViewController.m"
    if main_vc.is_file():
        m_text = main_vc.read_text(encoding="utf-8")
        if "PLFileTransfer.h" not in m_text:
            m_text = '#import "../PLFileTransfer.h"\n#import "../PLGesturesGuide.h"\n' + m_text
            main_vc.write_bytes(m_text.encode("utf-8"))

    # 2. SettingsViewController.m: add Gestures Guide entry
    settings_vc = checkout / "Limelight/ViewControllers/SettingsViewController.m"
    if settings_vc.is_file():
        s_text = settings_vc.read_text(encoding="utf-8")
        if "PLGesturesGuide.h" not in s_text:
            s_text = '#import "../PLGesturesGuide.h"\n' + s_text
            if "- (void)openGesturesGuide" not in s_text:
                s_text = s_text.replace(
                    "@end",
                    """- (void)openGesturesGuide {
    [PLGesturesGuideViewController presentFrom:self];
}

@end""",
                    1,
                )
            if "diagnostics, guide," in s_text:
                s_text = s_text.replace(
                    "diagnostics, guide,",
                    'diagnostics, guide, [self actionCardTitle:@"触控手势说明" detail:@"查看触控板、直接触控与自定义按键手势" action:@selector(openGesturesGuide)],',
                    1,
                )
            settings_vc.write_bytes(s_text.encode("utf-8"))

    # 3. StreamView.h & StreamView.m: zoom query, 3-finger pan, layout callback, guard 3-finger keyboard toggle
    sv_h = checkout / "Limelight/Input/StreamView.h"
    if sv_h.is_file():
        h_text = sv_h.read_text(encoding="utf-8")
        if "panStreamVideoBy:" not in h_text:
            h_text = h_text.replace(
                "- (void)zoomStreamVideoBy:(CGFloat)ratio around:(CGPoint)previousMidpoint to:(CGPoint)midpoint;",
                """- (void)zoomStreamVideoBy:(CGFloat)ratio around:(CGPoint)previousMidpoint to:(CGPoint)midpoint;
- (CGFloat)currentStreamTouchpadZoom;
- (void)panStreamVideoBy:(CGPoint)delta;
@property (nonatomic, copy, nullable) void (^onStreamViewLayout)(void);""",
                1,
            )
            sv_h.write_bytes(h_text.encode("utf-8"))

    sv_m = checkout / "Limelight/Input/StreamView.m"
    if sv_m.is_file():
        m_text = sv_m.read_text(encoding="utf-8")
        if "panStreamVideoBy:" not in m_text:
            m_text = m_text.replace(
                "- (void)layoutSubviews {",
                """- (CGFloat)currentStreamTouchpadZoom {
    return MAX(1.0, streamTouchpadZoom);
}

- (void)panStreamVideoBy:(CGPoint)delta {
    if ([self isUsingAbsoluteStreamTouch] || streamTouchpadZoom <= 1.01) return;
    streamTouchpadVideoOffset.x += delta.x;
    streamTouchpadVideoOffset.y += delta.y;
    [self setNeedsLayout];
}

- (void)layoutSubviews {""",
                1,
            )
            m_text = m_text.replace(
                "    [CATransaction commit];\n}",
                "    [CATransaction commit];\n    if (self.onStreamViewLayout) self.onStreamViewLayout();\n}",
                1,
            )
            # Prevent 3-finger tap keyboard toggle from misfiring when zoomed (used for 3-finger pan)
            m_text = m_text.replace(
                "        if ([[event allTouches] count] == 3) {\n            [self toggleStreamKeyboard];\n        }",
                "        if ([[event allTouches] count] == 3 && [self currentStreamTouchpadZoom] <= 1.01) {\n            [self toggleStreamKeyboard];\n        }",
                1,
            )
            sv_m.write_bytes(m_text.encode("utf-8"))

    # 4. RelativeTouchHandler.m: 3-finger pan when zoomed without misfiring keyboard toggle
    rth_m = checkout / "Limelight/Input/RelativeTouchHandler.m"
    if rth_m.is_file():
        r_text = rth_m.read_text(encoding="utf-8")
        if "threeFingerPanning" not in r_text:
            r_text = r_text.replace(
                "    BOOL pinchEnded;",
                "    BOOL pinchEnded;\n    BOOL threeFingerPanning;\n    CGPoint threeFingerCenter;",
                1,
            )
            r_text = r_text.replace(
                "    peakTouchCount = [[event allTouches] count];",
                """    peakTouchCount = [[event allTouches] count];
#if !TARGET_OS_TV
    if (peakTouchCount == 3 && [(StreamView *)view currentStreamTouchpadZoom] > 1.01) {
        NSArray<UITouch *> *all = [[event allTouches] allObjects];
        CGFloat sx = 0, sy = 0;
        for (UITouch *t in all) {
            CGPoint pt = [t locationInView:view];
            sx += pt.x; sy += pt.y;
        }
        threeFingerCenter = CGPointMake(sx / 3.0, sy / 3.0);
        threeFingerPanning = YES;
        touchMoved = YES;
        [dragTimer invalidate];
        dragTimer = nil;
        return;
    }
#endif""",
                1,
            )
            r_text = r_text.replace(
                "    if ([[event allTouches] count] == 1) {",
                """#if !TARGET_OS_TV
    if (threeFingerPanning) {
        if ([[event allTouches] count] == 3) {
            NSArray<UITouch *> *all = [[event allTouches] allObjects];
            CGFloat sx = 0, sy = 0;
            for (UITouch *t in all) {
                CGPoint pt = [t locationInView:view];
                sx += pt.x; sy += pt.y;
            }
            CGPoint nextCenter = CGPointMake(sx / 3.0, sy / 3.0);
            [(StreamView *)view panStreamVideoBy:CGPointMake(nextCenter.x - threeFingerCenter.x, nextCenter.y - threeFingerCenter.y)];
            threeFingerCenter = nextCenter;
        }
        return;
    }
#endif
    if ([[event allTouches] count] == 1) {""",
                1,
            )
            r_text = r_text.replace(
                "    twoFingerGesture = PLTouchpadGesturePending;",
                "    twoFingerGesture = PLTouchpadGesturePending;\n    threeFingerPanning = NO;",
                1,
            )
            r_text = r_text.replace(
                "    if (suppressPinchedTouches) {",
                """    if (threeFingerPanning) {
        NSUInteger rem = 0;
        for (UITouch *touch in event.allTouches) {
            if (touch.phase != UITouchPhaseEnded && touch.phase != UITouchPhaseCancelled) rem++;
        }
        if (!rem) threeFingerPanning = NO;
        return;
    }
    if (suppressPinchedTouches) {""",
                1,
            )
            rth_m.write_bytes(r_text.encode("utf-8"))

    # 5. AbsoluteTouchHandler.m: 2-finger scroll when unzoomed (zoomScale <= 1.01)
    ath_m = checkout / "Limelight/Input/AbsoluteTouchHandler.m"
    if ath_m.is_file():
        a_text = ath_m.read_text(encoding="utf-8")
        if "twoFingerScrolling" not in a_text:
            a_text = a_text.replace(
                "    UITouch* lastTouchDown;",
                "    UITouch* lastTouchDown;\n    BOOL twoFingerScrolling;\n    CGPoint twoFingerScrollLocation;",
                1,
            )
            a_text = a_text.replace(
                "    // Ignore touch down events with more than one finger\n    if ([[event allTouches] count] > 1) {\n        [self cancelStreamTouch];\n        return;\n    }",
                """    // Support 2-finger scroll in direct-touch mode when unzoomed (zoomScale <= 1.01)
    if ([[event allTouches] count] == 2 && [(StreamView *)view currentStreamTouchpadZoom] <= 1.01) {
        [self cancelStreamTouch];
        NSArray<UITouch *> *all = [[event allTouches] allObjects];
        CGPoint p0 = [all[0] locationInView:view];
        CGPoint p1 = [all[1] locationInView:view];
        twoFingerScrollLocation = CGPointMake((p0.x + p1.x) * 0.5, (p0.y + p1.y) * 0.5);
        twoFingerScrolling = YES;
        return;
    }
    if ([[event allTouches] count] > 1) {
        [self cancelStreamTouch];
        return;
    }""",
                1,
            )
            a_text = a_text.replace(
                "    // Ignore touch move events with more than one finger\n    if ([[event allTouches] count] > 1) {\n        [self cancelStreamTouch];\n        return;\n    }",
                """    if (twoFingerScrolling && [[event allTouches] count] == 2) {
        NSArray<UITouch *> *all = [[event allTouches] allObjects];
        CGPoint p0 = [all[0] locationInView:view];
        CGPoint p1 = [all[1] locationInView:view];
        CGPoint avg = CGPointMake((p0.x + p1.x) * 0.5, (p0.y + p1.y) * 0.5);
        if (avg.y != twoFingerScrollLocation.y) {
            LiSendHighResScrollEvent((short)((avg.y - twoFingerScrollLocation.y) * 10.0));
        }
        twoFingerScrollLocation = avg;
        return;
    }
    if ([[event allTouches] count] > 1) {
        [self cancelStreamTouch];
        return;
    }""",
                1,
            )
            a_text = a_text.replace(
                "- (void)cancelStreamTouch {",
                "- (void)cancelStreamTouch {\n    twoFingerScrolling = NO;",
                1,
            )
            ath_m.write_bytes(a_text.encode("utf-8"))

    # 6. StreamFrameViewController.m: Shortcut bar, Custom buttons, Gamepad layout,
    #    Floating auto-dim/hide/orientation, Stream Menu tabs & File Transfer.
    stream_vc = checkout / "Limelight/ViewControllers/StreamFrameViewController.m"
    if not stream_vc.is_file():
        return
    vc_text = stream_vc.read_text(encoding="utf-8")
    if "PLShortcutBar.h" in vc_text:
        return

    vc_text = (
        '#import "../PLShortcutBar.h"\n'
        '#import "../PLCustomButtons.h"\n'
        '#import "../PLGamepadLayout.h"\n'
        '#import "../PLGesturesGuide.h"\n'
        '#import "../PLFileTransfer.h"\n'
        + vc_text
    )

    vc_text = vc_text.replace(
        "    PLVirtualWasdView *_virtualWasdView;",
        """    PLVirtualWasdView *_virtualWasdView;
    PLShortcutBarView *_shortcutBarView;
    PLCustomButtonsOverlayView *_customButtonsView;
    PLGamepadLayoutOverlayView *_gamepadLayoutOverlay;
    NSTimer *_floatingDimTimer;
    BOOL _floatingAutoDim;
    BOOL _hideLeftHandle;
    BOOL _hideRightDock;
    NSInteger _orientationPreference;
    BOOL _plKeyboardCaretZoomActive;
    NSUInteger _plKeyboardCaretGeneration;
    id<NSObject> _plKeyboardShowObserver;
    id<NSObject> _plKeyboardHideObserver;""",
        1,
    )

    vc_text = vc_text.replace(
        '    [_rightDockView setAction:@"virtual_wasd" active:_virtualWasdView.config.visible];',
        """    [_rightDockView setAction:@"virtual_wasd" active:_virtualWasdView.config.visible];

    NSUserDefaults *plDefaults = NSUserDefaults.standardUserDefaults;
    _floatingAutoDim = [plDefaults objectForKey:@"PiuLink.FloatingAutoDim"] == nil ? YES : [plDefaults boolForKey:@"PiuLink.FloatingAutoDim"];
    _hideLeftHandle = [plDefaults boolForKey:@"PiuLink.HideLeftHandle"];
    _hideRightDock = [plDefaults boolForKey:@"PiuLink.HideRightDock"];
    _orientationPreference = [plDefaults integerForKey:@"PiuLink.StreamOrientation"];

    _gamepadLayoutOverlay = [[PLGamepadLayoutOverlayView alloc] initWithFrame:self.view.bounds];
    _gamepadLayoutOverlay.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    _gamepadLayoutOverlay.targetStreamView = _streamView;
    _gamepadLayoutOverlay.hidden = YES;
    [self.view insertSubview:_gamepadLayoutOverlay belowSubview:_streamMenuHandle];

    _customButtonsView = [[PLCustomButtonsOverlayView alloc] initWithFrame:self.view.bounds];
    _customButtonsView.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    _customButtonsView.presenter = self;
    _customButtonsView.hidden = YES;
    _customButtonsView.onKeyEvent = ^(short vkCode, char mods, BOOL pressed) {
        PLSendKeyboardEvent((short)(0x8000 | (vkCode & 0xFF)), pressed ? KEY_ACTION_DOWN : KEY_ACTION_UP, mods);
    };
    __weak typeof(self) weakCbSelf = self;
    _customButtonsView.onChordTap = ^(short vkCode, char mods) {
        [weakCbSelf sendRightDockChordWithKeyCode:vkCode modifiers:mods];
    };
    [self.view insertSubview:_customButtonsView belowSubview:_streamMenuHandle];

    _shortcutBarView = [[PLShortcutBarView alloc] initWithFrame:self.view.bounds];
    _shortcutBarView.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    _shortcutBarView.presenter = self;
    _shortcutBarView.hidden = YES;
    __weak typeof(self) weakSbSelf = self;
    _shortcutBarView.onSendChord = ^(short vkCode, char mods) {
        [weakSbSelf sendRightDockChordWithKeyCode:vkCode modifiers:mods];
    };
    _shortcutBarView.onLayoutChanged = ^{
        typeof(self) strongSb = weakSbSelf;
        if (!strongSb) return;
        strongSb->_gamepadLayoutOverlay.bottomReservedHeight = strongSb->_shortcutBarView.occupiedBottomHeight;
    };
    [self.view insertSubview:_shortcutBarView belowSubview:_streamMenuHandle];

    __weak typeof(self) weakLayoutSelf = self;
    _streamView.onStreamViewLayout = ^{
        typeof(self) strongL = weakLayoutSelf;
        if (!strongL) return;
        strongL->_gamepadLayoutOverlay.bottomReservedHeight = strongL->_shortcutBarView.occupiedBottomHeight;
        [strongL->_gamepadLayoutOverlay reapplyLayout];
    };
    [self plInstallKeyboardCaretObservers];""",
        1,
    )

    keyboard_caret_methods = """- (void)plInstallKeyboardCaretObservers {
    if (_plKeyboardShowObserver || _plKeyboardHideObserver) return;
    __weak typeof(self) weakSelf = self;
    NSNotificationCenter *nc = NSNotificationCenter.defaultCenter;
    _plKeyboardShowObserver = [nc addObserverForName:UIKeyboardWillShowNotification object:nil queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *note) {
        [weakSelf plHandleKeyboardWillShow:note];
    }];
    _plKeyboardHideObserver = [nc addObserverForName:UIKeyboardWillHideNotification object:nil queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *note) {
        [weakSelf plHandleKeyboardWillHide:note];
    }];
}

- (void)plApplyStreamCaretTransformForKeyboardHeight:(CGFloat)keyboardHeight duration:(NSTimeInterval)duration hasCaret:(BOOL)hasCaret caret:(CGPoint)caret {
    CGRect bounds = self.view.bounds;
    if (bounds.size.width <= 0 || bounds.size.height <= 0 || keyboardHeight <= 0) return;
    CGFloat visibleHeight = MAX(1.0, bounds.size.height - keyboardHeight);
    CGFloat scale = hasCaret ? 1.35 : 1.0;
    CGFloat focusX = hasCaret ? caret.x : 0.5;
    CGFloat focusY = hasCaret ? caret.y : 0.65;
    CGFloat targetCenterX = bounds.size.width * 0.5;
    CGFloat targetCenterY = visibleHeight * 0.5;
    CGFloat dx = targetCenterX - (bounds.size.width * focusX - bounds.size.width * 0.5) * scale - bounds.size.width * 0.5;
    CGFloat dy = targetCenterY - (bounds.size.height * focusY - bounds.size.height * 0.5) * scale - bounds.size.height * 0.5;
    CGFloat maxDx = MAX(0.0, (bounds.size.width * scale - bounds.size.width) * 0.5);
    CGFloat maxUpShift = MAX(keyboardHeight, (bounds.size.height * scale - visibleHeight) * 0.5);
    dx = MAX(-maxDx, MIN(maxDx, dx));
    dy = MAX(-maxUpShift, MIN(0.0, dy));
    CGAffineTransform transform = CGAffineTransformConcat(
        CGAffineTransformMakeScale(scale, scale),
        CGAffineTransformMakeTranslation(dx, dy)
    );
    _plKeyboardCaretZoomActive = YES;
    [UIView animateWithDuration:MAX(0.18, duration) delay:0 options:UIViewAnimationOptionBeginFromCurrentState | UIViewAnimationOptionCurveEaseOut animations:^{
        self->_streamView.transform = transform;
    } completion:nil];
}

- (void)plHandleKeyboardWillShow:(NSNotification *)note {
    CGRect endFrame = [note.userInfo[UIKeyboardFrameEndUserInfoKey] CGRectValue];
    CGRect localFrame = [self.view convertRect:endFrame fromView:nil];
    CGFloat keyboardHeight = MAX(0.0, CGRectGetMaxY(self.view.bounds) - CGRectGetMinY(localFrame));
    NSTimeInterval duration = [note.userInfo[UIKeyboardAnimationDurationUserInfoKey] doubleValue];
    if (keyboardHeight <= 0 || !_streamView) return;
    NSUInteger gen = ++_plKeyboardCaretGeneration;
    [self plApplyStreamCaretTransformForKeyboardHeight:keyboardHeight duration:duration hasCaret:NO caret:CGPointZero];
    if (!_streamMan.sessionMicrophone) return;
    __weak typeof(self) weakSelf = self;
    [_streamMan.sessionMicrophone queryViewportCaret:^(BOOL hasCaret, CGPoint normalizedCaret) {
        typeof(self) strongSelf = weakSelf;
        if (!strongSelf || strongSelf->_plKeyboardCaretGeneration != gen || !strongSelf->_plKeyboardCaretZoomActive) return;
        if (hasCaret) {
            [strongSelf plApplyStreamCaretTransformForKeyboardHeight:keyboardHeight duration:0.2 hasCaret:YES caret:normalizedCaret];
        }
    }];
}

- (void)plHandleKeyboardWillHide:(NSNotification *)note {
    _plKeyboardCaretGeneration++;
    if (!_plKeyboardCaretZoomActive) return;
    _plKeyboardCaretZoomActive = NO;
    NSTimeInterval duration = [note.userInfo[UIKeyboardAnimationDurationUserInfoKey] doubleValue];
    [UIView animateWithDuration:MAX(0.18, duration) delay:0 options:UIViewAnimationOptionBeginFromCurrentState | UIViewAnimationOptionCurveEaseOut animations:^{
        self->_streamView.transform = CGAffineTransformIdentity;
    } completion:nil];
}

"""
    vc_text = vc_text.replace("- (void)openStreamMenu {", keyboard_caret_methods + "- (void)openStreamMenu {", 1)

    # Sync visibility & idle auto-dim
    vc_text = vc_text.replace(
        "    [_virtualWasdView releaseAllKeys];\n    _virtualWasdView.hidden = YES;",
        """    [_virtualWasdView releaseAllKeys];
    _virtualWasdView.hidden = YES;
    [_customButtonsView releaseAllKeys];
    _customButtonsView.hidden = YES;
    [_shortcutBarView releaseStickyModifiers];
    _shortcutBarView.hidden = YES;
    _gamepadLayoutOverlay.hidden = YES;""",
    )
    vc_text = vc_text.replace(
        "    _virtualWasdView.hidden = !_streamMenuReady || (!_virtualWasdView.config.visible && !_virtualWasdView.editing);",
        """    _virtualWasdView.hidden = !_streamMenuReady || (!_virtualWasdView.config.visible && !_virtualWasdView.editing);
    _customButtonsView.hidden = !_streamMenuReady;
    _shortcutBarView.hidden = !_streamMenuReady;
    _gamepadLayoutOverlay.hidden = !_streamMenuReady;
    [self applyFloatingHandleVisibilityAndDim];""",
    )
    vc_text = vc_text.replace(
        "        strongSelf->_virtualWasdView.hidden = (!strongSelf->_virtualWasdView.config.visible && !strongSelf->_virtualWasdView.editing);",
        """        strongSelf->_virtualWasdView.hidden = (!strongSelf->_virtualWasdView.config.visible && !strongSelf->_virtualWasdView.editing);
        strongSelf->_customButtonsView.hidden = NO;
        strongSelf->_shortcutBarView.hidden = NO;
        strongSelf->_gamepadLayoutOverlay.hidden = NO;
        strongSelf->_gamepadLayoutOverlay.bottomReservedHeight = strongSelf->_shortcutBarView.occupiedBottomHeight;
        [strongSelf->_gamepadLayoutOverlay reapplyLayout];
        [strongSelf applyFloatingHandleVisibilityAndDim];""",
    )
    vc_text = vc_text.replace(
        "[_virtualWasdView releaseAllKeys];",
        "[_virtualWasdView releaseAllKeys]; [_customButtonsView releaseAllKeys]; [_shortcutBarView releaseStickyModifiers];",
    )

    # Inject Stream Menu「画面」(case 0) toggles: auto-dim, hide handles, orientation switcher
    vc_text = vc_text.replace(
        '            [self addStreamMenuToggle:PLClientText(@"Privacy screen (hide host)", @"隐私屏（隐藏被控端）")\n                           identifier:@"piulink.stream.host-screen-off" value:_hostScreenOff action:@selector(changeHostScreenOff:)];',
        """            [self addStreamMenuToggle:PLClientText(@"Privacy screen (hide host)", @"隐私屏（隐藏被控端）")
                           identifier:@"piulink.stream.host-screen-off" value:_hostScreenOff action:@selector(changeHostScreenOff:)];
            [self addStreamMenuToggle:@"悬浮按钮闲置半透明"
                           identifier:@"piulink.stream.floating-auto-dim" value:_floatingAutoDim action:@selector(changeFloatingAutoDim:)];
            [self addStreamMenuToggle:@"隐藏左侧悬浮球"
                           identifier:@"piulink.stream.hide-left-handle" value:_hideLeftHandle action:@selector(changeHideLeftHandle:)];
            [self addStreamMenuToggle:@"隐藏右侧键盘悬浮条"
                           identifier:@"piulink.stream.hide-right-dock" value:_hideRightDock action:@selector(changeHideRightDock:)];
            [_streamMenuContent addArrangedSubview:[self streamMenuLabel:@"屏幕方向"]];
            UISegmentedControl *orient = [self streamMenuChoices:@[@"自动旋转", @"横屏", @"竖屏"]
                selection:_orientationPreference identifier:@"piulink.stream.orientation"
                action:@selector(changeStreamOrientation:)];
            [_streamMenuContent addArrangedSubview:orient];""",
        1,
    )

    # Inject Stream Menu「输入」(case 1) buttons: custom screen buttons, edit/reset gamepad, gestures guide
    vc_text = vc_text.replace(
        '            UIButton *keyboard = [self streamMenuButton:PLClientText(@"System keyboard", @"系统键盘") symbol:@"keyboard"\n                                                action:@selector(showKeyboardFromStreamMenu)];',
        """            UIButton *customBtns = [self streamMenuButton:@"自定义屏幕按键（添加 / 编辑）" symbol:@"square.grid.2x2"
                                                action:@selector(openCustomButtonsEditorFromMenu)];
            customBtns.accessibilityIdentifier = @"piulink.stream.custom-buttons";
            [leftCol addArrangedSubview:customBtns];
            UIButton *editGp = [self streamMenuButton:@"编辑手柄位置" symbol:@"gamecontroller"
                                                action:@selector(editGamepadLayoutFromMenu)];
            editGp.accessibilityIdentifier = @"piulink.stream.edit-gamepad";
            [leftCol addArrangedSubview:editGp];
            UIButton *resetGp = [self streamMenuButton:@"重置手柄位置" symbol:@"arrow.counterclockwise"
                                                action:@selector(resetGamepadLayoutFromMenu)];
            resetGp.accessibilityIdentifier = @"piulink.stream.reset-gamepad";
            [leftCol addArrangedSubview:resetGp];
            UIButton *gestures = [self streamMenuButton:@"触控手势说明" symbol:@"hand.draw"
                                                action:@selector(openGesturesGuideFromMenu)];
            gestures.accessibilityIdentifier = @"piulink.stream.gestures-guide";
            [leftCol addArrangedSubview:gestures];
            UIButton *keyboard = [self streamMenuButton:PLClientText(@"System keyboard", @"系统键盘") symbol:@"keyboard"
                                                action:@selector(showKeyboardFromStreamMenu)];""",
        1,
    )

    # Inject Stream Menu「会话」(case 3) button: bidirectional file transfer without disconnecting
    vc_text = vc_text.replace(
        '        case 3: {\n            NSString *name = self.streamConfig.appName;',
        """        case 3: {
            UIButton *transferBtn = [self streamMenuButton:@"文件传输（上传 / 从电脑下载）" symbol:@"arrow.up.arrow.down.circle"
                                                   action:@selector(openFileTransferFromStreamMenu)];
            transferBtn.accessibilityIdentifier = @"piulink.stream.file-transfer";
            [_streamMenuContent addArrangedSubview:transferBtn];
            NSString *name = self.streamConfig.appName;""",
        1,
    )

    parity_methods = """- (void)applyFloatingHandleVisibilityAndDim {
    if (!_streamMenuReady || _streamMenuOpen) return;
    _streamMenuHandle.hidden = _hideLeftHandle;
    _rightDockView.hidden = _hideRightDock;
    [self wakeFloatingHandles];
}

- (void)wakeFloatingHandles {
    [_floatingDimTimer invalidate];
    _floatingDimTimer = nil;
    [UIView animateWithDuration:0.18 animations:^{
        self->_streamMenuHandle.alpha = 1.0;
        self->_rightDockView.alpha = 1.0;
    }];
    if (_floatingAutoDim && _streamMenuReady && !_streamMenuOpen) {
        __weak typeof(self) weakSelf = self;
        _floatingDimTimer = [NSTimer scheduledTimerWithTimeInterval:4.0 repeats:NO block:^(__unused NSTimer *t) {
            typeof(self) strongSelf = weakSelf;
            if (!strongSelf || !strongSelf->_floatingAutoDim || strongSelf->_streamMenuOpen) return;
            [UIView animateWithDuration:0.35 animations:^{
                strongSelf->_streamMenuHandle.alpha = 0.35;
                strongSelf->_rightDockView.alpha = 0.35;
            }];
        }];
    }
}

- (void)changeFloatingAutoDim:(UISwitch *)sender {
    _floatingAutoDim = sender.isOn;
    [NSUserDefaults.standardUserDefaults setBool:_floatingAutoDim forKey:@"PiuLink.FloatingAutoDim"];
    [self wakeFloatingHandles];
}

- (void)changeHideLeftHandle:(UISwitch *)sender {
    _hideLeftHandle = sender.isOn;
    [NSUserDefaults.standardUserDefaults setBool:_hideLeftHandle forKey:@"PiuLink.HideLeftHandle"];
    if (!_streamMenuOpen && _streamMenuReady) _streamMenuHandle.hidden = _hideLeftHandle;
}

- (void)changeHideRightDock:(UISwitch *)sender {
    _hideRightDock = sender.isOn;
    [NSUserDefaults.standardUserDefaults setBool:_hideRightDock forKey:@"PiuLink.HideRightDock"];
    if (!_streamMenuOpen && _streamMenuReady) _rightDockView.hidden = _hideRightDock;
}

- (void)changeStreamOrientation:(UISegmentedControl *)control {
    _orientationPreference = control.selectedSegmentIndex;
    [NSUserDefaults.standardUserDefaults setInteger:_orientationPreference forKey:@"PiuLink.StreamOrientation"];
    if (@available(iOS 16.0, *)) {
        [self setNeedsUpdateOfSupportedInterfaceOrientations];
        UIInterfaceOrientationMask mask = [self plPreferredOrientationMask];
        UIWindowScene *scene = self.view.window.windowScene;
        if (scene) {
            UIWindowSceneGeometryPreferencesIOS *prefs = [[UIWindowSceneGeometryPreferencesIOS alloc] initWithInterfaceOrientations:mask];
            [scene requestGeometryUpdateWithPreferences:prefs errorHandler:^(__unused NSError *err) {}];
        }
    }
}

- (UIInterfaceOrientationMask)plPreferredOrientationMask {
    if (_orientationPreference == 1) return UIInterfaceOrientationMaskLandscape;
    if (_orientationPreference == 2) return UIInterfaceOrientationMaskPortrait;
    return UIInterfaceOrientationMaskAll;
}

- (void)openCustomButtonsEditorFromMenu {
    [self closeStreamMenu];
    _customButtonsView.hidden = NO;
    [_customButtonsView setEditing:YES animated:YES];
}

- (void)editGamepadLayoutFromMenu {
    [self closeStreamMenu];
    _gamepadLayoutOverlay.hidden = NO;
    [_gamepadLayoutOverlay setEditing:YES animated:YES];
}

- (void)resetGamepadLayoutFromMenu {
    [_gamepadLayoutOverlay resetCurrentOrientationLayout];
}

- (void)openGesturesGuideFromMenu {
    [PLGesturesGuideViewController presentFrom:self];
}

- (void)openFileTransferFromStreamMenu {
    TemporaryHost *host = self.streamConfig.host;
    if (!host) return;
    [PLFileTransferViewController presentFrom:self host:host source:_streamMenuPanel tunnelPort:^uint16_t(NSString *uuid) {
        return [PiuLinkInvite fileTransferPortForHost:uuid];
    }];
}

"""
    vc_text = vc_text.replace("- (void)openStreamMenu {", parity_methods + "- (void)openStreamMenu {", 1)
    vc_text = vc_text.replace(
        "- (UIInterfaceOrientationMask)supportedInterfaceOrientations {\n",
        "- (UIInterfaceOrientationMask)supportedInterfaceOrientations {\n    if (_orientationPreference == 1) return UIInterfaceOrientationMaskLandscape;\n    if (_orientationPreference == 2) return UIInterfaceOrientationMaskPortrait;\n",
        1,
    )
    stream_vc.write_bytes(vc_text.encode("utf-8"))


if __name__ == "__main__":
    main()
