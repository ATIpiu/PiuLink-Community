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

        def git(*args):
            subprocess.run(["git", "-C", str(checkout), *args], check=True)

        cache_env = os.environ.get("PIULINK_IOS_UPSTREAM_CACHE", "").strip()
        default_cache = Path.home() / ".cache" / "piulink-ios-upstream" / REVISION
        cache_dir = Path(cache_env).expanduser() if cache_env else default_cache
        if cache_dir.is_dir() and (cache_dir / ".git").exists():
            shutil.copytree(cache_dir, checkout, symlinks=True)
            git("config", "core.autocrlf", "false")
            git("reset", "--hard", REVISION)
            git("clean", "-fdx")
            git("submodule", "foreach", "--recursive", "git reset --hard && git clean -fdx")
        else:
            subprocess.run(["git", "init", "-q", str(checkout)], check=True)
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
        info_data["UIFileSharingEnabled"] = True
        info_data["LSSupportsOpeningDocumentsInPlace"] = True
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
                     "PLStreamGesturesGuide.h", "PLStreamGesturesGuide.m",
                     "PLBottomShortcutBar.h", "PLBottomShortcutBar.m",
                     "PLStreamFileTransfer.h", "PLStreamFileTransfer.m",
                     "PLCustomButtons.h", "PLCustomButtons.m",
                     "PLGamepadLayout.h", "PLGamepadLayout.m",
                     "PLGyroMouseController.h", "PLGyroMouseController.m",
                     "PLGesturesGuide.h", "PLGesturesGuide.m",
                     "PLShortcutBar.h", "PLShortcutBar.m",
                     "PrivacyInfo.xcprivacy"):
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
                   line.replace("PLUpdate.m", "PLStreamGesturesGuide.m").replace("504C55504454", "504C47535447"),
                   line.replace("PLUpdate.m", "PLBottomShortcutBar.m").replace("504C55504454", "504C42534854"),
                   line.replace("PLUpdate.m", "PLStreamFileTransfer.m").replace("504C55504454", "504C4654524E"),
                   line.replace("PLUpdate.m", "PLCustomButtons.m").replace("504C55504454", "504C4342544E"),
                   line.replace("PLUpdate.m", "PLGamepadLayout.m").replace("504C55504454", "504C474D504C"),
                   line.replace("PLUpdate.m", "PLGyroMouseController.m").replace("504C55504454", "504C4759524F"),
                   line.replace("PLUpdate.m", "PLGesturesGuide.m").replace("504C55504454", "504C47455354"),
                   line.replace("PLUpdate.m", "PLShortcutBar.m").replace("504C55504454", "504C53484F52")]
                  if "PLUpdate.m" in line else [line])]
        # Set the iOS build number in the editable project as well as CI, derived from MARKETING_VERSION.
        project_text = "".join(lines)
        import re
        marketing_version = "0.8.7"
        ver_parts = [int(part) for part in marketing_version.split(".")]
        build_version = str(ver_parts[0] * 10000 + ver_parts[1] * 100 + ver_parts[2])
        project_text, count = re.subn(
            r"(CURRENT_PROJECT_VERSION = )1(;(?:(?![{}]).)*?MARKETING_VERSION = 0\.1\.6;)",
            rf"\g<1>{build_version}\2", project_text, flags=re.DOTALL)
        if count != 2:
            raise ValueError("Unexpected iOS build version settings")
        project_text = project_text.replace("MARKETING_VERSION = 0.1.6;", f"MARKETING_VERSION = {marketing_version};")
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
        settings_vc = checkout / "Limelight/ViewControllers/SettingsViewController.m"
        settings_text = settings_vc.read_text(encoding="utf-8")
        if args.app_store:
            settings_text = settings_text.replace(
                "@[appearance, clientHeading, updates, diagnostics, guide,",
                "@[appearance, clientHeading, diagnostics, guide,",
            )
        if "PLGyroMouseController.h" not in settings_text:
            settings_text = '#import "../PLGyroMouseController.h"\n' + settings_text
            input_page_anchor = "    UIStackView *inputPage = [[UIStackView alloc] initWithArrangedSubviews:@[touch, deviceHeading, devices]];"
            if input_page_anchor not in settings_text:
                raise ValueError("Missing inputPage anchor in SettingsViewController.m for PLGyroMouseController")
            gyro_settings_card = """    NSMutableArray<UIView *> *inputItems = [NSMutableArray arrayWithObjects:touch, nil];
    if ([PLGyroMouseController isGyroAvailable]) {
        UIStackView *gyroCard = PLSettingsCard(PLClientText(@"Gyro Mouse", @"陀螺仪控鼠"));
        UISwitch *gyroToggle = [UISwitch new];
        gyroToggle.on = [PLGyroMouseController savedEnabled];
        gyroToggle.accessibilityLabel = PLClientText(@"Gyro Mouse", @"陀螺仪控鼠");
        gyroToggle.accessibilityIdentifier = @"piulink.settings.gyroMouse";
        UILabel *gyroLabel = PLSettingsLabel(PLClientText(@"Control PC mouse with phone gyroscope", @"用手机陀螺仪控制电脑鼠标"), UIFontTextStyleSubheadline, PLClientInk());
        UIStackView *gyroToggleRow = [[UIStackView alloc] initWithArrangedSubviews:@[gyroLabel, gyroToggle]];
        gyroToggleRow.alignment = UIStackViewAlignmentCenter;
        gyroToggleRow.spacing = 8;
        [gyroLabel setContentHuggingPriority:UILayoutPriorityDefaultLow forAxis:UILayoutConstraintAxisHorizontal];
        [gyroToggle setContentCompressionResistancePriority:UILayoutPriorityRequired forAxis:UILayoutConstraintAxisHorizontal];
        [gyroCard addArrangedSubview:gyroToggleRow];

        double initialSens = [PLGyroMouseController savedSensitivity];
        UILabel *sensTitle = PLSettingsLabel(PLClientText(@"Sensitivity", @"灵敏度"), UIFontTextStyleSubheadline, PLClientInk());
        UILabel *sensValue = PLSettingsLabel([NSString stringWithFormat:@"%.1fx", initialSens], UIFontTextStyleSubheadline, PLClientAccent());
        sensValue.textAlignment = NSTextAlignmentRight;
        UIStackView *sensHeader = [[UIStackView alloc] initWithArrangedSubviews:@[sensTitle, sensValue]];
        sensHeader.alignment = UIStackViewAlignmentCenter;
        UISlider *sensSlider = [UISlider new];
        sensSlider.minimumValue = (float)PLGyroMouseSensitivityMin;
        sensSlider.maximumValue = (float)PLGyroMouseSensitivityMax;
        sensSlider.value = (float)initialSens;
        sensSlider.accessibilityIdentifier = @"piulink.settings.gyroSensitivity";
        __weak UILabel *weakSensValue = sensValue;
        [sensSlider addAction:[UIAction actionWithHandler:^(UIAction *action) {
            UISlider *slider = (UISlider *)action.sender;
            double rounded = round((double)slider.value * 10.0) / 10.0;
            [PLGyroMouseController setSavedSensitivity:rounded];
            weakSensValue.text = [NSString stringWithFormat:@"%.1fx", rounded];
        }] forControlEvents:UIControlEventValueChanged];

        UISwitch *invXToggle = [UISwitch new];
        invXToggle.on = [PLGyroMouseController savedInvertX];
        invXToggle.accessibilityIdentifier = @"piulink.settings.gyroInvertX";
        [invXToggle addAction:[UIAction actionWithHandler:^(UIAction *action) {
            [PLGyroMouseController setSavedInvertX:((UISwitch *)action.sender).on];
        }] forControlEvents:UIControlEventValueChanged];
        UILabel *invXLabel = PLSettingsLabel(PLClientText(@"Invert X axis", @"X 轴反转"), UIFontTextStyleSubheadline, PLClientInk());
        UIStackView *invXRow = [[UIStackView alloc] initWithArrangedSubviews:@[invXLabel, invXToggle]];
        invXRow.alignment = UIStackViewAlignmentCenter;
        invXRow.spacing = 8;

        UISwitch *invYToggle = [UISwitch new];
        invYToggle.on = [PLGyroMouseController savedInvertY];
        invYToggle.accessibilityIdentifier = @"piulink.settings.gyroInvertY";
        [invYToggle addAction:[UIAction actionWithHandler:^(UIAction *action) {
            [PLGyroMouseController setSavedInvertY:((UISwitch *)action.sender).on];
        }] forControlEvents:UIControlEventValueChanged];
        UILabel *invYLabel = PLSettingsLabel(PLClientText(@"Invert Y axis", @"Y 轴反转"), UIFontTextStyleSubheadline, PLClientInk());
        UIStackView *invYRow = [[UIStackView alloc] initWithArrangedSubviews:@[invYLabel, invYToggle]];
        invYRow.alignment = UIStackViewAlignmentCenter;
        invYRow.spacing = 8;

        UIStackView *gyroDetails = [[UIStackView alloc] initWithArrangedSubviews:@[sensHeader, sensSlider, invXRow, invYRow]];
        gyroDetails.axis = UILayoutConstraintAxisVertical;
        gyroDetails.spacing = 8;
        gyroDetails.hidden = !gyroToggle.on;
        [gyroCard addArrangedSubview:gyroDetails];

        __weak UIStackView *weakGyroDetails = gyroDetails;
        [gyroToggle addAction:[UIAction actionWithHandler:^(UIAction *action) {
            BOOL on = ((UISwitch *)action.sender).on;
            [PLGyroMouseController setSavedEnabled:on];
            weakGyroDetails.hidden = !on;
        }] forControlEvents:UIControlEventValueChanged];

        [inputItems addObject:gyroCard];
    }
    [inputItems addObjectsFromArray:@[deviceHeading, devices]];
    UIStackView *inputPage = [[UIStackView alloc] initWithArrangedSubviews:inputItems];"""
            settings_text = settings_text.replace(input_page_anchor, gyro_settings_card, 1)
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
        connection_m = checkout / "Limelight/Stream/Connection.m"
        conn_text = connection_m.read_text(encoding="utf-8")
        old_open_head = (
            "static int openAudioOutput(int rate, uint8_t channels, uint16_t samples) {\n"
            "    SDL_AudioSpec want, have;\n\n"
            '    SDL_SetHint(SDL_HINT_AUDIO_CATEGORY, "playback");'
        )
        new_open_head = (
            "static int openAudioOutput(int rate, uint8_t channels, uint16_t samples) {\n"
            "    SDL_AudioSpec want, have;\n\n"
            "    if (audioDevice != 0) {\n"
            "        SDL_CloseAudioDevice(audioDevice);\n"
            "        audioDevice = 0;\n"
            "    }\n\n"
            '    SDL_SetHint(SDL_HINT_AUDIO_CATEGORY, "playback");'
        )
        assert conn_text.count(old_open_head) == 1, "Expected openAudioOutput header anchor in Connection.m"
        conn_text = conn_text.replace(old_open_head, new_open_head, 1)
        old_open_call = (
            "    audioDevice = SDL_OpenAudioDevice(NULL, 0, &want, &have, 0);\n"
            "    if (audioDevice == 0) {\n"
            '        Log(LOG_E, @"Failed to open audio device: %s\\n", SDL_GetError());\n'
            "        ArCleanup();\n"
            "        return -1;\n"
            "    }"
        )
        new_open_call = (
            "    SDL_AudioDeviceID openedDevice = SDL_OpenAudioDevice(NULL, 0, &want, &have, 0);\n"
            "    if (openedDevice == 0) {\n"
            '        Log(LOG_E, @"Failed to open audio device: %s\\n", SDL_GetError());\n'
            "        ArCleanup();\n"
            "        return -1;\n"
            "    }\n"
            "    audioDevice = openedDevice;"
        )
        assert conn_text.count(old_open_call) == 1, "Expected SDL_OpenAudioDevice anchor in Connection.m"
        conn_text = conn_text.replace(old_open_call, new_open_call, 1)
        connection_m.write_text(conn_text, encoding="utf-8")
        apply_patch("stream-connecting-matte")
        apply_patch("plan1-landscape-screen-off")
        stream_vc = checkout / "Limelight/ViewControllers/StreamFrameViewController.m"
        vc_text = stream_vc.read_text(encoding="utf-8")
        if "PLRightDock.h" not in vc_text:
            imports = (
                '#import "../PLRightDock.h"\n'
                '#import "../PLVirtualWasd.h"\n'
                '#import "../PLStreamGesturesGuide.h"\n'
                '#import "../PLBottomShortcutBar.h"\n'
                '#import "../PLStreamFileTransfer.h"\n'
                '#import "../PLCustomButtons.h"\n'
                '#import "../PLGamepadLayout.h"\n'
                '#import "../PLGyroMouseController.h"\n'
            )
            if "PLStreamEngine.h" not in vc_text:
                imports += '#import "../PLStreamEngine.h"\n'
            imports += """
@interface PLGameLookGestureDelegate : NSObject <UIGestureRecognizerDelegate>
@property (nonatomic, weak) PLVirtualWasdView *virtualWasdView;
@property (nonatomic, weak) UIView *rightDockView;
@property (nonatomic, weak) UIView *bottomShortcutBar;
@property (nonatomic, weak) UIView *customButtonsView;
@end

@implementation PLGameLookGestureDelegate

- (BOOL)gestureRecognizer:(UIGestureRecognizer *)gestureRecognizer shouldReceiveTouch:(UITouch *)touch {
    PLVirtualWasdView *wasd = self.virtualWasdView;
    if (wasd && !wasd.hidden && wasd.alpha > 0.01) {
        if ([touch.view isDescendantOfView:wasd] ||
            [wasd containsTouchPoint:[touch locationInView:wasd]]) {
            return NO;
        }
    }
    UIView *dock = self.rightDockView;
    if (dock && !dock.hidden && [touch.view isDescendantOfView:dock]) {
        return NO;
    }
    UIView *bar = self.bottomShortcutBar;
    if (bar && !bar.hidden && [touch.view isDescendantOfView:bar]) {
        return NO;
    }
    UIView *customBtns = self.customButtonsView;
    if (customBtns && !customBtns.hidden &&
        [customBtns hitTest:[touch locationInView:customBtns] withEvent:nil] != nil) {
        return NO;
    }
    return YES;
}

- (BOOL)gestureRecognizer:(UIGestureRecognizer *)gestureRecognizer
    shouldRecognizeSimultaneouslyWithGestureRecognizer:(UIGestureRecognizer *)otherGestureRecognizer {
    return YES;
}

@end
"""
            vc_text = imports + vc_text
            ivar_anchor = "    UIButton *_streamMenuHandle;"
            if ivar_anchor not in vc_text:
                raise ValueError("Missing _streamMenuHandle ivar anchor for PLRightDockView")
            vc_text = vc_text.replace(
                ivar_anchor,
                ivar_anchor + """
    PLRightDockView *_rightDockView;
    PLBottomShortcutBarView *_bottomShortcutBar;
    NSTimer *_streamHandleDimTimer;
    NSLayoutConstraint *_leftHandleCenterYConstraint;
    NSLayoutConstraint *_rightDockCenterYConstraint;
    CGFloat _leftHandleDragStartOffset;
    CGFloat _rightDockDragStartOffset;
    PLVirtualWasdView *_virtualWasdView;
    PLCustomButtonsOverlayView *_customButtonsView;
    PLGamepadLayoutOverlayView *_gamepadLayoutView;
    PLGyroMouseController *_gyroMouseController;
    UILabel *_gyroSensitivityValueLabel;
    NSUInteger _rightDockChordGen;
    UIView *_gameLookOverlay;
    UIPanGestureRecognizer *_gameLookPan;
    PLGameLookGestureDelegate *_gameLookPanDelegate;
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
    UIPanGestureRecognizer *leftHandlePan = [[UIPanGestureRecognizer alloc] initWithTarget:self action:@selector(handleLeftHandlePan:)];
    [_streamMenuHandle addGestureRecognizer:leftHandlePan];

    _gameLookOverlay = [[UIView alloc] initWithFrame:self.view.bounds];
    _gameLookOverlay.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    _gameLookOverlay.backgroundColor = UIColor.clearColor;
    _gameLookOverlay.multipleTouchEnabled = YES;
    _gameLookOverlay.exclusiveTouch = NO;
    _gameLookOverlay.hidden = YES;
    _gameLookOverlay.accessibilityLabel = @"Game Look Area";
    _gameLookPan = [[UIPanGestureRecognizer alloc] initWithTarget:self action:@selector(handleGameLookPan:)];
    _gameLookPan.minimumNumberOfTouches = 1;
    _gameLookPan.maximumNumberOfTouches = 1;
    _gameLookPan.cancelsTouchesInView = YES;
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
    UIPanGestureRecognizer *rightDockPan = [[UIPanGestureRecognizer alloc] initWithTarget:self action:@selector(handleRightDockPan:)];
    [_rightDockView addGestureRecognizer:rightDockPan];
    [self.view addSubview:_rightDockView];
    _gyroMouseController = [[PLGyroMouseController alloc] init];
    [_rightDockView setAction:@"virtual_wasd" active:_virtualWasdView.config.visible];
    [_rightDockView setAction:@"gyro_mouse" active:([PLGyroMouseController isGyroAvailable] && [PLGyroMouseController savedEnabled])];

    _bottomShortcutBar = [[PLBottomShortcutBarView alloc] initWithFrame:CGRectZero];
    _bottomShortcutBar.hidden = YES;
    _bottomShortcutBar.presenter = self;
    _bottomShortcutBar.onSendChord = ^(short vk, char mods) {
        [weakDockSelf sendRightDockChordWithKeyCode:vk modifiers:mods];
    };
    [self.view addSubview:_bottomShortcutBar];

    _gamepadLayoutView = [[PLGamepadLayoutOverlayView alloc] initWithFrame:self.view.bounds];
    _gamepadLayoutView.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    _gamepadLayoutView.targetStreamView = _streamView;
    [self.view insertSubview:_gamepadLayoutView aboveSubview:_streamView];

    _customButtonsView = [[PLCustomButtonsOverlayView alloc] initWithFrame:self.view.bounds];
    _customButtonsView.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    _customButtonsView.presenter = self;
    _customButtonsView.hidden = YES;
    _customButtonsView.onKeyEvent = ^(short vk, char mods, BOOL pressed) {
        PLSendKeyboardEvent((short)(0x8000 | (vk & 0xFF)), pressed ? KEY_ACTION_DOWN : KEY_ACTION_UP, mods);
    };
    _customButtonsView.onChordTap = ^(short vk, char mods) {
        [weakDockSelf sendRightDockChordWithKeyCode:vk modifiers:mods];
    };
    _customButtonsView.onMouseMove = ^(short dx, short dy) {
        PLSendMouseMoveEvent(dx, dy);
    };
    _customButtonsView.onMouseButton = ^(int button, BOOL pressed) {
        PLSendMouseButtonEvent(pressed ? BUTTON_ACTION_PRESS : BUTTON_ACTION_RELEASE, button);
    };
    [self.view insertSubview:_customButtonsView belowSubview:_streamMenuHandle];

    _gameLookPanDelegate = [PLGameLookGestureDelegate new];
    _gameLookPanDelegate.virtualWasdView = _virtualWasdView;
    _gameLookPanDelegate.rightDockView = _rightDockView;
    _gameLookPanDelegate.bottomShortcutBar = _bottomShortcutBar;
    _gameLookPanDelegate.customButtonsView = _customButtonsView;
    _gameLookPan.delegate = _gameLookPanDelegate;""",
                1,
            )
            center_y_anchor = (
                "    [NSLayoutConstraint activateConstraints:@[\n"
                "        [_streamMenuHandle.leftAnchor constraintEqualToAnchor:safe.leftAnchor],\n"
                "        [_streamMenuHandle.centerYAnchor constraintEqualToAnchor:safe.centerYAnchor],"
            )
            if center_y_anchor not in vc_text:
                raise ValueError("Missing _streamMenuHandle centerY constraint anchor for vertical drag")
            vc_text = vc_text.replace(
                center_y_anchor,
                "    CGFloat savedLeftOffsetY = [NSUserDefaults.standardUserDefaults doubleForKey:@\"PiuLink.LeftHandleOffsetY\"];\n"
                "    CGFloat savedRightOffsetY = [NSUserDefaults.standardUserDefaults doubleForKey:@\"PiuLink.RightDockOffsetY\"];\n"
                "    _leftHandleCenterYConstraint = [_streamMenuHandle.centerYAnchor constraintEqualToAnchor:safe.centerYAnchor constant:savedLeftOffsetY];\n"
                "    _rightDockCenterYConstraint = [_rightDockView.centerYAnchor constraintEqualToAnchor:safe.centerYAnchor constant:savedRightOffsetY];\n"
                "    [NSLayoutConstraint activateConstraints:@[\n"
                "        [_streamMenuHandle.leftAnchor constraintEqualToAnchor:safe.leftAnchor],\n"
                "        _leftHandleCenterYConstraint,",
                1,
            )
            constraint_anchor = "        [_streamMenuHandle.heightAnchor constraintEqualToConstant:80],"
            if constraint_anchor not in vc_text:
                raise ValueError("Missing _streamMenuHandle constraint anchor for PLRightDockView")
            vc_text = vc_text.replace(
                constraint_anchor,
                constraint_anchor + """
        [_rightDockView.rightAnchor constraintEqualToAnchor:safe.rightAnchor constant:-4],
        _rightDockCenterYConstraint,
        [_bottomShortcutBar.centerXAnchor constraintEqualToAnchor:safe.centerXAnchor],
        [_bottomShortcutBar.bottomAnchor constraintEqualToAnchor:safe.bottomAnchor constant:-46],
        [_bottomShortcutBar.widthAnchor constraintLessThanOrEqualToAnchor:safe.widthAnchor constant:-24],""",
                1,
            )
            def replace_checked(text, old, new, label):
                if old not in text:
                    raise ValueError(f"Missing expected anchor in StreamFrameViewController.m: {label}")
                return text.replace(old, new)

            # Keep visibility synced with _streamMenuHandle
            vc_text = replace_checked(
                vc_text,
                "    _streamMenuHandle.hidden = YES;\n",
                "    _streamMenuHandle.hidden = YES;\n    [_streamHandleDimTimer invalidate];\n    _streamHandleDimTimer = nil;\n    _rightDockView.hidden = YES;\n    _bottomShortcutBar.hidden = YES;\n    _gameLookOverlay.hidden = YES;\n    [_gyroMouseController pause];\n    [_virtualWasdView releaseAllKeys];\n    _virtualWasdView.hidden = YES;\n    [_customButtonsView releaseAllKeys];\n    _customButtonsView.hidden = YES;\n    [self syncGamepadBottomReservedHeight];\n",
                "hide _streamMenuHandle",
            )
            vc_text = replace_checked(
                vc_text,
                "    _streamMenuHandle.hidden = !_streamMenuReady;",
                "    _streamMenuHandle.hidden = !_streamMenuReady || [self isLeftHandleHidden];\n    _rightDockView.hidden = !_streamMenuReady || ![self isRightDockVisible];\n    _bottomShortcutBar.hidden = !_streamMenuReady || ![self isStreamBottomBarEnabled];\n    _gameLookOverlay.hidden = !_streamMenuReady || !_gameLookActive;\n    _virtualWasdView.hidden = !_streamMenuReady || (!_virtualWasdView.config.visible && !_virtualWasdView.editing);\n    _customButtonsView.hidden = !_streamMenuReady || (!_customButtonsView.buttonsVisible && !_customButtonsView.editing);\n    [self syncGamepadBottomReservedHeight];\n    [self syncGyroMouseState];\n    if (_streamMenuReady) { [_gamepadLayoutView reapplyLayout]; [self wakeStreamHandleAndScheduleDim]; }",
                "sync _streamMenuHandle with _streamMenuReady",
            )
            vc_text = replace_checked(
                vc_text,
                "        strongSelf->_streamMenuHandle.hidden = NO;",
                "        strongSelf->_streamMenuHandle.hidden = [strongSelf isLeftHandleHidden];\n        strongSelf->_rightDockView.hidden = ![strongSelf isRightDockVisible];\n        strongSelf->_bottomShortcutBar.hidden = ![strongSelf isStreamBottomBarEnabled];\n        strongSelf->_gameLookOverlay.hidden = !strongSelf->_gameLookActive;\n        strongSelf->_virtualWasdView.hidden = (!strongSelf->_virtualWasdView.config.visible && !strongSelf->_virtualWasdView.editing);\n        strongSelf->_customButtonsView.hidden = (!strongSelf->_customButtonsView.buttonsVisible && !strongSelf->_customButtonsView.editing);\n        [strongSelf syncGamepadBottomReservedHeight];\n        [strongSelf syncGyroMouseState];\n        [strongSelf->_gamepadLayoutView reapplyLayout];\n        [strongSelf wakeStreamHandleAndScheduleDim];",
                "show strongSelf->_streamMenuHandle",
            )
            vc_text = replace_checked(
                vc_text,
                "[_streamView releaseAllStreamInput];",
                "++_rightDockChordGen; [_gyroMouseController pause]; [_streamView releaseAllStreamInput]; [_virtualWasdView releaseAllKeys]; [_customButtonsView releaseAllKeys];",
                "releaseAllStreamInput",
            )
            vc_text = replace_checked(
                vc_text,
                "[self->_streamView releaseAllStreamInput];",
                "++self->_rightDockChordGen; [self->_gyroMouseController pause]; [self->_streamView releaseAllStreamInput]; [self->_virtualWasdView releaseAllKeys]; [self->_customButtonsView releaseAllKeys];",
                "self->_streamView releaseAllStreamInput",
            )
            vc_text = replace_checked(
                vc_text,
                "    [_streamMan.sessionMicrophone stop];",
                "    [_gyroMouseController stop];\n    [_streamMan.sessionMicrophone stop];",
                "stop gyroMouseController on returnToMainFrame",
            )
            vc_text = replace_checked(
                vc_text,
                "    if (!_pictureInPicture.isPictureInPictureActive) [self restoreStreamKeyboardFocus];",
                "    if (!_pictureInPicture.isPictureInPictureActive) [self restoreStreamKeyboardFocus];\n    [self syncGyroMouseState];",
                "resume gyroMouseController on applicationDidBecomeActive",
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
    NSUInteger gen = ++_rightDockChordGen;
    __weak typeof(self) weakSelf = self;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(0.08 * NSEC_PER_SEC)), dispatch_get_main_queue(), ^{
        StreamFrameViewController *owner = weakSelf;
        if (!owner || owner->_rightDockChordGen != gen) return;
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

- (void)updateGyroMouseOrientation {
    if (!_gyroMouseController) return;
    UIInterfaceOrientation orientation = UIInterfaceOrientationUnknown;
    if (@available(iOS 13.0, *)) {
        orientation = self.view.window.windowScene.interfaceOrientation;
    }
    if (orientation == UIInterfaceOrientationUnknown) {
        orientation = CGRectGetWidth(self.view.bounds) >= CGRectGetHeight(self.view.bounds)
            ? UIInterfaceOrientationLandscapeRight
            : UIInterfaceOrientationPortrait;
    }
    [_gyroMouseController updateInterfaceOrientation:orientation];
}

- (void)syncGyroMouseState {
    if (!_gyroMouseController) return;
    BOOL available = [PLGyroMouseController isGyroAvailable];
    BOOL enabled = available && [PLGyroMouseController savedEnabled];
    [_gyroMouseController reloadSettingsFromDefaults];
    [self updateGyroMouseOrientation];
    if (enabled && _streamMenuReady && !_stopped && !_streamMenuOpen &&
        UIApplication.sharedApplication.applicationState == UIApplicationStateActive) {
        if (_gyroMouseController.isRunning) {
            [_gyroMouseController resume];
        } else {
            [_gyroMouseController start];
        }
    } else if (enabled && _streamMenuReady && !_stopped) {
        [_gyroMouseController pause];
    } else {
        [_gyroMouseController stop];
    }
    [_rightDockView setAction:@"gyro_mouse" active:enabled];
}

- (void)toggleGyroMouseFromDock {
    if (![PLGyroMouseController isGyroAvailable]) return;
    BOOL next = ![PLGyroMouseController savedEnabled];
    [PLGyroMouseController setSavedEnabled:next];
    [self syncGyroMouseState];
}

- (void)changeGyroMouseEnabled:(UISwitch *)sender {
    [PLGyroMouseController setSavedEnabled:sender.isOn];
    [self syncGyroMouseState];
    if (_streamMenuOpen && _streamMenuTab == 1) [self updateStreamMenuPage];
}

- (void)changeGyroMouseSensitivity:(UISlider *)sender {
    double rounded = round((double)sender.value * 10.0) / 10.0;
    [PLGyroMouseController setSavedSensitivity:rounded];
    _gyroMouseController.sensitivity = rounded;
    _gyroSensitivityValueLabel.text = [NSString stringWithFormat:@"%.1fx", rounded];
}

- (void)changeGyroMouseInvertX:(UISwitch *)sender {
    [PLGyroMouseController setSavedInvertX:sender.isOn];
    _gyroMouseController.invertX = sender.isOn;
}

- (void)changeGyroMouseInvertY:(UISwitch *)sender {
    [PLGyroMouseController setSavedInvertY:sender.isOn];
    _gyroMouseController.invertY = sender.isOn;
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
    [self wakeStreamHandleAndScheduleDim];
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
    } else if ([action isEqualToString:@"gyro_mouse"]) {
        [self toggleGyroMouseFromDock];
    } else if ([action isEqualToString:@"virtual_wasd"]) {
        [self toggleVirtualWasd];
    } else if ([action isEqualToString:@"edit_wasd"]) {
        [self toggleEditVirtualWasd];
    } else if ([action isEqualToString:@"file_transfer"]) {
        [self openStreamFileTransfer];
    } else if ([action isEqualToString:@"gestures"]) {
        [self openStreamGestureGuide];
    } else if ([action isEqualToString:@"menu"]) {
        [self openStreamMenu];
    }
}

- (BOOL)isStreamBottomBarEnabled {
    NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
    return [defaults objectForKey:@"PiuLink.StreamBottomBar"] == nil ||
        [defaults boolForKey:@"PiuLink.StreamBottomBar"];
}

- (BOOL)isRightDockVisible {
    return [PLRightDockConfig isRightDockVisible];
}

- (BOOL)isLeftHandleHidden {
    return [NSUserDefaults.standardUserDefaults boolForKey:@"PiuLink.LeftHandleHidden"];
}

- (BOOL)isStreamHandleAutoDimEnabled {
    NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
    return [defaults objectForKey:@"PiuLink.StreamHandleAutoDim"] == nil ||
        [defaults boolForKey:@"PiuLink.StreamHandleAutoDim"];
}

- (void)wakeStreamHandleAndScheduleDim {
    [_streamHandleDimTimer invalidate];
    _streamHandleDimTimer = nil;
    _streamMenuHandle.alpha = 1.0;
    _rightDockView.alpha = 1.0;
    if (@available(iOS 11.0, *)) {
        [self setNeedsUpdateOfScreenEdgesDeferringSystemGestures];
    }
    if (![self isStreamHandleAutoDimEnabled] || _streamMenuOpen ||
        (_streamMenuHandle.hidden && _rightDockView.hidden)) return;
    __weak typeof(self) weakSelf = self;
    _streamHandleDimTimer = [NSTimer scheduledTimerWithTimeInterval:3.0 repeats:NO block:^(NSTimer *timer) {
        StreamFrameViewController *owner = weakSelf;
        if (!owner || owner->_streamMenuOpen || ![owner isStreamHandleAutoDimEnabled]) return;
        [UIView animateWithDuration:0.35 animations:^{
            if (!owner->_streamMenuHandle.hidden) owner->_streamMenuHandle.alpha = 0.36;
            if (!owner->_rightDockView.hidden) owner->_rightDockView.alpha = 0.36;
        }];
    }];
}

- (void)clampStreamEdgeOverlayOffsets {
    if (_leftHandleCenterYConstraint && CGRectGetHeight(self.view.safeAreaLayoutGuide.layoutFrame) > 0) {
        CGFloat savedLeft = [NSUserDefaults.standardUserDefaults doubleForKey:@"PiuLink.LeftHandleOffsetY"];
        _leftHandleCenterYConstraint.constant = [self clampedVerticalOffset:savedLeft forEdgeView:_streamMenuHandle];
    }
    if (_rightDockCenterYConstraint && CGRectGetHeight(self.view.safeAreaLayoutGuide.layoutFrame) > 0) {
        CGFloat savedRight = [NSUserDefaults.standardUserDefaults doubleForKey:@"PiuLink.RightDockOffsetY"];
        _rightDockCenterYConstraint.constant = [self clampedVerticalOffset:savedRight forEdgeView:_rightDockView];
    }
}

- (CGFloat)clampedVerticalOffset:(CGFloat)offset forEdgeView:(UIView *)view {
    CGFloat safeH = CGRectGetHeight(self.view.safeAreaLayoutGuide.layoutFrame);
    CGFloat viewH = CGRectGetHeight(view.bounds);
    CGFloat maxOffset = MAX(40.0, (safeH - viewH) * 0.5 - 8.0);
    return MAX(-maxOffset, MIN(maxOffset, offset));
}

- (void)handleLeftHandlePan:(UIPanGestureRecognizer *)pan {
    if (!_leftHandleCenterYConstraint) return;
    if (pan.state == UIGestureRecognizerStateBegan) {
        [self wakeStreamHandleAndScheduleDim];
        _leftHandleDragStartOffset = _leftHandleCenterYConstraint.constant;
    } else if (pan.state == UIGestureRecognizerStateChanged) {
        CGPoint translation = [pan translationInView:self.view];
        _leftHandleCenterYConstraint.constant = [self clampedVerticalOffset:(_leftHandleDragStartOffset + translation.y)
                                                                forEdgeView:_streamMenuHandle];
    } else if (pan.state == UIGestureRecognizerStateEnded ||
               pan.state == UIGestureRecognizerStateCancelled ||
               pan.state == UIGestureRecognizerStateFailed) {
        [NSUserDefaults.standardUserDefaults setDouble:_leftHandleCenterYConstraint.constant
                                                forKey:@"PiuLink.LeftHandleOffsetY"];
        [self wakeStreamHandleAndScheduleDim];
    }
}

- (void)handleRightDockPan:(UIPanGestureRecognizer *)pan {
    if (!_rightDockCenterYConstraint) return;
    if (pan.state == UIGestureRecognizerStateBegan) {
        [self wakeStreamHandleAndScheduleDim];
        _rightDockDragStartOffset = _rightDockCenterYConstraint.constant;
    } else if (pan.state == UIGestureRecognizerStateChanged) {
        CGPoint translation = [pan translationInView:self.view];
        _rightDockCenterYConstraint.constant = [self clampedVerticalOffset:(_rightDockDragStartOffset + translation.y)
                                                               forEdgeView:_rightDockView];
    } else if (pan.state == UIGestureRecognizerStateEnded ||
               pan.state == UIGestureRecognizerStateCancelled ||
               pan.state == UIGestureRecognizerStateFailed) {
        [NSUserDefaults.standardUserDefaults setDouble:_rightDockCenterYConstraint.constant
                                                forKey:@"PiuLink.RightDockOffsetY"];
        [self wakeStreamHandleAndScheduleDim];
    }
}

- (void)syncGamepadBottomReservedHeight {
    if (!_gamepadLayoutView) return;
    CGFloat reserved = 0.0;
    NSString *shortcutMode = [NSUserDefaults.standardUserDefaults stringForKey:@"PiuLink.BottomShortcutMode"];
    BOOL isTopDock = [shortcutMode isEqualToString:@"top_dock"];
    if (!isTopDock && _bottomShortcutBar && !_bottomShortcutBar.hidden && _bottomShortcutBar.alpha > 0.01) {
        CGRect barFrame = _bottomShortcutBar.frame;
        CGFloat viewHeight = CGRectGetHeight(self.view.bounds);
        if (!CGRectIsEmpty(barFrame) && viewHeight > 0.0 && CGRectGetMidY(barFrame) > CGRectGetMidY(self.view.bounds)) {
            CGFloat safeBottom = self.view.safeAreaInsets.bottom;
            CGFloat fromBottom = viewHeight - CGRectGetMinY(barFrame) - safeBottom;
            if (fromBottom > 0.0) {
                reserved = MIN(fromBottom + 8.0, viewHeight * 0.45);
            }
        }
    }
    _gamepadLayoutView.bottomReservedHeight = reserved;
}

- (void)changeStreamBottomBar:(UISwitch *)sender {
    [NSUserDefaults.standardUserDefaults setBool:sender.isOn forKey:@"PiuLink.StreamBottomBar"];
    _bottomShortcutBar.hidden = !_streamMenuReady || _streamMenuOpen || !sender.isOn;
    [self syncGamepadBottomReservedHeight];
}

- (void)changeRightDockVisible:(UISwitch *)sender {
    [PLRightDockConfig setRightDockVisible:sender.isOn];
    _rightDockView.hidden = !_streamMenuReady || _streamMenuOpen || !sender.isOn;
    [self wakeStreamHandleAndScheduleDim];
}

- (void)changeLeftHandleHidden:(UISwitch *)sender {
    [NSUserDefaults.standardUserDefaults setBool:sender.isOn forKey:@"PiuLink.LeftHandleHidden"];
    _streamMenuHandle.hidden = !_streamMenuReady || _streamMenuOpen || sender.isOn;
    [self wakeStreamHandleAndScheduleDim];
    if (sender.isOn) {
        UILabel *toast = [UILabel new];
        toast.text = PLClientText(@"Left handle hidden — swipe right from the left edge to open the stream menu",
                                  @"已隐藏左侧悬浮球，可从屏幕左边缘向右滑动打开串流菜单");
        toast.font = [UIFont systemFontOfSize:13 weight:UIFontWeightMedium];
        toast.textColor = UIColor.whiteColor;
        toast.backgroundColor = [UIColor colorWithWhite:0.08 alpha:0.86];
        toast.textAlignment = NSTextAlignmentCenter;
        toast.numberOfLines = 0;
        toast.layer.cornerRadius = 12;
        toast.layer.masksToBounds = YES;
        toast.translatesAutoresizingMaskIntoConstraints = NO;
        [self.view addSubview:toast];
        [NSLayoutConstraint activateConstraints:@[
            [toast.centerXAnchor constraintEqualToAnchor:self.view.safeAreaLayoutGuide.centerXAnchor],
            [toast.topAnchor constraintEqualToAnchor:self.view.safeAreaLayoutGuide.topAnchor constant:16],
            [toast.widthAnchor constraintLessThanOrEqualToAnchor:self.view.safeAreaLayoutGuide.widthAnchor constant:-32],
            [toast.heightAnchor constraintGreaterThanOrEqualToConstant:36],
        ]];
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(3.0 * NSEC_PER_SEC)), dispatch_get_main_queue(), ^{
            [UIView animateWithDuration:0.25 animations:^{ toast.alpha = 0.0; } completion:^(BOOL finished) {
                [toast removeFromSuperview];
            }];
        });
    }
}

- (NSInteger)streamOrientationMode {
    NSInteger mode = [NSUserDefaults.standardUserDefaults integerForKey:@"PiuLink.StreamOrientation"];
    if (mode < 0 || mode > 2) return 0;
    return mode;
}

- (UIView *)streamOrientationControl {
    UILabel *title = [self streamMenuLabel:PLClientText(@"Screen Orientation", @"屏幕方向")];
    UISegmentedControl *seg = [self streamMenuChoices:@[
        PLClientText(@"Auto", @"自动"),
        PLClientText(@"Landscape", @"横屏"),
        PLClientText(@"Portrait", @"竖屏"),
    ] selection:[self streamOrientationMode]
      identifier:@"piulink.stream.orientation"
          action:@selector(changeStreamOrientation:)];
    seg.accessibilityLabel = PLClientText(@"Screen Orientation", @"屏幕方向");
    UIStackView *box = [[UIStackView alloc] initWithArrangedSubviews:@[title, seg]];
    box.axis = UILayoutConstraintAxisVertical;
    box.spacing = 6;
    return box;
}

- (void)applyStreamOrientationPreference {
    NSInteger mode = [self streamOrientationMode];
    UIInterfaceOrientationMask mask = (mode == 1) ? UIInterfaceOrientationMaskLandscape :
        (mode == 2) ? UIInterfaceOrientationMaskPortrait :
        (self.traitCollection.userInterfaceIdiom == UIUserInterfaceIdiomPad ? UIInterfaceOrientationMaskAll : UIInterfaceOrientationMaskAllButUpsideDown);
    if (@available(iOS 16.0, *)) {
        [self setNeedsUpdateOfSupportedInterfaceOrientations];
        UIWindowScene *scene = self.view.window.windowScene;
        if (scene) {
            UIWindowSceneGeometryPreferencesIOS *prefs =
                [[UIWindowSceneGeometryPreferencesIOS alloc] initWithInterfaceOrientations:mask];
            [scene requestGeometryUpdateWithPreferences:prefs errorHandler:^(NSError *error) {
                if (error) Log(LOG_W, @"Stream orientation update error: %@", error);
            }];
        }
    } else {
        [UIViewController attemptRotationToDeviceOrientation];
    }
}

- (void)changeStreamOrientation:(UISegmentedControl *)sender {
    NSInteger mode = sender.selectedSegmentIndex;
    if (mode < 0 || mode > 2) mode = 0;
    [NSUserDefaults.standardUserDefaults setInteger:mode forKey:@"PiuLink.StreamOrientation"];
    [self applyStreamOrientationPreference];
}

- (void)openStreamGestureGuide {
    if (_streamMenuOpen) [self closeStreamMenu];
    [_streamView releaseAllStreamInput];
    [PLStreamGesturesGuideViewController presentFrom:self absoluteTouch:[_streamView isUsingAbsoluteStreamTouch]];
}

- (void)openStreamFileTransfer {
    if (_streamMenuOpen) [self closeStreamMenu];
    [_streamView releaseAllStreamInput];
    [PLStreamFileTransferViewController presentFrom:self streamConfig:self.streamConfig];
}

- (UIView *)windowsDisplayTopologyControl {
    PLWindowsSuperScreenState *state = _windowsSuperScreen;
    if (!state || (!state.superScreenAvailable && !state.virtualExtensionAvailable && !state.isEnabled)) return nil;
    NSInteger selected = 0;
    if (state.isEnabled) selected = 1;
    else if (state.virtualExtensionActive && state.virtualExtensionCapture) selected = 2;
    UISegmentedControl *seg = [self streamMenuChoices:@[
        PLClientText(@"Physical", @"实体屏"),
        PLClientText(@"Super Screen", @"超级屏"),
        PLClientText(@"Virtual", @"虚拟屏")
    ] selection:selected identifier:@"piulink.stream.windows-topology" action:@selector(changeWindowsDisplayTopology:)];
    seg.enabled = !_liveMacReadPending && !_liveMacSwitchPending;
    [seg setEnabled:state.superScreenAvailable || state.isEnabled forSegmentAtIndex:1];
    [seg setEnabled:state.virtualExtensionAvailable || state.virtualExtensionActive forSegmentAtIndex:2];
    UILabel *caption = [self streamMenuLabel:[NSString stringWithFormat:@"%@ · %ld × %ld · %ld FPS",
        state.displayName ?: @"", (long)state.width, (long)state.height, (long)state.frameRate]];
    caption.font = [UIFont systemFontOfSize:12 weight:UIFontWeightMedium];
    caption.textColor = PLStreamColor(0xb1bdd1, 1);
    UIStackView *box = [[UIStackView alloc] initWithArrangedSubviews:@[seg, caption]];
    box.axis = UILayoutConstraintAxisVertical;
    box.spacing = 6;
    return box;
}

- (void)changeWindowsDisplayTopology:(UISegmentedControl *)sender {
    PLLiveMacDisplays *session = _streamMan.liveMacDisplays;
    PLWindowsSuperScreenState *state = _windowsSuperScreen;
    if (!session || !state || !_streamMenuReady || !_streamMenuOpen || _liveMacReadPending || _liveMacSwitchPending) return;
    NSInteger target = sender.selectedSegmentIndex;
    _liveMacSwitchPending = YES;
    [self updateStreamMenuPage];
    __weak typeof(self) weakSelf = self;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        PLWindowsSuperScreenState *confirmed = nil;
        if (target == 1) {
            confirmed = [session switchWindowsSuperScreen:YES error:NULL];
        } else if (target == 2) {
            confirmed = [session switchWindowsVirtualExtension:YES error:NULL];
        } else {
            if (state.isEnabled) {
                confirmed = [session switchWindowsSuperScreen:NO error:NULL];
            } else if (state.virtualExtensionActive) {
                confirmed = [session switchWindowsVirtualExtension:NO error:NULL];
            } else {
                confirmed = state;
            }
        }
        PLWindowsSuperScreenState *current = confirmed ?: [session windowsSuperScreen:NULL];
        dispatch_async(dispatch_get_main_queue(), ^{
            StreamFrameViewController *owner = weakSelf;
            if (!owner) return;
            owner->_liveMacSwitchPending = NO;
            if (!owner->_streamMenuReady || session != owner->_streamMan.liveMacDisplays) return;
            owner->_windowsSuperScreen = current;
            if (confirmed) PLRequestIdrFrame();
            if (owner->_streamMenuOpen && owner->_streamMenuTab == 0) [owner updateStreamMenuPage];
        });
    });
}

- (void)openRightDockEditor {
    if (_streamMenuOpen) [self closeStreamMenu];
    [_streamView releaseAllStreamInput];
    [_virtualWasdView releaseAllKeys];
    PLRightDockEditorViewController *editor = [[PLRightDockEditorViewController alloc] initWithStyle:UITableViewStyleInsetGrouped];
    __weak typeof(self) weakSelf = self;
    editor.onSaved = ^{
        typeof(self) strongSelf = weakSelf;
        if (!strongSelf) return;
        [strongSelf->_rightDockView reloadButtons];
        strongSelf->_rightDockView.hidden = !strongSelf->_streamMenuReady || strongSelf->_streamMenuOpen || ![strongSelf isRightDockVisible];
        [strongSelf->_rightDockView setAction:@"game_look" active:strongSelf->_gameLookActive];
        [strongSelf->_rightDockView setAction:@"gyro_mouse" active:([PLGyroMouseController isGyroAvailable] && [PLGyroMouseController savedEnabled])];
        [strongSelf->_rightDockView setAction:@"virtual_wasd" active:strongSelf->_virtualWasdView.config.visible];
        [strongSelf->_rightDockView setAction:@"edit_wasd" active:strongSelf->_virtualWasdView.editing];
        [strongSelf wakeStreamHandleAndScheduleDim];
    };
    UINavigationController *nav = [[UINavigationController alloc] initWithRootViewController:editor];
    [self presentViewController:nav animated:YES completion:nil];
}

"""
            vc_text = vc_text.replace(helper_anchor, dock_methods + helper_anchor, 1)
            # Upgrade Display tab (case 0) to 3-way Physical | Super Screen | Virtual Screen + Screen Orientation picker
            vc_text = vc_text.replace(
                "            UIButton *hostDisplay = [self windowsSuperScreenButton] ?: [self liveMacDisplayButton];\n"
                "            if (hostDisplay) [_streamMenuContent addArrangedSubview:hostDisplay];",
                "            UIView *hostDisplay = [self windowsDisplayTopologyControl] ?: [self liveMacDisplayButton];\n"
                "            if (hostDisplay) [_streamMenuContent addArrangedSubview:hostDisplay];\n"
                "            [_streamMenuContent addArrangedSubview:[self streamOrientationControl]];",
                1,
            )
            # Respect PiuLink.StreamOrientation in supportedInterfaceOrientations
            vc_text = vc_text.replace(
                "- (UIInterfaceOrientationMask)supportedInterfaceOrientations {\n"
                "    if (self.streamConfig.height > self.streamConfig.width) {\n"
                "        return UIInterfaceOrientationMaskPortrait | UIInterfaceOrientationMaskPortraitUpsideDown;\n"
                "    }\n"
                "    return UIInterfaceOrientationMaskLandscape;\n"
                "}",
                "- (UIInterfaceOrientationMask)supportedInterfaceOrientations {\n"
                "    NSInteger mode = [NSUserDefaults.standardUserDefaults integerForKey:@\"PiuLink.StreamOrientation\"];\n"
                "    if (mode == 1) return UIInterfaceOrientationMaskLandscape;\n"
                "    if (mode == 2) return UIInterfaceOrientationMaskPortrait | UIInterfaceOrientationMaskPortraitUpsideDown;\n"
                "    if ([NSUserDefaults.standardUserDefaults objectForKey:@\"PiuLink.StreamOrientation\"] != nil) {\n"
                "        return self.traitCollection.userInterfaceIdiom == UIUserInterfaceIdiomPad\n"
                "            ? UIInterfaceOrientationMaskAll\n"
                "            : UIInterfaceOrientationMaskAllButUpsideDown;\n"
                "    }\n"
                "    if (self.streamConfig.height > self.streamConfig.width) {\n"
                "        return UIInterfaceOrientationMaskPortrait | UIInterfaceOrientationMaskPortraitUpsideDown;\n"
                "    }\n"
                "    return UIInterfaceOrientationMaskLandscape;\n"
                "}",
                1,
            )
            vc_text = replace_checked(
                vc_text,
                "- (void)endStreamFromMenu {\n    [self closeStreamMenu];\n    [self returnToMainFrame];\n}",
                "- (void)endStreamFromMenu {\n"
                "    UIAlertController *alert = [UIAlertController alertControllerWithTitle:PLClientText(@\"Disconnect Stream?\", @\"退出串流？\")\n"
                "                                                                   message:PLClientText(@\"Are you sure you want to end the current streaming session?\", @\"确定要结束当前串流会话吗？\")\n"
                "                                                            preferredStyle:UIAlertControllerStyleAlert];\n"
                "    [alert addAction:[UIAlertAction actionWithTitle:PLClientText(@\"Cancel\", @\"取消\") style:UIAlertActionStyleCancel handler:nil]];\n"
                "    __weak typeof(self) weakSelf = self;\n"
                "    [alert addAction:[UIAlertAction actionWithTitle:PLClientText(@\"Disconnect\", @\"退出串流\") style:UIAlertActionStyleDestructive handler:^(UIAlertAction *action) {\n"
                "        StreamFrameViewController *owner = weakSelf;\n"
                "        if (!owner) return;\n"
                "        ++owner->_rightDockChordGen;\n"
                "        [owner->_gyroMouseController stop];\n"
                "        [owner->_streamView releaseAllStreamInput];\n"
                "        [owner->_virtualWasdView releaseAllKeys];\n"
                "        [owner->_customButtonsView releaseAllKeys];\n"
                "        [owner closeStreamMenu];\n"
                "        [owner returnToMainFrame];\n"
                "    }]];\n"
                "    [self presentViewController:alert animated:YES completion:nil];\n"
                "}",
                "endStreamFromMenu confirmation dialog",
            )
            vc_text = replace_checked(
                vc_text,
                "    _streamMenuBackground.frame = _streamMenuPanel.bounds;",
                "    _streamMenuBackground.frame = _streamMenuPanel.bounds;\n"
                "    [self updateGyroMouseOrientation];\n"
                "    [self clampStreamEdgeOverlayOffsets];\n"
                "    [self syncGamepadBottomReservedHeight];\n"
                "    [_gamepadLayoutView reapplyLayout];\n"
                "    if (@available(iOS 11.0, *)) [self setNeedsUpdateOfScreenEdgesDeferringSystemGestures];",
                "viewDidLayoutSubviews clamp & layout",
            )
            # Add Gesture Guide, Bottom Bar toggle, Right Dock toggle, Left Handle toggle, and Right Dock Editor to Input tab (case 1)
            vc_text = vc_text.replace(
                "            keyboard.accessibilityIdentifier = @\"piulink.stream.keyboard\";\n"
                "            [rightCol addArrangedSubview:keyboard];",
                "            keyboard.accessibilityIdentifier = @\"piulink.stream.keyboard\";\n"
                "            [rightCol addArrangedSubview:keyboard];\n"
                "            UIButton *gestureGuide = [self streamMenuButton:PLClientText(@\"Touch Gestures\", @\"触控手势说明\") symbol:@\"hand.tap\" action:@selector(openStreamGestureGuide)];\n"
                "            gestureGuide.accessibilityIdentifier = @\"piulink.stream.gestures\";\n"
                "            [leftCol addArrangedSubview:gestureGuide];\n"
                "            UISwitch *bottomBarSwitch = [UISwitch new];\n"
                "            bottomBarSwitch.onTintColor = PLStreamColor(0x3261e7, 1);\n"
                "            bottomBarSwitch.on = [self isStreamBottomBarEnabled];\n"
                "            bottomBarSwitch.accessibilityIdentifier = @\"piulink.stream.bottom-bar\";\n"
                "            [bottomBarSwitch addTarget:self action:@selector(changeStreamBottomBar:) forControlEvents:UIControlEventValueChanged];\n"
                "            UIStackView *bottomBarRow = [[UIStackView alloc] initWithArrangedSubviews:@[[self streamMenuLabel:PLClientText(@\"Bottom Shortcut Bar\", @\"底部快捷栏\")], bottomBarSwitch]];\n"
                "            bottomBarRow.alignment = UIStackViewAlignmentCenter;\n"
                "            bottomBarRow.spacing = 8;\n"
                "            [leftCol addArrangedSubview:bottomBarRow];\n"
                "            UISwitch *rightDockSwitch = [UISwitch new];\n"
                "            rightDockSwitch.onTintColor = PLStreamColor(0x3261e7, 1);\n"
                "            rightDockSwitch.on = [self isRightDockVisible];\n"
                "            rightDockSwitch.accessibilityIdentifier = @\"piulink.stream.right-dock-visible\";\n"
                "            [rightDockSwitch addTarget:self action:@selector(changeRightDockVisible:) forControlEvents:UIControlEventValueChanged];\n"
                "            UIStackView *rightDockRow = [[UIStackView alloc] initWithArrangedSubviews:@[[self streamMenuLabel:PLClientText(@\"Show Right Dock\", @\"显示右侧悬浮按钮\")], rightDockSwitch]];\n"
                "            rightDockRow.alignment = UIStackViewAlignmentCenter;\n"
                "            rightDockRow.spacing = 8;\n"
                "            [leftCol addArrangedSubview:rightDockRow];\n"
                "            UISwitch *leftHandleSwitch = [UISwitch new];\n"
                "            leftHandleSwitch.onTintColor = PLStreamColor(0x3261e7, 1);\n"
                "            leftHandleSwitch.on = [self isLeftHandleHidden];\n"
                "            leftHandleSwitch.accessibilityIdentifier = @\"piulink.stream.left-handle-hidden\";\n"
                "            [leftHandleSwitch addTarget:self action:@selector(changeLeftHandleHidden:) forControlEvents:UIControlEventValueChanged];\n"
                "            UIStackView *leftHandleRow = [[UIStackView alloc] initWithArrangedSubviews:@[[self streamMenuLabel:PLClientText(@\"Hide Left Handle\", @\"隐藏左侧悬浮球\")], leftHandleSwitch]];\n"
                "            leftHandleRow.alignment = UIStackViewAlignmentCenter;\n"
                "            leftHandleRow.spacing = 8;\n"
                "            [leftCol addArrangedSubview:leftHandleRow];\n"
                "            UIButton *dockEditorBtn = [self streamMenuButton:PLClientText(@\"Right Dock Buttons\", @\"右侧按钮自定义\") symbol:@\"slider.horizontal.3\" action:@selector(openRightDockEditor)];\n"
                "            dockEditorBtn.accessibilityIdentifier = @\"piulink.stream.right-dock-editor\";\n"
                "            [rightCol addArrangedSubview:dockEditorBtn];\n"
                "            if ([PLGyroMouseController isGyroAvailable]) {\n"
                "                BOOL gyroOn = [PLGyroMouseController savedEnabled];\n"
                "                UISwitch *gyroSwitch = [UISwitch new];\n"
                "                gyroSwitch.onTintColor = PLStreamColor(0x3261e7, 1);\n"
                "                gyroSwitch.on = gyroOn;\n"
                "                gyroSwitch.accessibilityIdentifier = @\"piulink.stream.gyro-mouse\";\n"
                "                [gyroSwitch addTarget:self action:@selector(changeGyroMouseEnabled:) forControlEvents:UIControlEventValueChanged];\n"
                "                UIStackView *gyroRow = [[UIStackView alloc] initWithArrangedSubviews:@[[self streamMenuLabel:PLClientText(@\"Gyro Mouse\", @\"陀螺仪控鼠\")], gyroSwitch]];\n"
                "                gyroRow.alignment = UIStackViewAlignmentCenter;\n"
                "                gyroRow.spacing = 8;\n"
                "                [rightCol addArrangedSubview:gyroRow];\n"
                "                if (gyroOn) {\n"
                "                    double sens = [PLGyroMouseController savedSensitivity];\n"
                "                    UILabel *sensTitle = [self streamMenuLabel:PLClientText(@\"Gyro Sensitivity\", @\"陀螺仪灵敏度\")];\n"
                "                    UILabel *sensVal = [self streamMenuLabel:[NSString stringWithFormat:@\"%.1fx\", sens]];\n"
                "                    sensVal.textAlignment = NSTextAlignmentRight;\n"
                "                    sensVal.textColor = PLStreamColor(0x8ec5d0, 1);\n"
                "                    _gyroSensitivityValueLabel = sensVal;\n"
                "                    UIStackView *sensHeader = [[UIStackView alloc] initWithArrangedSubviews:@[sensTitle, sensVal]];\n"
                "                    sensHeader.alignment = UIStackViewAlignmentCenter;\n"
                "                    UISlider *sensSlider = [UISlider new];\n"
                "                    sensSlider.minimumValue = (float)PLGyroMouseSensitivityMin;\n"
                "                    sensSlider.maximumValue = (float)PLGyroMouseSensitivityMax;\n"
                "                    sensSlider.value = (float)sens;\n"
                "                    sensSlider.minimumTrackTintColor = PLStreamColor(0x3261e7, 1);\n"
                "                    sensSlider.accessibilityIdentifier = @\"piulink.stream.gyro-sensitivity\";\n"
                "                    [sensSlider addTarget:self action:@selector(changeGyroMouseSensitivity:) forControlEvents:UIControlEventValueChanged];\n"
                "                    [rightCol addArrangedSubview:sensHeader];\n"
                "                    [rightCol addArrangedSubview:sensSlider];\n"
                "                    UISwitch *invXSwitch = [UISwitch new];\n"
                "                    invXSwitch.onTintColor = PLStreamColor(0x3261e7, 1);\n"
                "                    invXSwitch.on = [PLGyroMouseController savedInvertX];\n"
                "                    invXSwitch.accessibilityIdentifier = @\"piulink.stream.gyro-invert-x\";\n"
                "                    [invXSwitch addTarget:self action:@selector(changeGyroMouseInvertX:) forControlEvents:UIControlEventValueChanged];\n"
                "                    UIStackView *invXRow = [[UIStackView alloc] initWithArrangedSubviews:@[[self streamMenuLabel:PLClientText(@\"Invert Gyro X\", @\"陀螺仪 X 轴反转\")], invXSwitch]];\n"
                "                    invXRow.alignment = UIStackViewAlignmentCenter;\n"
                "                    invXRow.spacing = 8;\n"
                "                    [rightCol addArrangedSubview:invXRow];\n"
                "                    UISwitch *invYSwitch = [UISwitch new];\n"
                "                    invYSwitch.onTintColor = PLStreamColor(0x3261e7, 1);\n"
                "                    invYSwitch.on = [PLGyroMouseController savedInvertY];\n"
                "                    invYSwitch.accessibilityIdentifier = @\"piulink.stream.gyro-invert-y\";\n"
                "                    [invYSwitch addTarget:self action:@selector(changeGyroMouseInvertY:) forControlEvents:UIControlEventValueChanged];\n"
                "                    UIStackView *invYRow = [[UIStackView alloc] initWithArrangedSubviews:@[[self streamMenuLabel:PLClientText(@\"Invert Gyro Y\", @\"陀螺仪 Y 轴反转\")], invYSwitch]];\n"
                "                    invYRow.alignment = UIStackViewAlignmentCenter;\n"
                "                    invYRow.spacing = 8;\n"
                "                    [rightCol addArrangedSubview:invYRow];\n"
                "                }\n"
                "            }",
                1,
            )
            # Add File Transfer to Tools/Session tab (case 3)
            vc_text = vc_text.replace(
                "        case 3: {\n",
                "        case 3: {\n"
                "            UIButton *fileTransferBtn = [self streamMenuButton:PLClientText(@\"File Transfer\", @\"文件传输\") symbol:@\"folder.fill\" action:@selector(openStreamFileTransfer)];\n"
                "            fileTransferBtn.accessibilityIdentifier = @\"piulink.stream.file-transfer\";\n"
                "            [_streamMenuContent addArrangedSubview:fileTransferBtn];\n",
                1,
            )
            # Align stream menu colors to V6.6 cobalt-blue / slate-navy tokens
            v66_color_swaps = (
                ("PLStreamColor(0x8ec5d0, 1)", "PLStreamColor(0x3261e7, 1)"),
                ("PLStreamColor(0x16222b, 0.90)", "PLStreamColor(0x181f2e, 0.92)"),
                ("PLStreamColor(0x16222b, 0.98)", "PLStreamColor(0x181f2e, 0.98)"),
                ("PLStreamColor(0x16222b, 1)", "PLStreamColor(0x222c3e, 1)"),
                ("PLStreamColor(0x1c2a33, 0.98)", "PLStreamColor(0x222c3e, 0.98)"),
                ("PLStreamColor(0x0e151b, 0.98)", "PLStreamColor(0x0e1420, 0.98)"),
                ("PLStreamColor(0x0f1c22, 1)", "PLStreamColor(0xffffff, 1)"),
                ("PLStreamColor(0xf1f5f9, 1)", "PLStreamColor(0xf0f4ff, 1)"),
                ("PLStreamColor(0xb8cbd9, 1)", "PLStreamColor(0xb1bdd1, 1)"),
                ("PLStreamColor(0xf87171, 1)", "PLStreamColor(0xff949a, 1)"),
                ("PLStreamColor(0xf87171, 0.16)", "PLStreamColor(0xff949a, 0.16)"),
                ("PLStreamColor(0xf87171, 0.32)", "PLStreamColor(0xff949a, 0.32)"),
            )
            for old_c, new_c in v66_color_swaps:
                vc_text = vc_text.replace(old_c, new_c)
            # Align iOS in-stream menu grouping, naming & disconnect icon with V6.7 spec
            vc_text = vc_text.replace(
                'NSArray<NSString *> *labels = @[PLClientText(@"Screen", @"屏幕"), PLClientText(@"Input", @"输入"),\n'
                '        PLClientText(@"Network", @"连接"), PLClientText(@"Session", @"会话")];',
                'NSArray<NSString *> *labels = @[PLClientText(@"Video", @"画面与画质"), PLClientText(@"Input", @"鼠标与键盘"),\n'
                '        PLClientText(@"HUD", @"性能浮层"), PLClientText(@"Tools", @"会话工具")];',
                1,
            ).replace(
                'UIButton *exit = [self streamMenuButton:PLClientText(@"Disconnect", @"退出串流") symbol:@"rectangle.portrait.and.arrow.right"',
                'UIButton *exit = [self streamMenuButton:PLClientText(@"Disconnect", @"断开串流") symbol:@"power"',
                1,
            ).replace(
                'PLClientText(@"Disconnect Stream?", @"退出串流？")',
                'PLClientText(@"Disconnect Stream?", @"断开串流？")',
            ).replace(
                'PLClientText(@"Disconnect", @"退出串流")',
                'PLClientText(@"Disconnect", @"断开串流")',
            ).replace(
                'PLClientText(@"Turn off host screen", @"被控端息屏")',
                'PLClientText(@"Privacy screen (host screen off)", @"隐私屏（被控端息屏）")',
            ).replace(
                '[self addStreamMenuToggle:@"性能统计" identifier:@"piulink.stream.stats"',
                '[self addStreamMenuToggle:PLClientText(@"Performance overlay (HUD)", @"性能浮层 (HUD)") identifier:@"piulink.stream.stats"',
            ).replace(
                'value:_streamMenuWarnings action:@selector(changeStreamMenuWarnings:)];',
                'value:_streamMenuWarnings action:@selector(changeStreamMenuWarnings:)];\n'
                '            {\n'
                '                UILabel *hudTip = [self streamMenuLabel:PLClientText(@"Off: unobstructed remote screen (turn on when diagnosing stutter)", @"关闭：远端画面零遮挡（排查卡顿时可开启）")];\n'
                '                hudTip.font = [UIFont systemFontOfSize:12 weight:UIFontWeightRegular];\n'
                '                hudTip.textColor = PLStreamColor(0x96a7bf, 1);\n'
                '                [_streamMenuContent addArrangedSubview:hudTip];\n'
                '            }',
                1,
            )
            stream_vc.write_bytes(vc_text.encode("utf-8"))
        apply_patch("matte-settings-wiring")
        # Apply custom scaled UIPointerShape when local cursor is enabled and cursorScale != 100%.
        stream_view_file = checkout / "Limelight/Input/StreamView.m"
        sv_text = stream_view_file.read_text(encoding="utf-8")
        sv_cursor_old = (
            '- (UIPointerStyle *)pointerInteraction:(UIPointerInteraction *)interaction styleForRegion:(UIPointerRegion *)region  API_AVAILABLE(ios(13.4)) {\n'
            '    if ([NSUserDefaults.standardUserDefaults boolForKey:@"PiuLink.MatteLocalCursor"]) return nil;\n'
            '    return [UIPointerStyle hiddenPointerStyle];\n'
            '}'
        )
        sv_cursor_new = (
            '- (UIPointerStyle *)pointerInteraction:(UIPointerInteraction *)interaction styleForRegion:(UIPointerRegion *)region  API_AVAILABLE(ios(13.4)) {\n'
            '    NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;\n'
            '    NSString *activeUuid = [defaults stringForKey:@"PiuLink.ActiveStreamHostUUID"];\n'
            '    NSDictionary *hp = activeUuid.length\n'
            '        ? [defaults dictionaryForKey:[@"PiuLink.HostStreamPrefs." stringByAppendingString:activeUuid.lowercaseString]]\n'
            '        : nil;\n'
            '    BOOL localCursor = [hp[@"localCursor"] isKindOfClass:NSNumber.class]\n'
            '        ? [hp[@"localCursor"] boolValue]\n'
            '        : [defaults boolForKey:@"PiuLink.MatteLocalCursor"];\n'
            '    if (localCursor) {\n'
            '        NSInteger rawScale = [hp[@"cursorScale"] isKindOfClass:NSNumber.class]\n'
            '            ? [hp[@"cursorScale"] integerValue]\n'
            '            : ([defaults objectForKey:@"PiuLink.MatteCursorScale"] != nil\n'
            '                ? [defaults integerForKey:@"PiuLink.MatteCursorScale"]\n'
            '                : 100);\n'
            '        NSInteger scalePct = MAX(1, MIN(200, rawScale));\n'
            '        if (scalePct == 100) return nil;\n'
            '        CGFloat diameter = MAX(1.0, 19.0 * ((CGFloat)scalePct / 100.0));\n'
            '        UIPointerShape *shape = [UIPointerShape shapeWithRoundedRect:CGRectMake(0.0, 0.0, diameter, diameter)\n'
            '                                                        cornerRadius:diameter * 0.5];\n'
            '        return [UIPointerStyle styleWithShape:shape constrainedAxes:UIAxisNeither];\n'
            '    }\n'
            '    return [UIPointerStyle hiddenPointerStyle];\n'
            '}'
        )
        if sv_text.count(sv_cursor_old) != 1:
            raise ValueError("Missing pointerInteraction:styleForRegion: anchor in StreamView.m")
        stream_view_file.write_bytes(sv_text.replace(sv_cursor_old, sv_cursor_new, 1).encode("utf-8"))
        # Align OnScreenControls left/right joystick normalization & reset centers with
        # PLGamepadLayoutOverlayView's actual laid-out stick background centers & radii.
        osc_file = checkout / "Limelight/Input/OnScreenControls.m"
        osc_text = osc_file.read_text(encoding="utf-8")
        if "effectiveCenterForLayer:_leftStickBackground" not in osc_text:
            osc_ls_move_old = (
                "    float lsMaxX = LS_CENTER_X + STICK_OUTER_SIZE / 2;\n"
                "    float lsMaxY = LS_CENTER_Y + STICK_OUTER_SIZE / 2;\n"
                "    float lsMinX = LS_CENTER_X - STICK_OUTER_SIZE / 2;\n"
                "    float lsMinY = LS_CENTER_Y - STICK_OUTER_SIZE / 2;"
            )
            osc_ls_move_new = (
                "#if !TARGET_OS_TV\n"
                "    CGPoint lsCenter = [PLGamepadLayoutOverlayView effectiveCenterForLayer:_leftStickBackground fallback:CGPointMake(LS_CENTER_X, LS_CENTER_Y)];\n"
                "    CGFloat lsRadius = [PLGamepadLayoutOverlayView effectiveRadiusForLayer:_leftStickBackground fallback:STICK_OUTER_SIZE / 2.0];\n"
                "    float lsMaxX = (float)(lsCenter.x + lsRadius);\n"
                "    float lsMaxY = (float)(lsCenter.y + lsRadius);\n"
                "    float lsMinX = (float)(lsCenter.x - lsRadius);\n"
                "    float lsMinY = (float)(lsCenter.y - lsRadius);\n"
                "#else\n"
                + osc_ls_move_old
                + "\n#endif"
            )
            if osc_ls_move_old in osc_text:
                osc_text = osc_text.replace(osc_ls_move_old, osc_ls_move_new, 1)
            osc_ls_place_old = "_leftStick.frame = CGRectMake(xLoc - STICK_INNER_SIZE / 2, yLoc - STICK_INNER_SIZE / 2, STICK_INNER_SIZE, STICK_INNER_SIZE);"
            osc_text = osc_text.replace(
                osc_ls_place_old,
                "\n#if !TARGET_OS_TV\n"
                "            [PLGamepadLayoutOverlayView placeStickLayer:_leftStick atCenter:CGPointMake(xLoc, yLoc) innerSize:STICK_INNER_SIZE];\n"
                "#else\n"
                "            " + osc_ls_place_old + "\n"
                "#endif",
            )
            osc_ls_val_old = "float xStickVal = (xLoc - LS_CENTER_X) / (lsMaxX - LS_CENTER_X);\n            float yStickVal = (yLoc - LS_CENTER_Y) / (lsMaxY - LS_CENTER_Y);"
            osc_text = osc_text.replace(
                osc_ls_val_old,
                "\n#if !TARGET_OS_TV\n"
                "            float xStickVal = (float)((xLoc - lsCenter.x) / lsRadius);\n"
                "            float yStickVal = (float)((yLoc - lsCenter.y) / lsRadius);\n"
                "#else\n"
                "            " + osc_ls_val_old + "\n"
                "#endif",
            )
            osc_ls_reset_old = "_leftStick.frame = CGRectMake(LS_CENTER_X - STICK_INNER_SIZE / 2, LS_CENTER_Y - STICK_INNER_SIZE / 2, STICK_INNER_SIZE, STICK_INNER_SIZE);"
            osc_text = osc_text.replace(
                osc_ls_reset_old,
                "\n#if !TARGET_OS_TV\n"
                "            [PLGamepadLayoutOverlayView placeStickLayer:_leftStick atCenter:[PLGamepadLayoutOverlayView effectiveCenterForLayer:_leftStickBackground fallback:CGPointMake(LS_CENTER_X, LS_CENTER_Y)] innerSize:STICK_INNER_SIZE];\n"
                "#else\n"
                "            " + osc_ls_reset_old + "\n"
                "#endif",
            )
            osc_rs_move_old = (
                "    float rsMaxX = RS_CENTER_X + STICK_OUTER_SIZE / 2;\n"
                "    float rsMaxY = RS_CENTER_Y + STICK_OUTER_SIZE / 2;\n"
                "    float rsMinX = RS_CENTER_X - STICK_OUTER_SIZE / 2;\n"
                "    float rsMinY = RS_CENTER_Y - STICK_OUTER_SIZE / 2;"
            )
            osc_rs_move_new = (
                "#if !TARGET_OS_TV\n"
                "    CGPoint rsCenter = [PLGamepadLayoutOverlayView effectiveCenterForLayer:_rightStickBackground fallback:CGPointMake(RS_CENTER_X, RS_CENTER_Y)];\n"
                "    CGFloat rsRadius = [PLGamepadLayoutOverlayView effectiveRadiusForLayer:_rightStickBackground fallback:STICK_OUTER_SIZE / 2.0];\n"
                "    float rsMaxX = (float)(rsCenter.x + rsRadius);\n"
                "    float rsMaxY = (float)(rsCenter.y + rsRadius);\n"
                "    float rsMinX = (float)(rsCenter.x - rsRadius);\n"
                "    float rsMinY = (float)(rsCenter.y - rsRadius);\n"
                "#else\n"
                + osc_rs_move_old
                + "\n#endif"
            )
            if osc_rs_move_old in osc_text:
                osc_text = osc_text.replace(osc_rs_move_old, osc_rs_move_new, 1)
            osc_file.write_bytes(osc_text.encode("utf-8"))
        # Fit the stream video viewport above the soft keyboard (landscape & portrait)
        # and hide the bottom shortcut bar while the keyboard accessory bar is active.
        stream_vc = checkout / "Limelight/ViewControllers/StreamFrameViewController.m"
        kb_vc_text = stream_vc.read_text(encoding="utf-8")
        if "_plKeyboardOverlapHeight" not in kb_vc_text:
            kb_ivar_anchor = "    CGSize _keyboardSize;"
            if kb_ivar_anchor not in kb_vc_text:
                raise ValueError("Missing _keyboardSize ivar anchor for keyboard viewport inset")
            kb_vc_text = kb_vc_text.replace(
                kb_ivar_anchor,
                kb_ivar_anchor + "\n    CGFloat _plKeyboardOverlapHeight;",
                1,
            )
            kb_obs_anchor = "    [self installStreamMenu];"
            if kb_obs_anchor not in kb_vc_text:
                raise ValueError("Missing installStreamMenu anchor for keyboard notification observers")
            kb_vc_text = kb_vc_text.replace(
                kb_obs_anchor,
                kb_obs_anchor + """
    [NSUserDefaults.standardUserDefaults setObject:(self.streamConfig.hostUUID.lowercaseString ?: @"")
                                            forKey:@"PiuLink.ActiveStreamHostUUID"];
    [[NSNotificationCenter defaultCenter] addObserver:self
                                             selector:@selector(plHandleKeyboardFrameChange:)
                                                 name:UIKeyboardWillChangeFrameNotification
                                               object:nil];
    [[NSNotificationCenter defaultCenter] addObserver:self
                                             selector:@selector(plHandleKeyboardWillHide:)
                                                 name:UIKeyboardWillHideNotification
                                               object:nil];""",
                1,
            )
            kb_layout_anchor = (
                "- (void)layoutStreamViewport {\n"
                "    CGRect viewport = self.view.bounds;\n"
                "    if (!_streamView || CGRectIsEmpty(viewport)) return;"
            )
            if kb_layout_anchor not in kb_vc_text:
                raise ValueError("Missing layoutStreamViewport anchor for keyboard viewport inset")
            kb_vc_text = kb_vc_text.replace(
                kb_layout_anchor,
                """- (void)plApplyKeyboardOverlap:(CGFloat)overlap duration:(NSTimeInterval)duration curve:(UIViewAnimationCurve)curve {
    CGFloat clamped = MAX(0.0, overlap);
    CGFloat maxAllowed = MAX(0.0, self.view.bounds.size.height - 120.0);
    if (clamped > maxAllowed) clamped = maxAllowed;
    if (fabs(_plKeyboardOverlapHeight - clamped) < 0.5) return;
    _plKeyboardOverlapHeight = clamped;
    BOOL keyboardVisible = _plKeyboardOverlapHeight > 1.0;
    if (_bottomShortcutBar) {
        _bottomShortcutBar.hidden = keyboardVisible || !_streamMenuReady || _streamMenuOpen || ![self isStreamBottomBarEnabled];
        [self syncGamepadBottomReservedHeight];
    }
    UIViewAnimationOptions opts = ((UIViewAnimationOptions)curve << 16) | UIViewAnimationOptionBeginFromCurrentState;
    if (duration > 0.01) {
        [UIView animateWithDuration:duration delay:0 options:opts animations:^{
            [self layoutStreamViewport];
            [self->_streamView layoutIfNeeded];
        } completion:nil];
    } else {
        [self layoutStreamViewport];
    }
}

- (void)plHandleKeyboardFrameChange:(NSNotification *)notification {
    NSDictionary *info = notification.userInfo;
    CGRect endScreen = [info[UIKeyboardFrameEndUserInfoKey] CGRectValue];
    CGRect endInView = [self.view convertRect:endScreen fromView:nil];
    CGRect intersection = CGRectIntersection(self.view.bounds, endInView);
    CGFloat overlap = CGRectIsNull(intersection) ? 0.0 : CGRectGetHeight(intersection);
    NSTimeInterval duration = [info[UIKeyboardAnimationDurationUserInfoKey] doubleValue];
    UIViewAnimationCurve curve = (UIViewAnimationCurve)[info[UIKeyboardAnimationCurveUserInfoKey] integerValue];
    [self plApplyKeyboardOverlap:overlap duration:duration curve:curve];
}

- (void)plHandleKeyboardWillHide:(NSNotification *)notification {
    NSDictionary *info = notification.userInfo;
    NSTimeInterval duration = [info[UIKeyboardAnimationDurationUserInfoKey] doubleValue];
    UIViewAnimationCurve curve = (UIViewAnimationCurve)[info[UIKeyboardAnimationCurveUserInfoKey] integerValue];
    [self plApplyKeyboardOverlap:0.0 duration:duration curve:curve];
}

- (void)layoutStreamViewport {
    CGRect viewport = self.view.bounds;
    if (!_streamView || CGRectIsEmpty(viewport)) return;
    if (_plKeyboardOverlapHeight > 1.0 && viewport.size.height > _plKeyboardOverlapHeight + 80.0) {
        viewport.size.height -= _plKeyboardOverlapHeight;
    }""",
                1,
            )
            stream_vc.write_bytes(kb_vc_text.encode("utf-8"))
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


if __name__ == "__main__":
    main()
