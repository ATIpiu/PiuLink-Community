// Included inside MainFrameViewController so the shared home can call the same
// pairing, discovery, app-selection, stream, and file-transfer paths as UIKit.

static const void *kPLMatteSettingsScopeAssocKey = &kPLMatteSettingsScopeAssocKey;

// Normalizes a LAN/ULA local hint from an invite URL.
// Intentionally excludes fe80::/10 link-local IPv6 addresses (accepting only ULA fc00::/7)
// to match engines/rust/tunnel invite.rs.
static NSString *PLNormalizeInviteLocalHint(NSString *rawHint) {
    if (![rawHint isKindOfClass:NSString.class]) return nil;
    NSString *h = [rawHint stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
    if (!h.length || [h rangeOfString:@"%"].location != NSNotFound) return nil;

    NSString *hostPart = nil;
    NSInteger port = 0;
    BOOL hasPort = NO;

    if ([h hasPrefix:@"["]) {
        NSRange closeBracket = [h rangeOfString:@"]"];
        if (closeBracket.location == NSNotFound || closeBracket.location <= 1) return nil;
        hostPart = [h substringWithRange:NSMakeRange(1, closeBracket.location - 1)];
        NSString *rest = [h substringFromIndex:closeBracket.location + 1];
        if (rest.length > 0) {
            if (![rest hasPrefix:@":"] || rest.length <= 1) return nil;
            NSString *portStr = [rest substringFromIndex:1];
            for (NSUInteger i = 0; i < portStr.length; i++) {
                unichar c = [portStr characterAtIndex:i];
                if (c < '0' || c > '9') return nil;
            }
            port = portStr.integerValue;
            if (port < 1024 || port > 65514) return nil;
            hasPort = YES;
        }
    } else {
        NSArray<NSString *> *parts = [h componentsSeparatedByString:@":"];
        if (parts.count == 1) {
            hostPart = h;
        } else if (parts.count == 2) {
            hostPart = parts[0];
            NSString *portStr = parts[1];
            if (!hostPart.length || !portStr.length) return nil;
            for (NSUInteger i = 0; i < portStr.length; i++) {
                unichar c = [portStr characterAtIndex:i];
                if (c < '0' || c > '9') return nil;
            }
            port = portStr.integerValue;
            if (port < 1024 || port > 65514) return nil;
            hasPort = YES;
        } else {
            hostPart = h;
        }
    }

    const char *cstr = hostPart.UTF8String;
    if (!cstr) return nil;

    struct in_addr addr4;
    if (inet_pton(AF_INET, cstr, &addr4) == 1) {
        uint32_t ip = ntohl(addr4.s_addr);
        uint8_t o0 = (uint8_t)((ip >> 24) & 0xFF);
        uint8_t o1 = (uint8_t)((ip >> 16) & 0xFF);
        BOOL isPrivateOrCgnat = (o0 == 10) ||
                                (o0 == 172 && o1 >= 16 && o1 <= 31) ||
                                (o0 == 192 && o1 == 168) ||
                                (o0 == 100 && o1 >= 64 && o1 <= 127);
        if (!isPrivateOrCgnat) return nil;
        return [NSString stringWithFormat:@"%s:%ld", cstr, (long)(hasPort ? port : 48989)];
    }

    struct in6_addr addr6;
    if (inet_pton(AF_INET6, cstr, &addr6) == 1) {
        BOOL isV4Mapped = (addr6.s6_addr[0] == 0 && addr6.s6_addr[1] == 0 &&
                           addr6.s6_addr[2] == 0 && addr6.s6_addr[3] == 0 &&
                           addr6.s6_addr[4] == 0 && addr6.s6_addr[5] == 0 &&
                           addr6.s6_addr[6] == 0 && addr6.s6_addr[7] == 0 &&
                           addr6.s6_addr[8] == 0 && addr6.s6_addr[9] == 0 &&
                           addr6.s6_addr[10] == 0xFF && addr6.s6_addr[11] == 0xFF);
        BOOL isUniqueLocal = !isV4Mapped && ((addr6.s6_addr[0] & 0xFE) == 0xFC);
        if (!isUniqueLocal) return nil;
        return [NSString stringWithFormat:@"[%s]:%ld", cstr, (long)(hasPort ? port : 48989)];
    }

    return nil;
}

static inline BOOL PLIsHex64(NSString *value) {
    if (![value isKindOfClass:NSString.class] || value.length != 64) return NO;
    static NSCharacterSet *nonHex = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        nonHex = [[NSCharacterSet characterSetWithCharactersInString:@"0123456789abcdefABCDEF"] invertedSet];
    });
    return [value rangeOfCharacterFromSet:nonHex].location == NSNotFound;
}

static NSString *PLNormalizeRendezvousBase(NSString *raw) {
    if (![raw isKindOfClass:NSString.class]) return nil;
    NSString *trimmed = [raw stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
    if (!trimmed.length) return nil;
    if (![trimmed.lowercaseString hasPrefix:@"https://"]) return nil;
    return [trimmed hasSuffix:@"/"] ? trimmed : [trimmed stringByAppendingString:@"/"];
}

static NSArray<NSString *> *PLConfiguredRendezvousServers(void) {
    NSMutableArray<NSString *> *result = [NSMutableArray array];
    NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
    id configuredList = [defaults objectForKey:@"PiuLink.RendezvousServers"];
    if ([configuredList isKindOfClass:NSArray.class]) {
        for (id item in (NSArray *)configuredList) {
            NSString *norm = PLNormalizeRendezvousBase(item);
            if (norm.length && ![result containsObject:norm]) [result addObject:norm];
        }
    } else if ([configuredList isKindOfClass:NSString.class]) {
        NSCharacterSet *seps = [NSCharacterSet characterSetWithCharactersInString:@",\r\n;"];
        for (NSString *part in [(NSString *)configuredList componentsSeparatedByCharactersInSet:seps]) {
            NSString *norm = PLNormalizeRendezvousBase(part);
            if (norm.length && ![result containsObject:norm]) [result addObject:norm];
        }
    }
    NSString *single = PLNormalizeRendezvousBase([defaults stringForKey:@"PiuLink.RendezvousServer"]);
    if (single.length && ![result containsObject:single]) [result addObject:single];
    NSArray<NSString *> *fallback = @[
        @"https://piulink.atipiu.org:8443/piulink/",
        @"https://atipiu.org:8443/piulink/",
        @"https://47.93.41.226:8443/piulink/"
    ];
    for (NSString *base in fallback) {
        if (![result containsObject:base]) [result addObject:base];
    }
    return [result copy];
}

static inline void PLComputeAlignedNativeAutoResolution(int *outWidth, int *outHeight) {
    CGRect nativeBounds = UIScreen.mainScreen.nativeBounds;
    int rawW = (int)llround(MAX(nativeBounds.size.width, nativeBounds.size.height));
    int rawH = (int)llround(MIN(nativeBounds.size.width, nativeBounds.size.height));
    // Align to 8-pixel chroma/macroblock boundary (also strictly even; preserves 720p/1080p/1440p/4K
    // while aligning iPad 2388x1668 -> 2384x1664, 2266x1488 -> 2264x1488, 2732x2048 -> 2728x2048).
    int w = MAX(320, MIN(8192, rawW & ~7));
    int h = MAX(240, MIN(8192, rawH & ~7));
    if (outWidth) *outWidth = (w >= 320) ? w : 1920;
    if (outHeight) *outHeight = (h >= 240) ? h : 1080;
}

static inline NSString *PLHostStreamPrefsDefaultsKey(NSString *uuid) {
    NSString *clean = [uuid isKindOfClass:NSString.class]
        ? [[uuid stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet] lowercaseString]
        : nil;
    return (clean.length > 0 && clean.length <= 128 && ![clean isEqualToString:@"__global__"])
        ? [@"PiuLink.HostStreamPrefs." stringByAppendingString:clean]
        : nil;
}

- (NSString *)plActiveSettingsScopeHostUuid {
    NSString *scope = objc_getAssociatedObject(self, kPLMatteSettingsScopeAssocKey);
    if (![scope isKindOfClass:NSString.class] || !scope.length || [scope isEqualToString:@"__global__"]) {
        return nil;
    }
    TemporaryHost *host = [self plWebHost:scope];
    if (!host.uuid.length) {
        objc_setAssociatedObject(self, kPLMatteSettingsScopeAssocKey, @"__global__", OBJC_ASSOCIATION_COPY_NONATOMIC);
        return nil;
    }
    return host.uuid.lowercaseString;
}

- (void)plSetActiveSettingsScope:(id)rawScope {
    NSString *scope = [rawScope isKindOfClass:NSString.class]
        ? [rawScope stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet]
        : @"__global__";
    if (!scope.length || [scope isEqualToString:@"__global__"] || ![self plWebHost:scope]) {
        objc_setAssociatedObject(self, kPLMatteSettingsScopeAssocKey, @"__global__", OBJC_ASSOCIATION_COPY_NONATOMIC);
    } else {
        objc_setAssociatedObject(self, kPLMatteSettingsScopeAssocKey, [self plWebHost:scope].uuid, OBJC_ASSOCIATION_COPY_NONATOMIC);
    }
    [_plMatteWeb updateSettings:[self plWebSettings]];
}

- (void)plResetHostStreamPrefs:(id)rawUuid {
    TemporaryHost *host = [self plWebHost:rawUuid];
    NSString *prefsKey = PLHostStreamPrefsDefaultsKey(host.uuid ?: ([rawUuid isKindOfClass:NSString.class] ? rawUuid : nil));
    if (prefsKey.length) {
        NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
        [defaults removeObjectForKey:prefsKey];
        if (host.uuid.length) {
            [defaults removeObjectForKey:[@"PiuLink.HostVideoMode." stringByAppendingString:host.uuid.lowercaseString]];
        }
    }
    [_plMatteWeb updateSettings:[self plWebSettings]];
}

- (void)plApplyInterfaceStyle {
    UIUserInterfaceStyle style = PLPreferredInterfaceStyle();
    self.overrideUserInterfaceStyle = style;
    self.navigationController.overrideUserInterfaceStyle = style;
    _plMatteWeb.overrideUserInterfaceStyle = style;
    self.view.window.overrideUserInterfaceStyle = style;
}

- (NSDictionary *)plWebSettings {
    TemporarySettings *prefs = [[[DataManager alloc] init] getSettings];
    NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
    NSArray *codecs = @[@"auto", @"neverh265", @"forceh265", @"forceav1"];
    NSUInteger codec = prefs.preferredCodec;
    NSString *colorRange = [defaults stringForKey:@"PiuLink.ColorRange"];
    if (![@[@"auto", @"limited", @"full"] containsObject:colorRange]) colorRange = @"auto";
    BOOL pictureInPicture = [defaults objectForKey:@"PiuLink.PictureInPictureOnBackground"] == nil ||
        [defaults boolForKey:@"PiuLink.PictureInPictureOnBackground"];
    NSString *theme = [defaults stringForKey:@"PiuLink.MatteTheme"];
    if (![@[@"light", @"dark", @"system"] containsObject:theme]) theme = @"light";
    BOOL smartDisplay = [defaults objectForKey:@"PiuLink.MatteSmartDisplay"] == nil ||
        [defaults boolForKey:@"PiuLink.MatteSmartDisplay"];
    BOOL escPassthrough = [defaults objectForKey:@"PiuLink.EscPassthrough"] == nil ||
        [defaults boolForKey:@"PiuLink.EscPassthrough"];
    BOOL streamBottomBar = [defaults objectForKey:@"PiuLink.StreamBottomBar"] == nil ||
        [defaults boolForKey:@"PiuLink.StreamBottomBar"];
    BOOL streamHandleAutoDim = [defaults objectForKey:@"PiuLink.StreamHandleAutoDim"] == nil ||
        [defaults boolForKey:@"PiuLink.StreamHandleAutoDim"];
    BOOL rightDockVisible = [defaults objectForKey:@"PiuLink.RightDockVisible"] == nil ||
        [defaults boolForKey:@"PiuLink.RightDockVisible"];
    BOOL leftHandleHidden = [defaults boolForKey:@"PiuLink.LeftHandleHidden"];
    BOOL nativeMultiTouch = [defaults boolForKey:@"PiuLink.NativeMultiTouch"];
    BOOL oscRightStickMouseLook = [defaults boolForKey:@"PiuLink.OscRightStickMouseLook"];
    BOOL gyroMouseEnabled = [defaults boolForKey:@"PiuLink.GyroMouseEnabled"];
    double gyroMouseSensitivity = [defaults objectForKey:@"PiuLink.GyroMouseSensitivity"] != nil
        ? MAX(0.2, MIN(5.0, [defaults doubleForKey:@"PiuLink.GyroMouseSensitivity"]))
        : 1.5;
    BOOL gyroMouseInvertX = [defaults boolForKey:@"PiuLink.GyroMouseInvertX"];
    BOOL gyroMouseInvertY = [defaults boolForKey:@"PiuLink.GyroMouseInvertY"];
    BOOL portraitSuperScreen = [defaults boolForKey:@"PiuLink.PortraitSuperScreen"];
    BOOL holdLossQuality = [defaults objectForKey:@"PiuLink.HoldLossQuality"] == nil ||
        [defaults boolForKey:@"PiuLink.HoldLossQuality"];
    BOOL saveMeteredData = [defaults boolForKey:@"PiuLink.SaveMeteredData"];
    BOOL disableWarnings = [defaults boolForKey:@"PiuLink.DisableWarnings"];
    BOOL autoTextKeyboard = [defaults objectForKey:@"PiuLink.AutoTextKeyboard"] == nil ||
        [defaults boolForKey:@"PiuLink.AutoTextKeyboard"];
    BOOL directInviteNetwork = [defaults objectForKey:@"PiuLink.DirectInviteNetwork"] == nil ||
        [defaults boolForKey:@"PiuLink.DirectInviteNetwork"];
    NSString *touchpadSpeed = [defaults stringForKey:@"PiuLink.TouchpadSpeed"];
    if (![@[@"0.5", @"0.75", @"1.0", @"1.25", @"1.5", @"2.0", @"3.0", @"4.0"] containsObject:touchpadSpeed]) touchpadSpeed = @"1.0";
    NSInteger rawCursorScale = [defaults objectForKey:@"PiuLink.MatteCursorScale"] != nil
        ? [defaults integerForKey:@"PiuLink.MatteCursorScale"]
        : 100;
    NSInteger cursorScale = MAX(1, MIN(200, rawCursorScale));
    NSString *bottomShortcutMode = [defaults stringForKey:@"PiuLink.BottomShortcutMode"];
    if (![@[@"bottom_lifted", @"top_dock", @"off"] containsObject:bottomShortcutMode]) {
        bottomShortcutMode = streamBottomBar ? @"bottom_lifted" : @"off";
    }
    NSString *hostGamepadMode = [defaults stringForKey:@"PiuLink.HostGamepadMode"];
    if (![@[@"host", @"xbox", @"ps", @"ds4", @"ds5"] containsObject:hostGamepadMode]) hostGamepadMode = @"host";
    NSString *hostMicBackend = [defaults stringForKey:@"PiuLink.HostMicBackend"];
    if (![@[@"host", @"wasapi", @"usbip"] containsObject:hostMicBackend]) hostMicBackend = @"host";
    // "0" disables the app-managed timeout (still subject to iOS background limits).
    NSString *backgroundTimeout = [defaults stringForKey:@"PiuLink.BackgroundTimeout"];
    if (![@[@"5", @"10", @"15", @"30", @"0"] containsObject:backgroundTimeout]) backgroundTimeout = @"15";
    NSInteger bitrateModeVal = PLBitrateMode(defaults);
    NSString *autoBitrateMode = bitrateModeVal == 1 ? @"smooth" : (bitrateModeVal == 3 ? @"quality" : @"balanced");
    NSInteger audioCfg = prefs.audioConfig.integerValue;
    NSString *audioChannel = audioCfg == 8 ? @"7.1" : (audioCfg == 6 ? @"5.1" : @"2.0");
    BOOL globalAutoRes = [defaults boolForKey:@"PiuLink.AutoResolution"];
    NSInteger resW = prefs.width.integerValue;
    NSInteger resH = prefs.height.integerValue;
    if (resW < 320 || resH < 240) {
        int autoW = 1920, autoH = 1080;
        PLComputeAlignedNativeAutoResolution(&autoW, &autoH);
        resW = autoW;
        resH = autoH;
    } else {
        resW &= ~1;
        resH &= ~1;
    }
    NSString *resolution = globalAutoRes
        ? @"auto"
        : [NSString stringWithFormat:@"%ldx%ld", (long)resW, (long)resH];
    NSMutableDictionary *result = [@{
        @"settingsScope": @"__global__",
        @"hasHostOverrides": @NO,
        @"resolution": resolution,
        @"fps": prefs.framerate.stringValue ?: @"60",
        @"maxFps": @(UIScreen.mainScreen.maximumFramesPerSecond),
        @"bitrateKbps": prefs.bitrate ?: @20000,
        @"autoBitrate": @(bitrateModeVal != 0),
        @"autoBitrateMode": autoBitrateMode,
        @"defaultPort": @48989,
        @"colorRange": colorRange,
        @"audioChannel": audioChannel,
        @"smartDisplay": @(smartDisplay),
        @"portraitSuperScreen": @(portraitSuperScreen),
        @"escPassthrough": @(escPassthrough),
        @"streamBottomBar": @(streamBottomBar),
        @"bottomShortcutMode": bottomShortcutMode,
        @"streamHandleAutoDim": @(streamHandleAutoDim),
        @"rightDockVisible": @(rightDockVisible),
        @"leftHandleHidden": @(leftHandleHidden),
        @"nativeMultiTouch": @(nativeMultiTouch),
        @"oscRightStickMouseLook": @(oscRightStickMouseLook),
        @"gyroMouseEnabled": @(gyroMouseEnabled),
        @"gyroMouseSensitivity": @(gyroMouseSensitivity),
        @"gyroMouseInvertX": @(gyroMouseInvertX),
        @"gyroMouseInvertY": @(gyroMouseInvertY),
        @"trackpad": @(!prefs.absoluteTouchMode),
        @"absMouse": @(prefs.absoluteTouchMode),
        @"touchpadSpeed": touchpadSpeed,
        @"localCursor": @([defaults boolForKey:@"PiuLink.MatteLocalCursor"]),
        @"cursorScale": @(cursorScale),
        @"btMouseSupport": @(prefs.btMouseSupport),
        @"autoTextKeyboard": @(autoTextKeyboard),
        @"onscreenControls": prefs.onscreenControls ?: @0,
        @"multiController": @(prefs.multiController),
        @"swapGamepadFaceButtons": @(prefs.swapABXYButtons),
        @"hostGamepadMode": hostGamepadMode,
        @"hostMicBackend": hostMicBackend,
        @"optimizeGames": @(prefs.optimizeGames),
        @"pictureInPicture": @(pictureInPicture),
        @"backgroundTimeout": backgroundTimeout,
        @"directInviteNetwork": @(directInviteNetwork),
        @"hostAudio": @(prefs.playAudioOnPC),
        @"videoFormat": codec < codecs.count ? codecs[codec] : @"auto",
        @"hdr": @(prefs.enableHdr),
        @"framePacing": @(prefs.useFramePacing),
        @"holdLossQuality": @(holdLossQuality),
        @"saveMeteredData": @(saveMeteredData),
        @"disableWarnings": @(disableWarnings),
        @"perfOverlay": @(prefs.statsOverlay),
        @"hudMode": ([defaults stringForKey:@"PiuLink.HudMode"] ?: (prefs.statsOverlay ? @"simple" : @"off")),
        @"theme": theme,
        @"transparent": @(!PLMatteSolid()),
        @"reducedMotion": @(PLMatteReducedMotion()),
        @"version": [NSBundle.mainBundle objectForInfoDictionaryKey:@"CFBundleShortVersionString"] ?: @"",
    } mutableCopy];
    NSString *scopeUuid = [self plActiveSettingsScopeHostUuid];
    NSString *hostPrefsKey = PLHostStreamPrefsDefaultsKey(scopeUuid);
    if (scopeUuid.length && hostPrefsKey.length) {
        TemporaryHost *scopedHost = [self plWebHost:scopeUuid];
        result[@"settingsScope"] = scopedHost.uuid ?: scopeUuid;
        NSDictionary *hp = [defaults dictionaryForKey:hostPrefsKey];
        if ([hp isKindOfClass:NSDictionary.class] && hp.count > 0) {
            result[@"hasHostOverrides"] = @YES;
            for (NSString *k in hp) {
                id v = hp[k];
                if (v && ![k isEqualToString:@"width"] && ![k isEqualToString:@"height"] && ![k isEqualToString:@"autoResolution"]) {
                    result[k] = v;
                }
            }
            if ([hp[@"autoResolution"] isKindOfClass:NSNumber.class]) {
                if ([hp[@"autoResolution"] boolValue]) {
                    result[@"resolution"] = @"auto";
                } else if ([hp[@"width"] isKindOfClass:NSNumber.class] && [hp[@"height"] isKindOfClass:NSNumber.class]) {
                    result[@"resolution"] = [NSString stringWithFormat:@"%ldx%ld",
                        (long)([hp[@"width"] integerValue] & ~1),
                        (long)([hp[@"height"] integerValue] & ~1)];
                }
            } else if ([hp[@"resolution"] isKindOfClass:NSString.class]) {
                result[@"resolution"] = hp[@"resolution"];
            }
        }
    }
    return [result copy];
}

- (void)plApplyWebPref:(NSString *)key value:(id)value {
    if (![key isKindOfClass:NSString.class]) return;
    NSString *stringValue = [value isKindOfClass:NSString.class] ? (NSString *)value :
        ([value isKindOfClass:NSNumber.class] ? [(NSNumber *)value stringValue] : nil);
    if (!stringValue) return;
    NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
    BOOL flag = [value isKindOfClass:NSNumber.class] ? [(NSNumber *)value boolValue] : [stringValue isEqualToString:@"true"];

    // Per-host settings isolation: when a specific host scope is active in Matte Settings,
    // persist stream/input/audio/display preferences into PiuLink.HostStreamPrefs.<uuid>
    // without mutating global defaults or other hosts.
    NSString *scopeUuid = [self plActiveSettingsScopeHostUuid];
    NSString *hostPrefsKey = PLHostStreamPrefsDefaultsKey(scopeUuid);
    BOOL isGlobalAppearanceOnly = [@[
        @"matte_theme", @"matte_transparent", @"matte_reduced_motion", @"list_background_timeout",
        @"checkbox_gyro_mouse_enabled", @"checkbox_gyro_mouse_invert_x",
        @"checkbox_gyro_mouse_invert_y", @"float_gyro_mouse_sensitivity"
    ] containsObject:key];
    if (scopeUuid.length && hostPrefsKey.length && !isGlobalAppearanceOnly) {
        NSMutableDictionary *hp = [[defaults dictionaryForKey:hostPrefsKey] mutableCopy] ?: [NSMutableDictionary dictionary];
        if ([key isEqualToString:@"list_resolution"]) {
            NSString *trimmed = [stringValue stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
            if ([trimmed isEqualToString:@"auto"]) {
                int autoW = 1920, autoH = 1080;
                PLComputeAlignedNativeAutoResolution(&autoW, &autoH);
                hp[@"autoResolution"] = @YES;
                hp[@"resolution"] = @"auto";
                hp[@"width"] = @(autoW);
                hp[@"height"] = @(autoH);
                [defaults removeObjectForKey:[@"PiuLink.HostVideoMode." stringByAppendingString:scopeUuid]];
            } else {
                NSArray *parts = [trimmed componentsSeparatedByString:@"x"];
                if (parts.count != 2) return;
                NSCharacterSet *nonDigits = [NSCharacterSet.decimalDigitCharacterSet invertedSet];
                if ([parts[0] length] == 0 || [parts[1] length] == 0 ||
                    [parts[0] rangeOfCharacterFromSet:nonDigits].location != NSNotFound ||
                    [parts[1] rangeOfCharacterFromSet:nonDigits].location != NSNotFound) return;
                NSInteger w = [parts[0] integerValue];
                NSInteger h = [parts[1] integerValue];
                if (w < 320 || w > 8192 || h < 240 || h > 8192 || (w % 2) != 0 || (h % 2) != 0) return;
                hp[@"autoResolution"] = @NO;
                hp[@"width"] = @(w);
                hp[@"height"] = @(h);
                hp[@"resolution"] = [NSString stringWithFormat:@"%ldx%ld", (long)w, (long)h];
                [defaults removeObjectForKey:[@"PiuLink.HostVideoMode." stringByAppendingString:scopeUuid]];
            }
        } else if ([key isEqualToString:@"list_fps"]) {
            NSInteger fpsVal = stringValue.integerValue;
            if (fpsVal < 24 || fpsVal > 240) return;
            hp[@"fps"] = [NSString stringWithFormat:@"%ld", (long)fpsVal];
        } else if ([key isEqualToString:@"seekbar_bitrate_kbps"]) {
            hp[@"bitrateKbps"] = @(MAX(500, MIN(150000, stringValue.integerValue)));
        } else if ([key isEqualToString:@"checkbox_auto_bitrate"]) {
            hp[@"autoBitrate"] = @(flag);
            if (flag && ![hp[@"autoBitrateMode"] isKindOfClass:NSString.class]) hp[@"autoBitrateMode"] = @"balanced";
        } else if ([key isEqualToString:@"list_auto_bitrate_mode"]) {
            if (![@[@"smooth", @"balanced", @"quality"] containsObject:stringValue]) return;
            hp[@"autoBitrateMode"] = stringValue;
        } else if ([key isEqualToString:@"video_format"]) {
            if (![@[@"auto", @"neverh265", @"forceh265", @"forceav1"] containsObject:stringValue]) return;
            hp[@"videoFormat"] = stringValue;
        } else if ([key isEqualToString:@"list_color_range"]) {
            if (![@[@"auto", @"limited", @"full"] containsObject:stringValue]) return;
            hp[@"colorRange"] = stringValue;
        } else if ([key isEqualToString:@"list_audio_channel"]) {
            if (![@[@"2.0", @"5.1", @"7.1"] containsObject:stringValue]) return;
            hp[@"audioChannel"] = stringValue;
        } else if ([key isEqualToString:@"checkbox_smart_display"]) {
            hp[@"smartDisplay"] = @(flag);
        } else if ([key isEqualToString:@"checkbox_portrait_super_screen"]) {
            hp[@"portraitSuperScreen"] = @(flag);
        } else if ([key isEqualToString:@"checkbox_touchscreen_trackpad"]) {
            hp[@"trackpad"] = @(flag);
            hp[@"absMouse"] = @(!flag);
        } else if ([key isEqualToString:@"checkbox_absolute_mouse_mode"]) {
            hp[@"absMouse"] = @(flag);
            hp[@"trackpad"] = @(!flag);
        } else if ([key isEqualToString:@"list_touchpad_pointer_speed"]) {
            if (![@[@"0.5", @"0.75", @"1.0", @"1.25", @"1.5", @"2.0", @"3.0", @"4.0"] containsObject:stringValue]) return;
            hp[@"touchpadSpeed"] = stringValue;
        } else if ([key isEqualToString:@"checkbox_local_cursor"]) {
            hp[@"localCursor"] = @(flag);
        } else if ([key isEqualToString:@"int_cursor_scale"]) {
            NSInteger pct = MAX(1, MIN(200, stringValue.integerValue));
            hp[@"cursorScale"] = @(pct);
        } else if ([key isEqualToString:@"checkbox_bt_mouse_support"]) {
            hp[@"btMouseSupport"] = @(flag);
        } else if ([key isEqualToString:@"checkbox_auto_text_keyboard"]) {
            hp[@"autoTextKeyboard"] = @(flag);
        } else if ([key isEqualToString:@"list_onscreen_controls"]) {
            NSInteger level = stringValue.integerValue;
            if (level < 0 || level > 3) return;
            hp[@"onscreenControls"] = @(level);
        } else if ([key isEqualToString:@"checkbox_multi_controller"]) {
            hp[@"multiController"] = @(flag);
        } else if ([key isEqualToString:@"checkbox_swap_gamepad_face_buttons"]) {
            hp[@"swapGamepadFaceButtons"] = @(flag);
        } else if ([key isEqualToString:@"host_gamepad_mode"]) {
            if (![@[@"host", @"xbox", @"ps", @"ds4", @"ds5"] containsObject:stringValue]) return;
            hp[@"hostGamepadMode"] = stringValue;
        } else if ([key isEqualToString:@"host_microphone_backend"]) {
            if (![@[@"host", @"wasapi", @"usbip"] containsObject:stringValue]) return;
            hp[@"hostMicBackend"] = stringValue;
        } else if ([key isEqualToString:@"checkbox_host_audio"]) {
            hp[@"hostAudio"] = @(flag);
        } else if ([key isEqualToString:@"checkbox_enable_sops"]) {
            hp[@"optimizeGames"] = @(flag);
        } else if ([key isEqualToString:@"checkbox_enable_hdr"]) {
            hp[@"hdr"] = @(flag);
        } else if ([key isEqualToString:@"checkbox_frame_pacing"]) {
            hp[@"framePacing"] = @(flag);
        } else if ([key isEqualToString:@"checkbox_picture_in_picture"]) {
            hp[@"pictureInPicture"] = @(flag);
        } else if ([key isEqualToString:@"checkbox_hold_loss_quality"]) {
            hp[@"holdLossQuality"] = @(flag);
        } else if ([key isEqualToString:@"checkbox_save_metered_data"]) {
            hp[@"saveMeteredData"] = @(flag);
        } else if ([key isEqualToString:@"checkbox_disable_warnings"]) {
            hp[@"disableWarnings"] = @(flag);
        } else if ([key isEqualToString:@"checkbox_esc_passthrough"]) {
            hp[@"escPassthrough"] = @(flag);
        } else if ([key isEqualToString:@"checkbox_stream_bottom_bar"]) {
            hp[@"streamBottomBar"] = @(flag);
            NSString *curMode = [hp[@"bottomShortcutMode"] isKindOfClass:NSString.class] ? hp[@"bottomShortcutMode"] : @"bottom_lifted";
            hp[@"bottomShortcutMode"] = flag ? ([curMode isEqualToString:@"top_dock"] ? @"top_dock" : @"bottom_lifted") : @"off";
        } else if ([key isEqualToString:@"bottom_shortcut_mode"]) {
            if (![@[@"bottom_lifted", @"top_dock", @"off"] containsObject:stringValue]) return;
            hp[@"bottomShortcutMode"] = stringValue;
            hp[@"streamBottomBar"] = @(![stringValue isEqualToString:@"off"]);
        } else if ([key isEqualToString:@"checkbox_stream_handle_auto_dim"]) {
            hp[@"streamHandleAutoDim"] = @(flag);
        } else if ([key isEqualToString:@"checkbox_right_dock_visible"]) {
            hp[@"rightDockVisible"] = @(flag);
        } else if ([key isEqualToString:@"checkbox_left_handle_hidden"]) {
            hp[@"leftHandleHidden"] = @(flag);
        } else if ([key isEqualToString:@"checkbox_native_multi_touch"]) {
            hp[@"nativeMultiTouch"] = @(flag);
        } else if ([key isEqualToString:@"checkbox_osc_right_stick_mouse_look"]) {
            hp[@"oscRightStickMouseLook"] = @(flag);
        } else if ([key isEqualToString:@"checkbox_direct_invite_network"]) {
            hp[@"directInviteNetwork"] = @(flag);
        } else if ([key isEqualToString:@"checkbox_enable_perf_overlay"]) {
            hp[@"perfOverlay"] = @(flag);
            NSString *prevMode = [hp[@"hudMode"] isKindOfClass:NSString.class] ? hp[@"hudMode"] : nil;
            hp[@"hudMode"] = flag ? (([prevMode isEqualToString:@"detailed"] || [prevMode isEqualToString:@"simple"]) ? prevMode : @"simple") : @"off";
        } else if ([key isEqualToString:@"list_hud_mode"]) {
            NSString *mode = ([stringValue isEqualToString:@"detailed"] || [stringValue isEqualToString:@"simple"]) ? stringValue : @"off";
            hp[@"hudMode"] = mode;
            hp[@"perfOverlay"] = @(![mode isEqualToString:@"off"]);
        } else {
            return;
        }
        [defaults setObject:hp forKey:hostPrefsKey];
        [_plMatteWeb updateSettings:[self plWebSettings]];
        return;
    }
    NSDictionary *booleans = @{
        @"matte_transparent": PLMatteSolidPreference,
        @"matte_reduced_motion": PLMatteReducedMotionPreference,
        @"checkbox_smart_display": @"PiuLink.MatteSmartDisplay",
        @"checkbox_portrait_super_screen": @"PiuLink.PortraitSuperScreen",
        @"checkbox_esc_passthrough": @"PiuLink.EscPassthrough",
        @"checkbox_stream_bottom_bar": @"PiuLink.StreamBottomBar",
        @"checkbox_stream_handle_auto_dim": @"PiuLink.StreamHandleAutoDim",
        @"checkbox_right_dock_visible": @"PiuLink.RightDockVisible",
        @"checkbox_left_handle_hidden": @"PiuLink.LeftHandleHidden",
        @"checkbox_native_multi_touch": @"PiuLink.NativeMultiTouch",
        @"checkbox_osc_right_stick_mouse_look": @"PiuLink.OscRightStickMouseLook",
        @"checkbox_gyro_mouse_enabled": @"PiuLink.GyroMouseEnabled",
        @"checkbox_gyro_mouse_invert_x": @"PiuLink.GyroMouseInvertX",
        @"checkbox_gyro_mouse_invert_y": @"PiuLink.GyroMouseInvertY",
        @"checkbox_local_cursor": @"PiuLink.MatteLocalCursor",
        @"checkbox_picture_in_picture": @"PiuLink.PictureInPictureOnBackground",
        @"checkbox_hold_loss_quality": @"PiuLink.HoldLossQuality",
        @"checkbox_save_metered_data": @"PiuLink.SaveMeteredData",
        @"checkbox_disable_warnings": @"PiuLink.DisableWarnings",
        @"checkbox_auto_text_keyboard": @"PiuLink.AutoTextKeyboard",
        @"checkbox_direct_invite_network": @"PiuLink.DirectInviteNetwork",
    };
    NSString *preference = booleans[key];
    if (preference) {
        [defaults setBool:[key isEqualToString:@"matte_transparent"] ? !flag : flag forKey:preference];
        if ([key isEqualToString:@"checkbox_stream_bottom_bar"]) {
            NSString *curMode = [defaults stringForKey:@"PiuLink.BottomShortcutMode"];
            [defaults setObject:(flag ? ([curMode isEqualToString:@"top_dock"] ? @"top_dock" : @"bottom_lifted") : @"off")
                         forKey:@"PiuLink.BottomShortcutMode"];
        }
        [_plHomeBackdrop refreshAppearance];
        [_plMatteWeb updateSettings:[self plWebSettings]];
        return;
    }
    if ([key isEqualToString:@"bottom_shortcut_mode"]) {
        if (![@[@"bottom_lifted", @"top_dock", @"off"] containsObject:stringValue]) return;
        [defaults setObject:stringValue forKey:@"PiuLink.BottomShortcutMode"];
        [defaults setBool:![stringValue isEqualToString:@"off"] forKey:@"PiuLink.StreamBottomBar"];
        [_plMatteWeb updateSettings:[self plWebSettings]];
        return;
    }
    if ([key isEqualToString:@"list_touchpad_pointer_speed"]) {
        if (![@[@"0.5", @"0.75", @"1.0", @"1.25", @"1.5", @"2.0", @"3.0", @"4.0"] containsObject:stringValue]) return;
        [defaults setObject:stringValue forKey:@"PiuLink.TouchpadSpeed"];
        NSInteger percent = (NSInteger)llround([stringValue doubleValue] * 100.0);
        if (percent > 0) [defaults setInteger:percent forKey:@"PiuLinkTouchpadPointerSpeed"];
        [_plMatteWeb updateSettings:[self plWebSettings]];
        return;
    }
    if ([key isEqualToString:@"int_cursor_scale"]) {
        NSInteger pct = MAX(1, MIN(200, stringValue.integerValue));
        [defaults setInteger:pct forKey:@"PiuLink.MatteCursorScale"];
        [_plMatteWeb updateSettings:[self plWebSettings]];
        return;
    }
    if ([key isEqualToString:@"float_gyro_mouse_sensitivity"]) {
        NSString *trimmed = [stringValue stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
        double parsed = 1.5;
        NSScanner *scanner = [NSScanner scannerWithString:trimmed];
        if (!trimmed.length || ![scanner scanDouble:&parsed] || !scanner.isAtEnd || isnan(parsed) || isinf(parsed)) {
            parsed = 1.5;
        }
        double sens = MAX(0.2, MIN(5.0, parsed));
        [defaults setDouble:sens forKey:@"PiuLink.GyroMouseSensitivity"];
        [_plMatteWeb updateSettings:[self plWebSettings]];
        return;
    }
    if ([key isEqualToString:@"host_gamepad_mode"]) {
        if (![@[@"host", @"xbox", @"ps", @"ds4", @"ds5"] containsObject:stringValue]) return;
        [defaults setObject:stringValue forKey:@"PiuLink.HostGamepadMode"];
        // Remember when the global setting became explicit without deleting saved choices.
        [defaults setDouble:NSDate.date.timeIntervalSince1970 forKey:@"PiuLink.HostGamepadModeUpdated"];
        [_plMatteWeb updateSettings:[self plWebSettings]];
        return;
    }
    if ([key isEqualToString:@"host_microphone_backend"]) {
        if (![@[@"host", @"wasapi", @"usbip"] containsObject:stringValue]) return;
        [defaults setObject:stringValue forKey:@"PiuLink.HostMicBackend"];
        [_plMatteWeb updateSettings:[self plWebSettings]];
        return;
    }
    if ([key isEqualToString:@"list_background_timeout"]) {
        // "0" disables the app-managed timeout (still subject to iOS background limits).
        if (![@[@"5", @"10", @"15", @"30", @"0"] containsObject:stringValue]) return;
        [defaults setObject:stringValue forKey:@"PiuLink.BackgroundTimeout"];
        [_plMatteWeb updateSettings:[self plWebSettings]];
        return;
    }
    if ([key isEqualToString:@"matte_theme"]) {
        if (![@[@"light", @"dark", @"system"] containsObject:stringValue]) return;
        [defaults setObject:stringValue forKey:@"PiuLink.MatteTheme"];
        [self plApplyInterfaceStyle];
        [_plHomeBackdrop refreshAppearance];
        [_plMatteWeb updateSettings:[self plWebSettings]];
        return;
    }
    if ([key isEqualToString:@"list_color_range"]) {
        if (![@[@"auto", @"limited", @"full"] containsObject:stringValue]) return;
        [defaults setObject:stringValue forKey:@"PiuLink.ColorRange"];
        [_plMatteWeb updateSettings:[self plWebSettings]];
        return;
    }
    if ([key isEqualToString:@"checkbox_auto_bitrate"]) {
        if (flag && PLBitrateMode(defaults) == 0) [defaults setInteger:2 forKey:PLBitrateModePreference];
        else if (!flag) [defaults setInteger:0 forKey:PLBitrateModePreference];
        [_plMatteWeb updateSettings:[self plWebSettings]];
        return;
    }
    if ([key isEqualToString:@"list_auto_bitrate_mode"]) {
        NSInteger mode = 0;
        if ([stringValue isEqualToString:@"smooth"]) mode = 1;
        else if ([stringValue isEqualToString:@"balanced"]) mode = 2;
        else if ([stringValue isEqualToString:@"quality"]) mode = 3;
        if (mode == 0) return;
        [defaults setInteger:mode forKey:PLBitrateModePreference];
        [_plMatteWeb updateSettings:[self plWebSettings]];
        return;
    }
    DataManager *data = [DataManager new];
    TemporarySettings *prefs = [data getSettings];
    if ([key isEqualToString:@"list_resolution"]) {
        NSString *trimmed = [stringValue stringByTrimmingCharactersInSet:[NSCharacterSet whitespaceAndNewlineCharacterSet]];
        if ([trimmed isEqualToString:@"auto"]) {
            int autoW = 1920, autoH = 1080;
            PLComputeAlignedNativeAutoResolution(&autoW, &autoH);
            [defaults setBool:YES forKey:@"PiuLink.AutoResolution"];
            prefs.width = @(autoW);
            prefs.height = @(autoH);
            for (NSString *prefKey in defaults.dictionaryRepresentation.allKeys) {
                if ([prefKey hasPrefix:@"PiuLink.HostVideoMode."]) {
                    [defaults removeObjectForKey:prefKey];
                }
            }
        } else {
            NSArray *parts = [trimmed componentsSeparatedByString:@"x"];
            if (parts.count != 2) return;
            NSCharacterSet *nonDigits = [[NSCharacterSet decimalDigitCharacterSet] invertedSet];
            if ([parts[0] length] == 0 || [parts[1] length] == 0 ||
                [parts[0] rangeOfCharacterFromSet:nonDigits].location != NSNotFound ||
                [parts[1] rangeOfCharacterFromSet:nonDigits].location != NSNotFound) return;
            NSInteger w = [parts[0] integerValue];
            NSInteger h = [parts[1] integerValue];
            if (w < 320 || w > 8192 || h < 240 || h > 8192 || (w % 2) != 0 || (h % 2) != 0) return;
            [defaults setBool:NO forKey:@"PiuLink.AutoResolution"];
            prefs.width = @(w);
            prefs.height = @(h);
        }
    } else if ([key isEqualToString:@"list_audio_channel"]) {
        if ([stringValue isEqualToString:@"2.0"]) prefs.audioConfig = @2;
        else if ([stringValue isEqualToString:@"5.1"]) prefs.audioConfig = @6;
        else if ([stringValue isEqualToString:@"7.1"]) prefs.audioConfig = @8;
        else return;
    } else if ([key isEqualToString:@"list_fps"]) {
        NSInteger fpsVal = stringValue.integerValue;
        if (fpsVal < 24 || fpsVal > 240) return;
        // Do not clamp to internal screen max FPS so 120Hz external displays and high-FPS hosts work.
        prefs.framerate = @(fpsVal);
    } else if ([key isEqualToString:@"seekbar_bitrate_kbps"]) {
        prefs.bitrate = @(MAX(500, MIN(150000, stringValue.integerValue)));
    } else if ([key isEqualToString:@"video_format"]) {
        NSArray *codecs = @[@"auto", @"neverh265", @"forceh265", @"forceav1"];
        NSUInteger index = [codecs indexOfObject:stringValue];
        if (index == NSNotFound) return;
        prefs.preferredCodec = (int)index;
    } else if ([key isEqualToString:@"checkbox_touchscreen_trackpad"]) prefs.absoluteTouchMode = !flag;
    else if ([key isEqualToString:@"checkbox_absolute_mouse_mode"]) prefs.absoluteTouchMode = flag;
    else if ([key isEqualToString:@"checkbox_bt_mouse_support"]) prefs.btMouseSupport = flag;
    else if ([key isEqualToString:@"checkbox_multi_controller"]) prefs.multiController = flag;
    else if ([key isEqualToString:@"list_onscreen_controls"]) {
        NSInteger level = stringValue.integerValue;
        if (level < 0 || level > 3) return;
        prefs.onscreenControls = @(level);
    } else if ([key isEqualToString:@"checkbox_swap_gamepad_face_buttons"]) prefs.swapABXYButtons = flag;
    else if ([key isEqualToString:@"checkbox_host_audio"]) prefs.playAudioOnPC = flag;
    else if ([key isEqualToString:@"checkbox_enable_sops"]) prefs.optimizeGames = flag;
    else if ([key isEqualToString:@"checkbox_enable_hdr"]) prefs.enableHdr = flag;
    else if ([key isEqualToString:@"checkbox_frame_pacing"]) prefs.useFramePacing = flag;
    else if ([key isEqualToString:@"checkbox_enable_perf_overlay"]) {
        prefs.statsOverlay = flag;
        NSString *prevMode = [defaults stringForKey:@"PiuLink.HudMode"];
        NSString *nextMode = flag ? (([prevMode isEqualToString:@"detailed"] || [prevMode isEqualToString:@"simple"]) ? prevMode : @"simple") : @"off";
        [defaults setObject:nextMode forKey:@"PiuLink.HudMode"];
    } else if ([key isEqualToString:@"list_hud_mode"]) {
        NSString *mode = ([stringValue isEqualToString:@"detailed"] || [stringValue isEqualToString:@"simple"])
            ? stringValue : @"off";
        [defaults setObject:mode forKey:@"PiuLink.HudMode"];
        prefs.statsOverlay = ![mode isEqualToString:@"off"];
    }
    else {
#ifdef DEBUG
        NSLog(@"PLMatteWeb: ignored unknown pref key %@", key);
#endif
        return;
    }

    [data saveSettingsWithBitrate:prefs.bitrate.integerValue framerate:prefs.framerate.integerValue
        height:prefs.height.integerValue width:prefs.width.integerValue audioConfig:prefs.audioConfig.integerValue
        onscreenControls:prefs.onscreenControls.integerValue optimizeGames:prefs.optimizeGames multiController:prefs.multiController
        swapABXYButtons:prefs.swapABXYButtons audioOnPC:prefs.playAudioOnPC preferredCodec:prefs.preferredCodec
        useFramePacing:prefs.useFramePacing enableHdr:prefs.enableHdr btMouseSupport:prefs.btMouseSupport
        absoluteTouchMode:prefs.absoluteTouchMode statsOverlay:prefs.statsOverlay];
    [_plMatteWeb updateSettings:[self plWebSettings]];
}

- (TemporaryHost *)plWebHost:(id)uuid {
    if (![uuid isKindOfClass:NSString.class] || ![uuid length] || [uuid length] > 128) return nil;
    @synchronized (hostList) {
        for (TemporaryHost *host in hostList) if ([host.uuid caseInsensitiveCompare:uuid] == NSOrderedSame) return host;
    }
    return nil;
}

- (void)plPublishWebHosts:(NSArray<TemporaryHost *> *)hosts {
    if (!_plMatteWeb) return;
#if TARGET_OS_SIMULATOR && DEBUG
    NSString *fixture = NSProcessInfo.processInfo.environment[@"PIULINK_MATTE_QA_FIXTURE"];
    if (fixture.length) {
        id devices = [NSJSONSerialization JSONObjectWithData:[fixture dataUsingEncoding:NSUTF8StringEncoding]
            options:0 error:nil];
        if ([devices isKindOfClass:NSArray.class]) { [_plMatteWeb updateComputers:devices]; return; }
    }
#endif
    NSMutableArray *rows = [NSMutableArray arrayWithCapacity:hosts.count];
    for (TemporaryHost *host in hosts) {
        if (!host.uuid.length || host.uuid.length > 128) continue;
        NSString *status = host.state == StateOnline ? @"ONLINE" : host.state == StateUnknown ? @"UNKNOWN" : @"OFFLINE";
        NSString *invite = [PiuLinkInvite savedLink:host.uuid];
        [rows addObject:@{
            @"uuid": host.uuid,
            @"name": host.name ?: @"",
            @"remark": PLHostRemark(host) ?: @"",
            @"activeAddress": host.activeAddress ?: @"",
            @"online": @(host.state == StateOnline),
            @"state": status,
            @"paired": @(host.pairState == PairStatePaired),
            @"hasCert": @(host.serverCert.length > 0),
            @"hasInvite": @(invite.length && ![PiuLinkInvite isLANOnly:invite]),
            @"runningGameId": @(host.currentGame.integerValue),
        }];
    }
    [_plMatteWeb updateComputers:rows];
    if (_plHostToReveal.length) {
        BOOL hasReveal = NO;
        for (NSDictionary *row in rows) {
            NSString *rowUuid = row[@"uuid"];
            if ([rowUuid isKindOfClass:NSString.class] && [rowUuid caseInsensitiveCompare:_plHostToReveal] == NSOrderedSame) {
                hasReveal = YES;
                break;
            }
        }
        if (hasReveal) {
            [_plMatteWeb selectComputer:_plHostToReveal];
            if ([_plMatteWeb usesPage]) _plHostToReveal = nil;
        }
    }
}

- (void)plWebCancelConnection {
    if (!_plWebRouteAttempt && !_plWebConnectID.length && !_awaitingAccess && !_plWebAccessAnswer) return;
    PLDeviceAccessAnswer pendingAnswer = _plWebAccessAnswer;
    _plWebAccessAnswer = nil;
    if (pendingAnswer) pendingAnswer(nil, NO, YES);
    [self plFinishWebConnection];
    _plWebAccessAttempt = nil;
    _awaitingAccess = NO;
    _plResolvingRoute = NO;
    ++_plWebRouteGeneration;
    [_discMan startDiscovery];
    [self hideLoadingFrame:^{ [self showHostSelectionView]; }];
}

- (void)plFinishWebConnection {
    NSProgress *attempt = _plWebRouteAttempt;
    _plWebRouteAttempt = nil;
    if (attempt) {
        [attempt cancel];
        _plResolvingRoute = NO;
        ++_plWebRouteGeneration;
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
            [PiuLinkInvite closeForAttempt:attempt];
        });
    }
    if (_plWebAccessAttempt && (!attempt || _plWebAccessAttempt == attempt)) {
        _plWebAccessAttempt = nil;
        _awaitingAccess = NO;
    }
    if (!_plWebConnectID.length) {
        [PLDeviceAccess setPendingPassword:nil forHostId:nil];
        return;
    }
    NSString *closingConnectID = _plWebConnectID;
    _plWebConnectID = nil;
    _plWebAccessAnswer = nil;
    [PLDeviceAccess setPendingPassword:nil forHostId:closingConnectID];
    [PLDeviceAccess setPendingPassword:nil forHostId:nil];
    [_plMatteWeb updatePairing:@{@"type":@"dismiss"}];
    [_plMatteWeb updateConnecting:NO message:nil hostID:nil];
}

- (void)plCompleteWebConnection {
    NSProgress *attempt = _plWebRouteAttempt;
    [PiuLinkInvite completeAttempt:attempt];
    _plWebRouteAttempt = nil;
    if (_plWebAccessAttempt && (!attempt || _plWebAccessAttempt == attempt)) {
        _plWebAccessAttempt = nil;
        _awaitingAccess = NO;
    }
    [self plFinishWebConnection];
}

- (PLDeviceAccessChallenge)plWebAccessChallengeForHost:(TemporaryHost *)host {
    if (![_plMatteWeb usesPage] || [_plWebConnectID caseInsensitiveCompare:host.uuid] != NSOrderedSame) return nil;
    NSProgress *attempt = _plWebRouteAttempt;
    __weak typeof(self) weakSelf = self;
    return ^(NSString *detail, PLDeviceAccessAnswer answer) {
        MainFrameViewController *owner = weakSelf;
        if (!owner || attempt.cancelled || owner->_plWebRouteAttempt != attempt || host != owner->_selectedHost) {
            if (answer) answer(nil, NO, YES);
            return;
        }
        NSDictionary *structured = nil;
        if (detail.length && [detail hasPrefix:@"{"]) {
            id parsed = [NSJSONSerialization JSONObjectWithData:[detail dataUsingEncoding:NSUTF8StringEncoding]
                options:0 error:nil];
            if ([parsed isKindOfClass:NSDictionary.class] && [parsed[@"plMatte"] boolValue]) {
                structured = parsed;
            }
        }
        if ([structured[@"type"] isEqualToString:@"dismiss"]) {
            owner->_plWebAccessAnswer = nil;
            [owner->_plMatteWeb updatePairing:@{@"type":@"dismiss"}];
            return;
        }
        if (answer) {
            owner->_plWebAccessAnswer = answer;
        }
        NSString *fingerprint = [structured[@"fingerprint"] isKindOfClass:NSString.class] ? structured[@"fingerprint"] : @"";
        if (!fingerprint.length) {
            NSString *link = [PiuLinkInvite savedLink:host.uuid];
            NSString *key = host.serverCert.length ? MobileCertificatePin(host.serverCert, nil) :
                (link.length ? MobileParseAccessInvite(link, nil).hostKey : nil);
            if (key.length) fingerprint = [key substringToIndex:MIN((NSUInteger)16, key.length)];
        }
        NSString *mode = @"access";
        NSString *statusText = @"";
        NSString *errorText = @"";
        BOOL waitingHost = YES;
        BOOL busy = NO;
        BOOL clearPassword = NO;
        if (structured) {
            if ([structured[@"mode"] isKindOfClass:NSString.class] && [structured[@"mode"] length]) {
                mode = structured[@"mode"];
            }
            statusText = [structured[@"statusText"] isKindOfClass:NSString.class] ? structured[@"statusText"] : @"";
            errorText = [structured[@"error"] isKindOfClass:NSString.class] ? structured[@"error"] : @"";
            waitingHost = structured[@"waitingHost"] == nil || [structured[@"waitingHost"] boolValue];
            busy = [structured[@"busy"] boolValue];
            clearPassword = [structured[@"clearPassword"] boolValue];
        } else {
            NSString *defaultPrompt = @"输入连接密码，或请电脑主人授权。";
            errorText = (detail.length && ![detail isEqualToString:defaultPrompt]) ? detail : @"";
        }
        NSString *hostTitle = PLHostDisplayName(host) ?: @"连接确认";
        NSString *pendingRemotePwd = (![mode isEqualToString:@"connecting"] && !errorText.length && !busy && answer)
            ? [PLDeviceAccess consumePendingPasswordForHostId:host.uuid]
            : nil;
        if (pendingRemotePwd.length > 0) {
            [owner->_plMatteWeb updatePairing:@{
                @"mode": mode,
                @"title": hostTitle,
                @"hostName": hostTitle,
                @"fingerprint": fingerprint ?: @"",
                @"statusText": @"正在使用输入的密码验证连接…",
                @"expectedUuid": host.uuid ?: @"",
                @"waitingHost": @(waitingHost),
                @"busy": @(YES),
                @"clearPassword": @(NO),
                @"error": @"",
            }];
            answer(pendingRemotePwd, NO, NO);
            return;
        }
        [owner->_plMatteWeb updatePairing:@{
            @"mode": mode,
            @"title": hostTitle,
            @"hostName": hostTitle,
            @"fingerprint": fingerprint ?: @"",
            @"statusText": statusText ?: @"",
            @"expectedUuid": host.uuid ?: @"",
            @"waitingHost": @(waitingHost),
            @"busy": @(busy),
            @"clearPassword": @(clearPassword),
            @"error": errorText ?: @"",
        }];
    };
}

- (void)plRespondToWebAccess:(NSString *)command args:(NSArray *)args {
    PLDeviceAccessAnswer answer = _plWebAccessAnswer;
    if (!answer) return;
    BOOL approval = [command isEqualToString:@"requestOwnerApproval"];
    id password = args.firstObject;
    BOOL hasRememberArg = [command isEqualToString:@"submitAccessPasswordWithRemember"] && args.count >= 2;
    BOOL remember = hasRememberArg && [args[1] isKindOfClass:NSNumber.class] && [args[1] boolValue];
    if (!approval) {
        if (![password isKindOfClass:NSString.class] || ![password length]) return;
        if (((NSString *)password).length > 256) {
            [_plMatteWeb toast:@"连接密码长度不能超过 256 个字符。"];
            return;
        }
        if (_plWebConnectID.length) {
            if (remember) {
                [PLDeviceAccess setPendingRememberPassword:(NSString *)password forHostID:_plWebConnectID];
            } else {
                [PLDeviceAccess setPendingRememberPassword:nil forHostID:_plWebConnectID];
                if (hasRememberArg) {
                    [PLDeviceAccess clearRememberedPasswordForHostID:_plWebConnectID];
                }
            }
        }
    }
    // Keep _plWebAccessAnswer active while waiting for Host approval or retrying passwords;
    // it is cleared only on cancel, dismiss, or connection completion.
    answer(approval ? nil : password, approval, NO);
}

- (void)plWebConnectOnlineHost:(TemporaryHost *)host {
    _plPrivacyDisplayID = nil;
    _plWebConnectID = host.uuid;
    _plDesktopHostID = host.uuid;
    [_plMatteWeb updateConnecting:YES message:@"正在连接…" hostID:host.uuid];
    BOOL hostBusy = host.currentGame.length && ![host.currentGame isEqualToString:@"0"];
    BOOL pairedHost = host.pairState == PairStatePaired && host.serverCert.length > 0;
    BOOL smartDisplayEnabled = [NSUserDefaults.standardUserDefaults objectForKey:@"PiuLink.MatteSmartDisplay"] == nil ||
        [NSUserDefaults.standardUserDefaults boolForKey:@"PiuLink.MatteSmartDisplay"];
    if (smartDisplayEnabled && pairedHost && !hostBusy) {
        if ([self plCanChooseDisplayForHost:host]) {
            [self plShowPrivacyScreenForHost:host source:_plMatteWeb];
            return;
        }
        [_plMatteWeb toast:@"当前主机不支持隔离隐私桌面，已切换为普通桌面连接。"];
    }
    [self hostClicked:host view:_plMatteWeb];
}

- (void)plWebConnectHost:(TemporaryHost *)host p2pOnly:(BOOL)p2pOnly {
    if (_plResolvingRoute || _plWebConnectID.length) return;
    NSProgress *attempt = [NSProgress progressWithTotalUnitCount:0];
    _plWebRouteAttempt = attempt;
    if (p2pOnly) {
        _plWebConnectID = host.uuid;
        [_plMatteWeb updateConnecting:YES message:@"正在建立 P2P 连接…" hostID:host.uuid];
        [self plConnectHost:host usingRoute:nil p2pOnly:YES];
        return;
    }
    if ([_discMan canRecoverLANRouteForHost:host]) {
        _plWebConnectID = host.uuid;
        [_plMatteWeb updateConnecting:YES message:@"正在检查连接…" hostID:host.uuid];
        if (host.state != StateOnline && host.mac.length && ![host.mac isEqualToString:@"00:00:00:00:00:00"]) {
            dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{ [WakeOnLanManager wakeHost:host]; });
        }
        __weak typeof(self) weakSelf = self;
        [_discMan recoverLANRouteForHost:host attempt:attempt completion:^(BOOL reachable) {
            MainFrameViewController *owner = weakSelf;
            if (!owner || attempt.cancelled || owner->_plWebRouteAttempt != attempt) return;
            if (reachable) {
                [owner plWebConnectOnlineHost:host];
            } else {
                NSString *invite = [PiuLinkInvite savedLink:host.uuid];
                if (invite.length && ![PiuLinkInvite isLANOnly:invite]) {
                    [owner->_plMatteWeb updateConnecting:YES message:@"正在建立 P2P 连接…" hostID:host.uuid];
                    [owner plConnectHost:host usingRoute:nil p2pOnly:YES];
                } else {
                    PLConnectionFailureDetail(@"resolve", @"unreachable", @"LanRouteRecoveryFailed", 0, -1, 0);
                    [owner plFinishWebConnection];
                    [owner->_plMatteWeb toast:@"未收到已配对主机的有效响应。"];
                }
            }
        }];
        return;
    }
    NSString *savedInvite = [PiuLinkInvite savedLink:host.uuid];
    NSString *active = host.activeAddress.length ? host.activeAddress : host.address;
    NSString *route = active.length ? [Utils addressPortStringToAddress:active].lowercaseString : nil;
    // StateOnline can survive suspension or a network handoff. Rediscovery probes the
    // borrowed relay with serverinfo, retiring and replacing only the stale generation.
    BOOL verifyTunnel = savedInvite.length && (![route length] || [route hasPrefix:@"127."] ||
        [route isEqualToString:@"::1"] || [route isEqualToString:@"localhost"]);
    if (host.state == StateOnline && !verifyTunnel) {
        [self plWebConnectOnlineHost:host];
        return;
    }

    BOOL canWake = host.state != StateOnline && host.mac.length && ![host.mac isEqualToString:@"00:00:00:00:00:00"];
    if (canWake) dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{ [WakeOnLanManager wakeHost:host]; });
    NSString *address = savedInvite.length ? savedInvite : (host.activeAddress ?: host.localAddress ?: host.address);
    if (!address.length) {
        [self plFinishWebConnection];
        [_plMatteWeb toast:canWake ? @"已请求唤醒电脑。设备没有保存的连接路线。" : @"没有可用的连接路线。"];
        return;
    }

    NSString *expectedID = [host.uuid copy];
    _plWebConnectID = expectedID;
    NSUInteger generation = ++_plWebRouteGeneration;
    [_plMatteWeb updateConnecting:YES message:(canWake ? @"正在唤醒并检查连接…" : @"正在检查连接…") hostID:expectedID];

    __weak typeof(self) weakSelf = self;
    DiscoveryManager *discovery = _discMan;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        [discovery discoverHost:address expectedHostID:expectedID attempt:attempt withCallback:^(TemporaryHost *found, NSString *error) {
            dispatch_async(dispatch_get_main_queue(), ^{
                MainFrameViewController *owner = weakSelf;
                if (!owner || attempt.cancelled || generation != owner->_plWebRouteGeneration ||
                    owner->_plWebRouteAttempt != attempt) return;
                if (!found.uuid.length || [expectedID caseInsensitiveCompare:found.uuid] != NSOrderedSame) {
                    PLConnectionFailureDetail(@"host", found ? @"rejected" : @"unreachable",
                        found ? @"HostIdMismatch" : @"HostDiscoverFailed", 0, -1, 0);
                    [owner plFinishWebConnection];
                    [owner->_plMatteWeb toast:found ? @"保存的路线返回了另一台主机。" : error ?: @"未收到有效的主机响应。"];
                    return;
                }
                if (found.activeAddress.length) {
                    host.activeAddress = found.activeAddress;
                }
                if (found.localAddress.length) {
                    host.localAddress = found.localAddress;
                }
                if (found.httpsPort) {
                    host.httpsPort = found.httpsPort;
                }
                host.state = StateOnline;
                [owner updateHosts];
                [owner plWebConnectOnlineHost:host];
            });
        }];
    });
}

- (void)plWebLoadApps:(TemporaryHost *)host request:(id)request {
    if (![request isKindOfClass:NSString.class] || ![request length] || [request length] > 80) return;
    if (!_plWebAppsRequests) _plWebAppsRequests = [NSMutableDictionary dictionary];
    _plWebAppsRequests[host.uuid] = [request copy];
    if (host.state != StateOnline || host.pairState != PairStatePaired || !host.serverCert.length) {
        [_plMatteWeb updateApps:@{@"uuid":host.uuid, @"request":request, @"error":@"请先配对并连接这台电脑。"}];
        return;
    }
    __weak typeof(self) weakSelf = self;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        AppListResponse *response = [ConnectionHelper getAppListForHost:host];
        dispatch_async(dispatch_get_main_queue(), ^{
            MainFrameViewController *owner = weakSelf;
            if (!owner || ![owner->_plWebAppsRequests[host.uuid] isEqualToString:request]) return;
            [owner->_plWebAppsRequests removeObjectForKey:host.uuid];
            if ([owner plWebHost:host.uuid] != host) {
                [owner->_plMatteWeb updateApps:@{@"uuid":host.uuid, @"request":request, @"error":@"主机已更新，请重试。"}];
                return;
            }
            if (![response isStatusOk] || ![response getAppList]) {
                PLConnectionFailureDetail(@"host", @"protocol", @"AppListFailed", 0, -1, (int)response.statusCode);
                [owner->_plMatteWeb updateApps:@{@"uuid":host.uuid, @"request":request, @"error":response.statusMessage ?: @"无法读取应用列表。"}];
                return;
            }
            [owner updateApplist:[response getAppList] forHost:host];
            NSMutableArray *items = [NSMutableArray array];
            for (TemporaryApp *app in [host.appList.allObjects sortedArrayUsingSelector:@selector(compareName:)]) {
                if (app.hidden || app.id.integerValue <= 0) continue;
                BOOL isDesktop = [app.name caseInsensitiveCompare:@"Desktop"] == NSOrderedSame ||
                    [app.name isEqualToString:@"桌面"];
                [items addObject:@{@"id":@(app.id.integerValue), @"name":app.name ?: @"",
                    @"hdr":@(app.hdrSupported), @"running":@([app.id isEqualToString:host.currentGame]),
                    @"desktop":@(isDesktop)}];
            }
            [owner->_plMatteWeb updateApps:@{@"uuid":host.uuid, @"request":request, @"items":items}];
        });
    });
}

- (void)plWebCheckHost:(TemporaryHost *)host {
    NSString *route = host.activeAddress ?: host.localAddress ?: host.address;
    NSString *uuid = host.uuid;
    if (!route.length) { [_plMatteWeb toast:@"没有可检测的连接路线。"]; return; }
    __weak typeof(self) weakSelf = self;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        HttpManager *http = [[HttpManager alloc] initWithAddress:route httpsPort:host.httpsPort serverCert:host.serverCert];
        ServerInfoResponse *response = [ServerInfoResponse new];
        [http executeRequestSynchronously:[HttpRequest requestForResponse:response withUrlRequest:[http newHttpServerInfoRequest:true]]];
        NSString *identity = [[response getStringTag:TAG_UNIQUE_ID] trim];
        NSString *message = ![response isStatusOk] || !identity.length ? @"未收到有效的主机响应。" :
            ([identity caseInsensitiveCompare:uuid] == NSOrderedSame ? @"主机已响应，标识与所选主机一致。" : @"响应的主机与所选主机不符。");
        dispatch_async(dispatch_get_main_queue(), ^{
            MainFrameViewController *owner = weakSelf;
            if (owner) [owner->_plMatteWeb toast:message];
        });
    });
}

- (void)plWebDiscoverEnteredHost:(NSString *)route {
    [self plWebDiscoverEnteredHost:route autoConnect:NO];
}

- (void)plWebDiscoverEnteredHost:(NSString *)route autoConnect:(BOOL)autoConnect {
    if (!route.length || _plResolvingRoute || _plWebConnectID.length) {
        if (autoConnect) {
            [PLDeviceAccess setPendingPassword:nil forHostId:nil];
            NSString *msg = !route.length ? @"请输入有效的 9 位远程代码、IP 或邀请链接" : @"已有正在进行的连接，请先取消或等待完成";
            NSString *js = [NSString stringWithFormat:@"if(window.onHeroConnectError)window.onHeroConnectError(%@);", PLWebJSONString(msg)];
            [_plMatteWeb evaluateJavaScript:js completionHandler:nil];
        }
        return;
    }
    NSString *inviteHostID = [PiuLinkInvite hostID:route];
    BOOL isInvite = inviteHostID.length > 0;
    NSString *connectToken = isInvite ? inviteHostID : @"__manual_add__";
    NSString *hostTitle = isInvite ? @"受邀电脑" : route;
    NSString *fingerprint = @"";
    if (isInvite) {
        NSString *key = MobileParseAccessInvite(route, nil).hostKey;
        if (key.length) fingerprint = [key substringToIndex:MIN((NSUInteger)16, key.length)];
    }
    NSProgress *attempt = [NSProgress progressWithTotalUnitCount:0];
    _plWebRouteAttempt = attempt;
    _plWebConnectID = connectToken;
    _plResolvingRoute = YES;
    NSUInteger generation = ++_plWebRouteGeneration;
    NSString *statusText = isInvite ? @"正在解析邀请并探测主机…" : @"正在连接主机…";
    [_plMatteWeb updateConnecting:YES message:statusText hostID:connectToken];
    [_plMatteWeb updatePairing:@{
        @"mode": @"connecting",
        @"title": hostTitle,
        @"hostName": hostTitle,
        @"fingerprint": fingerprint,
        @"statusText": statusText,
        @"expectedUuid": isInvite ? inviteHostID : @"",
    }];

    __weak typeof(self) weakSelf = self;
    DiscoveryManager *discovery = _discMan;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        [discovery discoverHost:route expectedHostID:inviteHostID attempt:attempt withCallback:^(TemporaryHost *found, NSString *error) {
            dispatch_async(dispatch_get_main_queue(), ^{
                MainFrameViewController *owner = weakSelf;
                if (!owner || attempt.cancelled || generation != owner->_plWebRouteGeneration ||
                    owner->_plWebRouteAttempt != attempt) return;
                owner->_plResolvingRoute = NO;
                if (!found || !found.uuid.length) {
                    PLConnectionFailureDetail(@"host", @"unreachable", @"ManualDiscoverFailed", 0, -1, 0);
                    [owner plFinishWebConnection];
                    [owner->_plMatteWeb toast:error.length ? error : @"无法连接主机，请检查地址或邀请链接。"];
                    return;
                }
                TemporaryHost *stored = nil;
                @synchronized (hostList) {
                    for (TemporaryHost *existing in hostList) {
                        if ([existing.uuid caseInsensitiveCompare:found.uuid] == NSOrderedSame) {
                            stored = existing;
                            break;
                        }
                    }
                    if (!stored) {
                        found.state = StateOnline;
                        [hostList addObject:found];
                        stored = found;
                    } else {
                        if (found.activeAddress.length) {
                            stored.activeAddress = found.activeAddress;
                        }
                        if (found.localAddress.length) {
                            stored.localAddress = found.localAddress;
                        }
                        if (found.httpsPort) {
                            stored.httpsPort = found.httpsPort;
                        }
                        if (found.requiresDeviceAccess) {
                            stored.requiresDeviceAccess = YES;
                        }
                        stored.state = StateOnline;
                    }
                }
                owner->_plHostToReveal = [stored.uuid copy];
                [owner updateHosts];
                if (autoConnect || stored.pairState != PairStatePaired || !stored.serverCert.length) {
                    // Seamlessly transition the open Matte modal in-place to waiting + password authorization or stream launch.
                    [owner plWebConnectOnlineHost:stored];
                } else {
                    [owner plCompleteWebConnection];
                    [owner->_plMatteWeb toast:@"已添加电脑"];
                }
            });
        }];
    });
}

- (void)plWebConnectByRemoteCode:(NSString *)rawCode password:(NSString *)password {
    NSString *trimmed = [rawCode isKindOfClass:NSString.class] ? [rawCode trim] : @"";
    if (!trimmed.length) {
        [PLDeviceAccess setPendingPassword:nil forHostId:nil];
        [_plMatteWeb evaluateJavaScript:@"if(window.onHeroConnectError)window.onHeroConnectError('请输入 9 位远程代码或地址');" completionHandler:nil];
        return;
    }
    if (_plResolvingRoute || _plWebConnectID.length) {
        [PLDeviceAccess setPendingPassword:nil forHostId:nil];
        [_plMatteWeb evaluateJavaScript:@"if(window.onHeroConnectError)window.onHeroConnectError('已有正在进行的连接，请先取消或等待完成');" completionHandler:nil];
        return;
    }
    NSString *trimmedPwd = [password isKindOfClass:NSString.class] ? [password trim] : @"";
    NSMutableString *digits = [NSMutableString string];
    for (NSUInteger i = 0; i < trimmed.length; i++) {
        unichar c = [trimmed characterAtIndex:i];
        if (c == ' ' || c == '-' || c == '\t' || c == 0x3000 || c == 0xFF0D || c == 0x2013 || c == 0x2014) continue;
        if (c >= 0xFF10 && c <= 0xFF19) c = (unichar)('0' + (c - 0xFF10));
        if (c >= '0' && c <= '9') [digits appendFormat:@"%C", c];
        else { digits = nil; break; }
    }
    if (!digits || digits.length != 9 || [digits characterAtIndex:0] == '0') {
        if ([self plIsDirectRoute:trimmed] || [PiuLinkInvite hostID:trimmed].length) {
            [PLDeviceAccess setPendingPassword:(trimmedPwd.length ? trimmedPwd : nil)
                                     forHostId:[PiuLinkInvite hostID:trimmed]];
            [self plWebDiscoverEnteredHost:trimmed autoConnect:YES];
        } else {
            [PLDeviceAccess setPendingPassword:nil forHostId:nil];
            [_plMatteWeb evaluateJavaScript:@"if(window.onHeroConnectError)window.onHeroConnectError('请输入有效的 9 位远程代码、IP 或邀请链接');" completionHandler:nil];
        }
        return;
    }

    NSArray<NSString *> *servers = PLConfiguredRendezvousServers();
    NSData *bodyData = [[NSString stringWithFormat:@"{\"code\":\"%@\"}", digits] dataUsingEncoding:NSUTF8StringEncoding];
    NSString *pendingPasswordCopy = trimmedPwd.length ? [trimmedPwd copy] : nil;

    _plResolvingRoute = YES;
    _plWebConnectID = @"__remote_code__";
    NSUInteger generation = ++_plWebRouteGeneration;
    [_plMatteWeb updateConnecting:YES message:@"正在解析 9 位远程代码…" hostID:@"__remote_code__"];

    __weak typeof(self) weakSelf = self;
    __block void (^tryServerAtIndex)(NSUInteger, NSString *, BOOL) = nil;
    tryServerAtIndex = ^(NSUInteger idx, NSString *lastErr, BOOL saw404) {
        MainFrameViewController *owner = weakSelf;
        if (!owner || generation != owner->_plWebRouteGeneration) {
            tryServerAtIndex = nil;
            return;
        }
        if (idx >= servers.count) {
            tryServerAtIndex = nil;
            owner->_plResolvingRoute = NO;
            if ([owner->_plWebConnectID isEqualToString:@"__remote_code__"]) {
                owner->_plWebConnectID = nil;
            }
            [owner->_plMatteWeb updateConnecting:NO message:nil hostID:nil];
            [PLDeviceAccess setPendingPassword:nil forHostId:nil];
            NSString *finalErr = saw404
                ? @"未找到该 9 位远程代码，请核对对方主机是否在线"
                : (lastErr.length ? lastErr : @"无法解析远程代码，请确认对方已开启主机服务");
            NSString *js = [NSString stringWithFormat:@"if(window.onHeroConnectError)window.onHeroConnectError(%@);", PLWebJSONString(finalErr)];
            [owner->_plMatteWeb evaluateJavaScript:js completionHandler:nil];
            [owner->_plMatteWeb toast:finalErr];
            return;
        }

        NSString *base = servers[idx];
        NSURL *url = [NSURL URLWithString:[base stringByAppendingString:@"v1/resolve-code"]];
        if (!url) {
            tryServerAtIndex(idx + 1, lastErr, saw404);
            return;
        }
        NSMutableURLRequest *req = [NSMutableURLRequest requestWithURL:url];
        req.HTTPMethod = @"POST";
        req.timeoutInterval = 6.0;
        [req setValue:@"application/json" forHTTPHeaderField:@"Content-Type"];
        req.HTTPBody = bodyData;

        NSURLSessionConfiguration *cfg = [NSURLSessionConfiguration ephemeralSessionConfiguration];
        cfg.connectionProxyDictionary = @{};
        cfg.timeoutIntervalForRequest = 6.0;
        cfg.timeoutIntervalForResource = 8.0;
        NSURLSession *session = [NSURLSession sessionWithConfiguration:cfg delegate:[PiuLinkInvite new] delegateQueue:nil];
        NSURLSessionDataTask *task = [session dataTaskWithRequest:req completionHandler:^(NSData *data, NSURLResponse *response, NSError *error) {
            [session finishTasksAndInvalidate];
            NSInteger statusCode = [response isKindOfClass:NSHTTPURLResponse.class]
                ? ((NSHTTPURLResponse *)response).statusCode : 0;
            dispatch_async(dispatch_get_main_queue(), ^{
                MainFrameViewController *strongOwner = weakSelf;
                if (!strongOwner || generation != strongOwner->_plWebRouteGeneration) {
                    tryServerAtIndex = nil;
                    return;
                }
                if (statusCode == 404) {
                    // Do not break on first 404: the host may be registered on another server.
                    tryServerAtIndex(idx + 1, @"未找到该 9 位远程代码，请核对对方主机是否在线", YES);
                    return;
                }
                if (!error && statusCode >= 200 && statusCode < 300 && data.length > 0 && data.length <= 16384) {
                    NSDictionary *json = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
                    if ([json isKindOfClass:NSDictionary.class]) {
                        NSString *room = [json[@"room"] isKindOfClass:NSString.class] ? [[json[@"room"] trim] lowercaseString] : @"";
                        NSString *hostId = [json[@"hostId"] isKindOfClass:NSString.class] ? [[json[@"hostId"] trim] lowercaseString] : @"";
                        NSString *hostKey = [json[@"hostKey"] isKindOfClass:NSString.class] ? [[json[@"hostKey"] trim] uppercaseString] : @"";
                        NSString *lanHints = [json[@"lanHints"] isKindOfClass:NSString.class] ? [json[@"lanHints"] trim] : @"";
                        if (PLIsHex64(room) && [[NSUUID alloc] initWithUUIDString:hostId] != nil && PLIsHex64(hostKey)) {
                            NSMutableArray<NSString *> *normHints = [NSMutableArray array];
                            NSUInteger totalHintLen = 0;
                            if (lanHints.length) {
                                for (NSString *rawHint in [lanHints componentsSeparatedByString:@"~"]) {
                                    NSString *validHint = PLNormalizeInviteLocalHint(rawHint);
                                    if (!validHint.length) continue;
                                    NSUInteger addedLen = validHint.length + (normHints.count > 0 ? 1 : 0);
                                    if (totalHintLen + addedLen > 192) break;
                                    [normHints addObject:validHint];
                                    totalHintLen += addedLen;
                                    if (normHints.count >= 4) break;
                                }
                            }
                            NSString *effectiveHints = [normHints componentsJoinedByString:@"~"];
                            NSString *zeros = @"0000000000000000000000000000000000000000000000000000000000000000";
                            NSString *inviteUrl = [NSString stringWithFormat:@"%@join#%@.%@.%@.%@.%@",
                                base, room, hostId, hostKey, zeros, effectiveHints ?: @""];
                            tryServerAtIndex = nil;
                            strongOwner->_plResolvingRoute = NO;
                            if ([strongOwner->_plWebConnectID isEqualToString:@"__remote_code__"]) {
                                strongOwner->_plWebConnectID = nil;
                            }
                            [PLDeviceAccess setPendingPassword:pendingPasswordCopy forHostId:hostId];
                            [strongOwner plWebDiscoverEnteredHost:inviteUrl autoConnect:YES];
                            return;
                        }
                        tryServerAtIndex(idx + 1, @"远程代码响应缺少有效的主机身份指纹", saw404);
                        return;
                    }
                }
                NSString *nextErr = lastErr;
                if (data.length > 16384) {
                    nextErr = @"远程代码响应体过大";
                } else if (statusCode > 0) {
                    nextErr = [NSString stringWithFormat:@"远程代码服务返回 HTTP %ld", (long)statusCode];
                } else {
                    nextErr = @"网络异常，无法解析远程代码";
                }
                tryServerAtIndex(idx + 1, nextErr, saw404);
            });
        }];
        [task resume];
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(8 * NSEC_PER_SEC)), dispatch_get_main_queue(), ^{
            if (task.state == NSURLSessionTaskStateRunning) {
                [task cancel];
            }
        });
    };
    tryServerAtIndex(0, @"无法解析远程代码，请确认对方已开启主机服务", NO);
}

- (void)plWebScanHostInvitation {
    [self.view endEditing:YES];
    dispatch_async(dispatch_get_main_queue(), ^{
        UIViewController *presenter = [self activeViewController];
        if ([presenter isKindOfClass:PLInviteScanner.class]) return;
        if (!presenter.viewIfLoaded.window || presenter.isBeingDismissed || presenter.isBeingPresented) {
            if ([self->_plMatteWeb usesPage]) [self->_plMatteWeb toast:@"暂时无法打开扫码。请重试。"];
            return;
        }
        __weak typeof(self) weakSelf = self;
        PLInviteScanner *scanner = [[PLInviteScanner alloc] initWithResult:^(NSString *invitation, BOOL paste) {
            MainFrameViewController *owner = weakSelf;
            if (!owner) return;
            if (paste) {
                if ([owner->_plMatteWeb usesPage]) [owner->_plMatteWeb openNewConnection];
                else [owner addHostClicked];
            } else if (invitation.length && [PLDeviceAccess isPresentationLink:invitation]) {
                [UIApplication.sharedApplication openURL:[NSURL URLWithString:invitation] options:@{} completionHandler:nil];
            } else if (invitation.length) {
                if ([owner->_plMatteWeb usesPage]) [owner plWebDiscoverEnteredHost:invitation];
                else [owner discoverEnteredHost:invitation];
            }
        }];
        [presenter presentViewController:scanner animated:YES completion:^{
            MainFrameViewController *owner = weakSelf;
            if (owner) [owner->_plMatteWeb closeNewConnection];
        }];
    });
}

- (void)plReceiveMatteCommand:(NSString *)command args:(NSArray *)args {
    if (_plHome.hidden || _plHomePage.hidden || ![_plMatteWeb usesPage]) return;
    if ([command isEqualToString:@"setPref"]) { [self plApplyWebPref:args[0] value:args[1]]; return; }
    if ([command isEqualToString:@"setSettingsScope"]) { [self plSetActiveSettingsScope:args.firstObject]; return; }
    if ([command isEqualToString:@"resetHostPrefs"]) { [self plResetHostStreamPrefs:args.firstObject]; return; }
    if ([command isEqualToString:@"openExternalUrl"]) {
        id value = args.firstObject;
        NSArray *allowed = @[PLCommunityGitHub, PLCommunityFeedback, PLCommunityBilibili, @"https://blog.atipiu.org/",
            @"https://github.com/ATIpiu/PiuLink-Community/issues/new/choose",
            @"https://www.xiaohongshu.com/user/profile/63610722000000001f01b8ac",
            @"https://www.douyin.com/user/MS4wLjABAAAAd4xTU3Y2zf-oWyxOcxvolhVusGsPYqmAVfRIlDwt38hJ6WEefz0eEJCE34MAHEtr"];
        if ([value isKindOfClass:NSString.class] && [allowed containsObject:value]) {
            NSURL *url = [NSURL URLWithString:value];
            if (url && [url.scheme.lowercaseString isEqualToString:@"https"] &&
                [UIApplication.sharedApplication canOpenURL:url]) {
                [UIApplication.sharedApplication openURL:url options:@{} completionHandler:nil];
            }
        }
        return;
    }
    if ([command isEqualToString:@"connectByRemoteCode"]) {
        NSString *code = (args.count > 0 && [args[0] isKindOfClass:NSString.class]) ? args[0] : @"";
        NSString *pwd = (args.count > 1 && [args[1] isKindOfClass:NSString.class]) ? args[1] : @"";
        [self plWebConnectByRemoteCode:code password:pwd];
        return;
    }
    if ([command isEqualToString:@"addManual"]) {
        if (![args[0] isKindOfClass:NSString.class]) return;
        NSString *route = [args[0] trim];
        if ([PLDeviceAccess isPresentationLink:route]) {
            NSURL *url = [NSURL URLWithString:route];
            NSString *scheme = url.scheme.lowercaseString;
            if (url && ([scheme isEqualToString:@"https"] || [scheme isEqualToString:@"piulink"]) &&
                [UIApplication.sharedApplication canOpenURL:url]) {
                [_plMatteWeb closeNewConnection];
                [UIApplication.sharedApplication openURL:url options:@{} completionHandler:nil];
            } else {
                [_plMatteWeb showAddressError:@"暂不支持打开此链接协议。"];
            }
        } else if ([self plIsDirectRoute:route] || [PiuLinkInvite hostID:route].length) {
            [_plMatteWeb closeNewConnection];
            [self plWebDiscoverEnteredHost:route];
        } else {
            [_plMatteWeb showAddressError:@"请输入有效的地址或完整的 PiuLink 邀请链接。"];
        }
        return;
    }
    if ([command isEqualToString:@"cancelConnect"] || [command isEqualToString:@"cancelPairing"]) { [self plWebCancelConnection]; return; }
    if ([command isEqualToString:@"submitAccessPassword"] ||
        [command isEqualToString:@"submitAccessPasswordWithRemember"] ||
        [command isEqualToString:@"requestOwnerApproval"]) {
        [self plRespondToWebAccess:command args:args];
        return;
    }
    if ([command isEqualToString:@"refreshDiscovery"]) { [_discMan resetDiscoveryState]; [_discMan startDiscovery]; [self plRefreshHostCards]; return; }
    if ([command isEqualToString:@"scanQr"]) { [self plWebScanHostInvitation]; return; }
    if ([command isEqualToString:@"openHistory"]) { [self plShowHistory]; return; }
    if ([command isEqualToString:@"openSetupWizard"]) { [self plShowNewConnectionGuide]; return; }
    if ([command isEqualToString:@"openFullSettings"]) { [self plToggleSettings]; return; }
    if ([command isEqualToString:@"openGestureGuide"]) {
        TemporarySettings *prefs = [[[DataManager alloc] init] getSettings];
        [PLStreamGesturesGuideViewController presentFrom:[self activeViewController] absoluteTouch:prefs.absoluteTouchMode];
        return;
    }
#ifndef PIULINK_APP_STORE
    if ([command isEqualToString:@"openUpdates"]) { PLCheckUpdate([self activeViewController]); return; }
#endif
    if ([command isEqualToString:@"openLogs"]) { PLConfirmDiagnosticUpload([self activeViewController]); return; }
    if ([command isEqualToString:@"openTailscale"]) {
        [UIApplication.sharedApplication openURL:[NSURL URLWithString:@"https://tailscale.com/download/ios"] options:@{} completionHandler:nil];
        return;
    }

    TemporaryHost *host = [self plWebHost:args.firstObject];
    if (!host) return;
    if ([command isEqualToString:@"connectDesktop"]) {
        BOOL p2pOnly = [args[1] isKindOfClass:NSNumber.class] && [args[1] boolValue];
        [self plWebConnectHost:host p2pOnly:p2pOnly];
    }
    else if ([command isEqualToString:@"openDeviceRoutes"]) [self plShowRoutesForHost:host];
    else if ([command isEqualToString:@"loadApps"]) [self plWebLoadApps:host request:args[1]];
    else if ([command isEqualToString:@"selectHost"]) {
        _plPreferredHomeHostID = [host.uuid copy];
        [_plMatteWeb selectComputer:host.uuid];
    }
    else if ([command isEqualToString:@"openAssistant"]) [self plWebCheckHost:host];
    else if ([command isEqualToString:@"setRemark"] && [args[1] isKindOfClass:NSString.class]) {
        NSString *key = PLHostRemarkKey(host);
        NSString *remark = PLCleanHostRemark(args[1]);
        if (remark.length) [NSUserDefaults.standardUserDefaults setObject:remark forKey:key];
        else [NSUserDefaults.standardUserDefaults removeObjectForKey:key];
        [self plRefreshHostCards];
    } else if ([command isEqualToString:@"removeComputer"]) {
        if (_plWebConnectID.length && [_plWebConnectID caseInsensitiveCompare:host.uuid] == NSOrderedSame) {
            [self plWebCancelConnection];
        }
        if (_plPreferredHomeHostID.length && [_plPreferredHomeHostID caseInsensitiveCompare:host.uuid] == NSOrderedSame) {
            _plPreferredHomeHostID = nil;
        }
        NSString *activeScope = [self plActiveSettingsScopeHostUuid];
        if (activeScope.length && [activeScope caseInsensitiveCompare:host.uuid] == NSOrderedSame) {
            objc_setAssociatedObject(self, kPLMatteSettingsScopeAssocKey, @"__global__", OBJC_ASSOCIATION_COPY_NONATOMIC);
        }
        if (_selectedHost == host) {
            _selectedHost = nil;
        }
        [_discMan removeHostFromDiscovery:host];
        [[[DataManager alloc] init] removeHost:host];
        [PiuLinkInvite saveLink:nil uuid:host.uuid];
        NSString *lowerUuid = host.uuid.lowercaseString ?: @"";
        [NSUserDefaults.standardUserDefaults removeObjectForKey:[PLDeviceAccess marker:host]];
        [NSUserDefaults.standardUserDefaults removeObjectForKey:PLHostRemarkKey(host)];
        [NSUserDefaults.standardUserDefaults removeObjectForKey:[self plSavedRoutesKey:host]];
        [NSUserDefaults.standardUserDefaults removeObjectForKey:[self plRouteHistoryKey:host]];
        if (lowerUuid.length) {
            NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
            for (NSString *prefKey in defaults.dictionaryRepresentation.allKeys) {
                if ([prefKey hasPrefix:@"PiuLink."] &&
                    [prefKey rangeOfString:lowerUuid options:NSCaseInsensitiveSearch].location != NSNotFound) {
                    [defaults removeObjectForKey:prefKey];
                }
            }
        }
        if (host.serverCert.length) {
            NSString *certPin = MobileCertificatePin(host.serverCert, nil);
            if (certPin.length == 64) {
                [NSUserDefaults.standardUserDefaults removeObjectForKey:[@"PiuLink.HostGamepad." stringByAppendingString:certPin]];
            }
        }
        @synchronized (hostList) { [hostList removeObject:host]; }
        [self plRefreshHostCards];
    } else if ([command isEqualToString:@"wakeComputer"]) {
        if (!host.mac.length || [host.mac isEqualToString:@"00:00:00:00:00:00"]) { [_plMatteWeb toast:@"主机没有可用的网络唤醒地址。"]; return; }
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{ [WakeOnLanManager wakeHost:host]; });
        [_plMatteWeb toast:@"已请求唤醒电脑。"];
    } else if ([command isEqualToString:@"openSsh"]) {
        NSURL *url = [self plSSHURLForHost:host];
        if (url && [UIApplication.sharedApplication canOpenURL:url])
            [UIApplication.sharedApplication openURL:url options:@{} completionHandler:nil];
        else [_plMatteWeb toast:@"请先配对并通过直连访问电脑，并安装支持 SSH 链接的客户端。"];
    } else if ([command isEqualToString:@"sendFile"]) {
        if (host.state != StateOnline || host.pairState != PairStatePaired || !host.serverCert.length) {
            [_plMatteWeb toast:@"发送文件前请先配对并连接电脑。"];
            return;
        }
        UIViewController *presenter = [self activeViewController];
        if (!host.uuid.length || !host.activeAddress.length) {
            [_plMatteWeb toast:@"主机地址暂不可用，请刷新设备后重试。"];
            return;
        }
        if (!presenter.viewIfLoaded.window || presenter.presentedViewController || presenter.isBeingDismissed) {
            [_plMatteWeb toast:@"请先关闭当前弹窗，再选择文件。"];
            return;
        }
        PLPresentSendFile(presenter, host, _plMatteWeb, ^uint16_t(NSString *uuid) {
            return [PiuLinkInvite fileTransferPortForHost:uuid];
        });
    } else if ([command isEqualToString:@"quitRunningApp"]) {
        TemporaryApp *running = [self findRunningApp:host];
        if (!running || !host.serverCert.length) { [_plMatteWeb toast:@"没有可退出的应用。"]; return; }
        _selectedHost = host;
        [self appLongClicked:running view:_plMatteWeb];
    } else if ([command isEqualToString:@"launchApp"]) {
        if (!host.serverCert.length) { [_plMatteWeb toast:@"启动应用前请先配对电脑。"]; return; }
        NSInteger targetId = [args[1] isKindOfClass:NSNumber.class] ? [args[1] integerValue] :
            ([args[1] isKindOfClass:NSString.class] ? [args[1] integerValue] : 0);
        if (targetId <= 0) { [_plMatteWeb toast:@"应用标识无效，请刷新应用列表。"]; return; }
        for (TemporaryApp *app in host.appList) {
            if (app.id.integerValue == targetId && !app.hidden && host.state == StateOnline) {
                _selectedHost = host;
                [self appClicked:app view:_plMatteWeb];
                return;
            }
        }
        [_plMatteWeb toast:@"应用已不可用，请刷新应用列表。"];
    }
}

- (void)plHandleOpenDeepLinkNotification:(NSNotification *)note {
    if (!NSThread.isMainThread) {
        dispatch_async(dispatch_get_main_queue(), ^{
            [self plHandleOpenDeepLinkNotification:note];
        });
        return;
    }
    [self plConsumePendingOpenURLIfNeeded];
}

- (void)plConsumePendingOpenURLIfNeeded {
    if (self.navigationController.topViewController && self.navigationController.topViewController != self) {
        return;
    }
    NSString *pending = [NSUserDefaults.standardUserDefaults stringForKey:@"PiuLink.PendingOpenURL"];
    if (!pending.length) return;
    [NSUserDefaults.standardUserDefaults removeObjectForKey:@"PiuLink.PendingOpenURL"];
    [self plRouteIncomingDeepLink:pending];
}

- (void)plRouteIncomingDeepLink:(NSString *)rawURL {
    NSString *trimmed = [rawURL stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
    if (!trimmed.length || trimmed.length > 2048) return;
    NSURLComponents *comp = [NSURLComponents componentsWithString:trimmed];
    if (![comp.scheme.lowercaseString isEqualToString:@"piulink"]) return;

    NSString *code = nil;
    NSString *password = nil;
    NSString *inviteTarget = nil;
    for (NSURLQueryItem *item in comp.queryItems) {
        NSString *k = item.name.lowercaseString;
        if ([k isEqualToString:@"code"] && item.value.length > 0) {
            code = item.value;
        } else if (([k isEqualToString:@"pwd"] || [k isEqualToString:@"password"]) && item.value.length > 0) {
            password = item.value;
        } else if (([k isEqualToString:@"invite"] || [k isEqualToString:@"url"] ||
                    [k isEqualToString:@"link"] || [k isEqualToString:@"target"] ||
                    [k isEqualToString:@"host"]) && item.value.length > 0) {
            inviteTarget = item.value;
        }
    }
    if (code.length > 0) {
        [self plWebConnectByRemoteCode:code password:password ?: @""];
        return;
    }
    if (inviteTarget.length > 0) {
        NSString *normTarget = [inviteTarget stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
        NSRange frag = [normTarget rangeOfString:@"#"];
        if (frag.location != NSNotFound) {
            NSURLComponents *invUrl = [NSURLComponents componentsWithString:[normTarget substringToIndex:frag.location]];
            if ([invUrl.scheme.lowercaseString isEqualToString:@"https"] && invUrl.host.length > 0) {
                NSString *p = invUrl.percentEncodedPath ?: @"";
                while (p.length > 1 && [p hasSuffix:@"/"]) p = [p substringToIndex:p.length - 1];
                invUrl.query = nil;
                invUrl.percentEncodedPath = p;
                if (invUrl.string.length > 0) {
                    normTarget = [NSString stringWithFormat:@"%@%@", invUrl.string, [normTarget substringFromIndex:frag.location]];
                }
            }
        }
        if ([self plIsDirectRoute:normTarget] || [PiuLinkInvite hostID:normTarget].length > 0) {
            [PLDeviceAccess setPendingPassword:(password.length ? password : nil)
                                     forHostId:[PiuLinkInvite hostID:normTarget]];
            [self plWebDiscoverEnteredHost:normTarget autoConnect:YES];
            return;
        }
    }
    NSString *deepHost = comp.percentEncodedHost ?: comp.host;
    if (deepHost.length > 0 &&
        ![deepHost.lowercaseString isEqualToString:@"join"] &&
        ![deepHost.lowercaseString isEqualToString:@"invite"] &&
        ![deepHost.lowercaseString isEqualToString:@"connect"]) {
        NSString *endpoint = comp.port ? [NSString stringWithFormat:@"%@:%@", deepHost, comp.port] : deepHost;
        if ([self plIsDirectRoute:endpoint] || [endpoint rangeOfString:@"^[0-9]{9}$" options:NSRegularExpressionSearch].location != NSNotFound) {
            [self plWebConnectByRemoteCode:endpoint password:password ?: @""];
            return;
        }
    }
    [_plMatteWeb toast:PLClientText(@"Unrecognized PiuLink link. Enter a 9-digit remote code or paste a host invitation link.",
                                    @"无法识别该链接，请输入 9 位远控码或粘贴完整邀请链接。")];
}
