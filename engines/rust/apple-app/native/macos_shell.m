#import <Cocoa/Cocoa.h>
#import <WebKit/WebKit.h>
#import <ApplicationServices/ApplicationServices.h>
#include "piulink_apple_app.h"

@interface PLPermissionDragTileView : NSView <NSDraggingSource>
@property(nonatomic, strong) NSURL *bundleURL;
@property(nonatomic, assign) NSPoint dragOrigin;
@property(nonatomic, assign) BOOL trackingDrag;
- (instancetype)initWithFrame:(NSRect)frame bundleURL:(NSURL *)bundleURL;
@end

@implementation PLPermissionDragTileView

- (instancetype)initWithFrame:(NSRect)frame bundleURL:(NSURL *)bundleURL {
    self = [super initWithFrame:frame];
    if (self) {
        _bundleURL = bundleURL;
        self.wantsLayer = YES;
        self.layer.cornerRadius = 14.0;
        self.layer.borderWidth = 1.0;
        self.layer.backgroundColor = [NSColor colorWithCalibratedWhite:1.0 alpha:0.92].CGColor;
        self.layer.borderColor = [NSColor colorWithCalibratedRed:0.14 green:0.29 blue:0.33 alpha:0.22].CGColor;

        NSImageView *iconView = [[NSImageView alloc] initWithFrame:NSMakeRect((frame.size.width - 48.0) / 2.0, 28.0, 48.0, 48.0)];
        NSImage *appIcon = NSApp.applicationIconImage;
        if (!appIcon && bundleURL.path.length > 0) {
            appIcon = [NSWorkspace.sharedWorkspace iconForFile:bundleURL.path];
        }
        iconView.image = appIcon;
        iconView.imageScaling = NSImageScaleProportionallyUpOrDown;
        [self addSubview:iconView];

        NSTextField *label = [NSTextField labelWithString:@"PiuLink"];
        label.frame = NSMakeRect(8.0, 6.0, frame.size.width - 16.0, 18.0);
        label.alignment = NSTextAlignmentCenter;
        label.font = [NSFont systemFontOfSize:13.0 weight:NSFontWeightSemibold];
        label.textColor = [NSColor colorWithCalibratedRed:0.11 green:0.17 blue:0.20 alpha:1.0];
        [self addSubview:label];
    }
    return self;
}

- (void)resetCursorRects {
    [super resetCursorRects];
    if (self.bundleURL) {
        [self addCursorRect:self.bounds cursor:NSCursor.openHandCursor];
    }
}

- (void)mouseDown:(NSEvent *)event {
    self.dragOrigin = [self convertPoint:event.locationInWindow fromView:nil];
    self.trackingDrag = (self.bundleURL != nil);
}

- (void)mouseUp:(NSEvent *)event {
    (void)event;
    self.trackingDrag = NO;
}

- (void)mouseDragged:(NSEvent *)event {
    if (!self.trackingDrag || !self.bundleURL) return;
    NSPoint pt = [self convertPoint:event.locationInWindow fromView:nil];
    if (fabs(pt.x - self.dragOrigin.x) < 4.0 && fabs(pt.y - self.dragOrigin.y) < 4.0) return;
    self.trackingDrag = NO;

    NSDraggingItem *item = [[NSDraggingItem alloc] initWithPasteboardWriter:self.bundleURL];
    NSImage *dragImg = NSApp.applicationIconImage ?: [NSWorkspace.sharedWorkspace iconForFile:self.bundleURL.path];
    NSRect dragRect = NSMakeRect((self.bounds.size.width - 52.0) / 2.0, (self.bounds.size.height - 52.0) / 2.0, 52.0, 52.0);
    [item setDraggingFrame:dragRect contents:dragImg];
    [self beginDraggingSessionWithItems:@[item] event:event source:self];
}

- (NSDragOperation)draggingSession:(NSDraggingSession *)session
sourceOperationMaskForDraggingContext:(NSDraggingContext)context {
    (void)session;
    (void)context;
    return NSDragOperationCopy;
}

@end

@interface PLRustMacWebView : WKWebView
@end

@implementation PLRustMacWebView
- (BOOL)acceptsFirstMouse:(NSEvent *)event {
    (void)event;
    return YES;
}
@end

@class PLRustMacShell;

@interface PLRustMacScriptSink : NSObject <WKScriptMessageHandler>
@property(nonatomic, weak) PLRustMacShell *owner;
@end

@interface PLRustMacShell : NSObject <NSApplicationDelegate, NSWindowDelegate, WKNavigationDelegate, WKUIDelegate>
@property(nonatomic, assign) PlAppleApp *app;
@property(nonatomic, copy) NSString *markup;
@property(nonatomic, strong) NSWindow *window;
@property(nonatomic, strong) NSVisualEffectView *vibrancyView;
@property(nonatomic, strong) PLRustMacWebView *webView;
@property(nonatomic, strong) WKNavigation *currentNavigation;
@property(nonatomic, assign) BOOL allowsInitialBlank;
@property(nonatomic, assign) BOOL committed;
@property(nonatomic, assign) BOOL presented;
@property(nonatomic, assign) BOOL tornDown;
@property(nonatomic, assign) NSUInteger recoveryCount;
@property(nonatomic, assign) NSTimeInterval recoveryWindowStart;
@property(nonatomic, strong) NSTimer *pollTimer;
@property(nonatomic, strong) NSTimer *permissionPollTimer;
@property(nonatomic, strong) NSPanel *permissionGuidePanel;
@property(nonatomic, copy) NSString *permissionGuideKind;
@property(nonatomic, assign) BOOL initialGuideChecked;
@property(nonatomic, copy) NSString *lastPendingApprovalId;
@property(nonatomic, strong) NSStatusItem *statusItem;
@property(nonatomic, strong) NSMenuItem *trayStatusMenuItem;
@property(nonatomic, strong) NSMenuItem *trayClientMenuItem;
@property(nonatomic, strong) NSMenuItem *trayCopyAddressMenuItem;
@property(nonatomic, strong) NSMenuItem *hostToggleMenuItem;
@property(nonatomic, copy) NSString *cachedPrimaryAddress;
- (void)handleScriptMessage:(WKScriptMessage *)message;
- (void)teardown;
@end

@implementation PLRustMacScriptSink
- (void)userContentController:(WKUserContentController *)controller
      didReceiveScriptMessage:(WKScriptMessage *)message {
    (void)controller;
    [self.owner handleScriptMessage:message];
}
@end

static PLRustMacShell *gActiveRustMacShell = nil;

@implementation PLRustMacShell

- (void)installMainMenu {
    NSMenu *mainMenu = [[NSMenu alloc] initWithTitle:@""];

    NSMenuItem *appItem = [[NSMenuItem alloc] initWithTitle:@"" action:nil keyEquivalent:@""];
    NSMenu *appMenu = [[NSMenu alloc] initWithTitle:@"PiuLink"];
    NSMenuItem *aboutItem = [appMenu addItemWithTitle:@"关于 PiuLink" action:@selector(openAboutFromMenu:) keyEquivalent:@""];
    aboutItem.target = self;
    [appMenu addItem:[NSMenuItem separatorItem]];
    [appMenu addItemWithTitle:@"隐藏 PiuLink" action:@selector(hide:) keyEquivalent:@"h"];
    NSMenuItem *hideOthersItem = [appMenu addItemWithTitle:@"隐藏其他" action:@selector(hideOtherApplications:) keyEquivalent:@"h"];
    hideOthersItem.keyEquivalentModifierMask = NSEventModifierFlagCommand | NSEventModifierFlagOption;
    [appMenu addItemWithTitle:@"全部显示" action:@selector(unhideAllApplications:) keyEquivalent:@""];
    [appMenu addItem:[NSMenuItem separatorItem]];
    [appMenu addItemWithTitle:@"退出 PiuLink" action:@selector(terminate:) keyEquivalent:@"q"];
    appItem.submenu = appMenu;
    [mainMenu addItem:appItem];

    NSMenuItem *editItem = [[NSMenuItem alloc] initWithTitle:@"编辑" action:nil keyEquivalent:@""];
    NSMenu *editMenu = [[NSMenu alloc] initWithTitle:@"编辑"];
    [editMenu addItemWithTitle:@"撤销" action:@selector(undo:) keyEquivalent:@"z"];
    NSMenuItem *redoItem = [editMenu addItemWithTitle:@"重做" action:@selector(redo:) keyEquivalent:@"Z"];
    redoItem.keyEquivalentModifierMask = NSEventModifierFlagCommand | NSEventModifierFlagShift;
    [editMenu addItem:[NSMenuItem separatorItem]];
    [editMenu addItemWithTitle:@"剪切" action:@selector(cut:) keyEquivalent:@"x"];
    [editMenu addItemWithTitle:@"拷贝" action:@selector(copy:) keyEquivalent:@"c"];
    [editMenu addItemWithTitle:@"粘贴" action:@selector(paste:) keyEquivalent:@"v"];
    [editMenu addItemWithTitle:@"全选" action:@selector(selectAll:) keyEquivalent:@"a"];
    editItem.submenu = editMenu;
    [mainMenu addItem:editItem];

    NSMenuItem *windowItem = [[NSMenuItem alloc] initWithTitle:@"窗口" action:nil keyEquivalent:@""];
    NSMenu *windowMenu = [[NSMenu alloc] initWithTitle:@"窗口"];
    [windowMenu addItemWithTitle:@"最小化" action:@selector(performMiniaturize:) keyEquivalent:@"m"];
    [windowMenu addItemWithTitle:@"缩放" action:@selector(performZoom:) keyEquivalent:@""];
    [windowMenu addItemWithTitle:@"关闭窗口" action:@selector(performClose:) keyEquivalent:@"w"];
    [windowMenu addItem:[NSMenuItem separatorItem]];
    [windowMenu addItemWithTitle:@"前置全部窗口" action:@selector(arrangeInFront:) keyEquivalent:@""];
    windowItem.submenu = windowMenu;
    [mainMenu addItem:windowItem];

    NSMenuItem *helpItem = [[NSMenuItem alloc] initWithTitle:@"帮助" action:nil keyEquivalent:@""];
    NSMenu *helpMenu = [[NSMenu alloc] initWithTitle:@"帮助"];
    NSMenuItem *docsItem = [helpMenu addItemWithTitle:@"PiuLink 官网与使用文档" action:@selector(openDocsFromMenu:) keyEquivalent:@""];
    docsItem.target = self;
    NSMenuItem *selfCheckItem = [helpMenu addItemWithTitle:@"环境与权限自检" action:@selector(openSelfCheckFromMenu:) keyEquivalent:@""];
    selfCheckItem.target = self;
    [helpMenu addItem:[NSMenuItem separatorItem]];
    NSMenuItem *helpAboutItem = [helpMenu addItemWithTitle:@"关于 PiuLink" action:@selector(openAboutFromMenu:) keyEquivalent:@""];
    helpAboutItem.target = self;
    helpItem.submenu = helpMenu;
    [mainMenu addItem:helpItem];

    NSApp.mainMenu = mainMenu;
    NSApp.windowsMenu = windowMenu;
    NSApp.helpMenu = helpMenu;
}

- (void)openAboutFromMenu:(id)sender {
    (void)sender;
    if (self.tornDown || !self.app) return;
    [self showMainWindowFromTray:nil];
    char *r = pl_apple_app_dispatch_mac_json(self.app, "{\"action\":\"about\"}");
    if (r) pl_apple_app_free_string(r);
    [self pushRustState];
}

- (void)openDocsFromMenu:(id)sender {
    (void)sender;
    [self openValidatedURLString:@"https://blog.atipiu.org/piulink/" allowedSchemes:@[@"https"]];
}

- (void)openSelfCheckFromMenu:(id)sender {
    (void)sender;
    if (self.tornDown || !self.app) return;
    [self showMainWindowFromTray:nil];
    char *r = pl_apple_app_dispatch_mac_json(self.app, "{\"action\":\"host-settings-cmd\",\"cmd\":\"recheck-permissions\"}");
    if (r) pl_apple_app_free_string(r);
    [self pushRustState];
    if (self.webView && self.committed) {
        [self.webView evaluateJavaScript:@"if (typeof localModal !== 'undefined') { localModal = 'self-check'; if (typeof modal === 'function') modal(); }" completionHandler:nil];
    }
}

- (void)syncSystemAccessibilityToRust {
    if (!self.app) return;
    BOOL reduceMotion = NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion;
    BOOL reduceTransparency = NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceTransparency;
    NSString *motionPayload = [NSString stringWithFormat:
        @"{\"action\":\"appearance\",\"key\":\"systemReducedMotion\",\"value\":%@}",
        reduceMotion ? @"true" : @"false"];
    char *r1 = pl_apple_app_dispatch_mac_json(self.app, motionPayload.UTF8String);
    if (r1) pl_apple_app_free_string(r1);
    NSString *transPayload = [NSString stringWithFormat:
        @"{\"action\":\"appearance\",\"key\":\"systemReduceTransparency\",\"value\":%@}",
        reduceTransparency ? @"true" : @"false"];
    char *r2 = pl_apple_app_dispatch_mac_json(self.app, transPayload.UTF8String);
    if (r2) pl_apple_app_free_string(r2);
}

- (void)accessibilityOptionsDidChange:(NSNotification *)notification {
    (void)notification;
    if (self.tornDown || !self.app) return;
    [self syncSystemAccessibilityToRust];
    [self pushRustState];
}

- (NSDictionary *)parseStateDictionaryFromJSON:(NSString *)json {
    if (!json.length) return nil;
    NSData *data = [json dataUsingEncoding:NSUTF8StringEncoding];
    if (!data) return nil;
    id obj = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
    return [obj isKindOfClass:NSDictionary.class] ? (NSDictionary *)obj : nil;
}

- (void)syncWindowAppearanceFromStateDict:(NSDictionary *)stateDict {
    if (!self.window || !stateDict) return;
    NSString *theme = [stateDict[@"theme"] isKindOfClass:NSString.class] ? stateDict[@"theme"] : nil;
    if ([theme isEqualToString:@"dark"]) {
        self.window.appearance = [NSAppearance appearanceNamed:NSAppearanceNameDarkAqua];
    } else if ([theme isEqualToString:@"light"]) {
        self.window.appearance = [NSAppearance appearanceNamed:NSAppearanceNameAqua];
    } else {
        self.window.appearance = nil;
    }
    NSNumber *transparentNum = [stateDict[@"transparent"] isKindOfClass:NSNumber.class] ? stateDict[@"transparent"] : nil;
    BOOL solid = transparentNum ? !transparentNum.boolValue
                                : NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceTransparency;
    self.vibrancyView.state = solid ? NSVisualEffectStateInactive : NSVisualEffectStateActive;
}

- (void)pushRustState {
    if (self.tornDown || !self.committed || !self.app || !self.webView) return;
    char *stateJson = pl_apple_app_state_json(self.app);
    if (!stateJson) return;
    NSString *json = [NSString stringWithUTF8String:stateJson];
    pl_apple_app_free_string(stateJson);
    if (!json) return;
    NSDictionary *stateDict = [self parseStateDictionaryFromJSON:json];
    [self syncWindowAppearanceFromStateDict:stateDict];
    if ([stateDict isKindOfClass:[NSDictionary class]]) {
        NSDictionary *hostSettings = stateDict[@"hostSettings"];
        if ([hostSettings isKindOfClass:[NSDictionary class]]) {
            BOOL running = [hostSettings[@"running"] boolValue];
            NSArray *addrs = [hostSettings[@"addresses"] isKindOfClass:[NSArray class]] ? hostSettings[@"addresses"] : nil;
            NSString *primaryAddr = (addrs.count > 0 && [addrs.firstObject isKindOfClass:[NSString class]])
                ? addrs.firstObject
                : [NSString stringWithFormat:@"127.0.0.1:%@", hostSettings[@"port"] ?: @48989];
            self.cachedPrimaryAddress = primaryAddr;
            if (self.trayStatusMenuItem) {
                self.trayStatusMenuItem.title = running
                    ? [NSString stringWithFormat:@"主机运行中 · %@", primaryAddr]
                    : @"主机已暂停";
            }
            if (self.trayClientMenuItem) {
                NSString *peer = [hostSettings[@"activeSessionPeer"] isKindOfClass:[NSString class]]
                    ? hostSettings[@"activeSessionPeer"]
                    : nil;
                NSInteger streamCount = [hostSettings[@"activeStreamCount"] integerValue];
                if (peer.length > 0) {
                    self.trayClientMenuItem.title = [NSString stringWithFormat:@"当前连接：%@", peer];
                } else if (streamCount > 0) {
                    self.trayClientMenuItem.title = [NSString stringWithFormat:@"当前连接：%ld 台设备", (long)streamCount];
                } else {
                    self.trayClientMenuItem.title = @"当前连接：空闲（0 台在线）";
                }
            }
            if (self.trayCopyAddressMenuItem) {
                self.trayCopyAddressMenuItem.title = [NSString stringWithFormat:@"复制本机地址 (%@)", primaryAddr];
                self.trayCopyAddressMenuItem.enabled = (primaryAddr.length > 0);
            }
            if (self.hostToggleMenuItem) {
                self.hostToggleMenuItem.title = running ? @"停止本机共享服务" : @"启动本机共享服务";
            }
        }
        NSDictionary *hostSummary = stateDict[@"hostSummary"];
        NSString *approvalId = ([hostSummary isKindOfClass:[NSDictionary class]] &&
                                [hostSummary[@"pendingApprovalId"] isKindOfClass:[NSString class]])
            ? hostSummary[@"pendingApprovalId"]
            : @"";
        if (approvalId.length > 0 && ![approvalId isEqualToString:(self.lastPendingApprovalId ?: @"")]) {
            self.lastPendingApprovalId = approvalId;
            if (self.window) {
                [self.window makeKeyAndOrderFront:nil];
                [NSApp activateIgnoringOtherApps:YES];
            }
        } else if (approvalId.length == 0) {
            self.lastPendingApprovalId = @"";
        }
    }
    if (@available(macOS 11.0, *)) {
        __weak typeof(self) weakSelf = self;
        [self.webView callAsyncJavaScript:@"if (window.PiuLinkRender) window.PiuLinkRender(JSON.parse(payload));"
                                arguments:@{@"payload": json}
                                  inFrame:nil
                           inContentWorld:WKContentWorld.pageWorld
                        completionHandler:^(id result, NSError *error) {
            (void)result;
            PLRustMacShell *strong = weakSelf;
            if (!strong || strong.tornDown) return;
            if (error) {
                if (!strong.presented) [strong recoverWebView];
                return;
            }
            if (!strong.presented) {
                strong.presented = YES;
                strong.webView.hidden = NO;
            }
        }];
    } else {
        NSString *escaped = [[json stringByReplacingOccurrencesOfString:@"\u2028" withString:@"\\u2028"]
            stringByReplacingOccurrencesOfString:@"\u2029" withString:@"\\u2029"];
        NSString *js = [NSString stringWithFormat:@"window.PiuLinkRender && window.PiuLinkRender(%@)", escaped];
        __weak typeof(self) weakSelf = self;
        [self.webView evaluateJavaScript:js completionHandler:^(id result, NSError *error) {
            (void)result;
            PLRustMacShell *strong = weakSelf;
            if (!strong || strong.tornDown) return;
            if (error) {
                if (!strong.presented) [strong recoverWebView];
                return;
            }
            if (!strong.presented) {
                strong.presented = YES;
                strong.webView.hidden = NO;
            }
        }];
    }
}

- (void)teardown {
    if (self.tornDown) return;
    self.tornDown = YES;
    [self.pollTimer invalidate];
    self.pollTimer = nil;
    if (self.statusItem) {
        [NSStatusBar.systemStatusBar removeStatusItem:self.statusItem];
        self.statusItem = nil;
    }
    self.trayStatusMenuItem = nil;
    self.trayClientMenuItem = nil;
    self.trayCopyAddressMenuItem = nil;
    self.hostToggleMenuItem = nil;
    [self closePermissionGuide];
    [NSNotificationCenter.defaultCenter removeObserver:self];
    [NSWorkspace.sharedWorkspace.notificationCenter removeObserver:self];
    [self.webView stopLoading];
    [self.webView.configuration.userContentController removeScriptMessageHandlerForName:@"piulink"];
    self.webView.navigationDelegate = nil;
    self.window.delegate = nil;
    self.currentNavigation = nil;
    self.webView = nil;
    self.vibrancyView = nil;
    self.window = nil;
    self.app = NULL;
    gActiveRustMacShell = nil;
}

- (void)recoverWebView {
    if (self.tornDown || !self.webView || !self.markup) return;
    NSTimeInterval now = NSProcessInfo.processInfo.systemUptime;
    if (self.recoveryWindowStart <= 0 || (now - self.recoveryWindowStart) > 30.0) {
        self.recoveryWindowStart = now;
        self.recoveryCount = 0;
    }
    if (self.recoveryCount >= 3) {
        self.webView.hidden = NO;
        return;
    }
    self.recoveryCount += 1;
    self.committed = NO;
    self.presented = NO;
    self.allowsInitialBlank = YES;
    self.currentNavigation = [self.webView loadHTMLString:self.markup baseURL:nil];
}

- (BOOL)enforceSingleInstance {
    NSString *bundleId = NSBundle.mainBundle.bundleIdentifier;
    if (!bundleId.length) return YES;
    pid_t myPid = NSProcessInfo.processInfo.processIdentifier;
    NSString *myPath = NSBundle.mainBundle.bundlePath ?: @"";
    BOOL iAmCanonical = [myPath isEqualToString:@"/Applications/PiuLink.app"];
    NSArray<NSRunningApplication *> *others =
        [NSRunningApplication runningApplicationsWithBundleIdentifier:bundleId];
    for (NSRunningApplication *other in others) {
        if (other.processIdentifier == myPid || other.terminated) continue;
        NSString *otherPath = other.bundleURL.path ?: @"";
        if (iAmCanonical && ![otherPath isEqualToString:@"/Applications/PiuLink.app"]) {
            [other terminate];
            continue;
        }
        [other activateWithOptions:0];
        return NO;
    }
    return YES;
}

- (void)applicationDidFinishLaunching:(NSNotification *)notification {
    (void)notification;
    if (![self enforceSingleInstance]) {
        [NSApp terminate:nil];
        return;
    }
    [self installMainMenu];
    [self syncSystemAccessibilityToRust];
    [NSWorkspace.sharedWorkspace.notificationCenter
        addObserver:self
           selector:@selector(accessibilityOptionsDidChange:)
               name:NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification
             object:nil];

    NSRect frame = NSMakeRect(0, 0, 1080, 720);
    // Match canonical PiuLink.Mac MainWindow.cs standard macOS titlebar so traffic lights never overlap #p-titlebar.
    NSWindowStyleMask style = NSWindowStyleMaskTitled | NSWindowStyleMaskClosable |
                              NSWindowStyleMaskMiniaturizable | NSWindowStyleMaskResizable;
    self.window = [[NSWindow alloc] initWithContentRect:frame
                                              styleMask:style
                                                backing:NSBackingStoreBuffered
                                                  defer:NO];
    self.window.releasedWhenClosed = NO;
    self.window.delegate = self;
    self.window.title = @"PiuLink";
    self.window.opaque = NO;
    self.window.backgroundColor = NSColor.clearColor;
    self.window.minSize = NSMakeSize(820, 560);
    [self.window center];

    self.vibrancyView = [[NSVisualEffectView alloc] initWithFrame:self.window.contentView.bounds];
    self.vibrancyView.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    self.vibrancyView.blendingMode = NSVisualEffectBlendingModeBehindWindow;
    self.vibrancyView.material = NSVisualEffectMaterialUnderWindowBackground;
    self.vibrancyView.state = NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceTransparency
        ? NSVisualEffectStateInactive
        : NSVisualEffectStateActive;
    self.window.contentView = self.vibrancyView;

    WKWebViewConfiguration *cfg = [WKWebViewConfiguration new];
    cfg.websiteDataStore = WKWebsiteDataStore.defaultDataStore;
    cfg.preferences.javaScriptCanOpenWindowsAutomatically = NO;
    PLRustMacScriptSink *sink = [PLRustMacScriptSink new];
    sink.owner = self;
    [cfg.userContentController addScriptMessageHandler:sink name:@"piulink"];

    self.webView = [[PLRustMacWebView alloc] initWithFrame:self.vibrancyView.bounds configuration:cfg];
    self.webView.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    self.webView.navigationDelegate = self;
    self.webView.UIDelegate = self;
    self.webView.hidden = YES;
    if (@available(macOS 12.0, *)) {
        self.webView.underPageBackgroundColor = NSColor.clearColor;
    }
    [self.vibrancyView addSubview:self.webView];
    self.allowsInitialBlank = YES;
    self.currentNavigation = [self.webView loadHTMLString:self.markup baseURL:nil];

    [self installStatusItem];
    [NSWorkspace.sharedWorkspace.notificationCenter addObserver:self
                                                     selector:@selector(workspaceDidWake:)
                                                         name:NSWorkspaceScreensDidWakeNotification
                                                       object:nil];
    [NSWorkspace.sharedWorkspace.notificationCenter addObserver:self
                                                     selector:@selector(workspaceDidWake:)
                                                         name:NSWorkspaceSessionDidBecomeActiveNotification
                                                       object:nil];
    [NSNotificationCenter.defaultCenter addObserver:self
                                           selector:@selector(applicationDidBecomeActiveNotification:)
                                               name:NSApplicationDidBecomeActiveNotification
                                             object:NSApp];

    [self.window makeKeyAndOrderFront:nil];
    [NSApp activateIgnoringOtherApps:YES];

    __weak typeof(self) weakSelf = self;
    self.pollTimer = [NSTimer scheduledTimerWithTimeInterval:0.15 repeats:YES block:^(NSTimer *timer) {
        (void)timer;
        PLRustMacShell *strong = weakSelf;
        if (!strong || strong.tornDown || !strong.app || !strong.committed) return;
        if (pl_apple_app_poll_dirty(strong.app) != 0) {
            [strong pushRustState];
        }
    }];
}

- (void)installStatusItem {
    if (self.statusItem) return;
    self.statusItem = [[NSStatusBar systemStatusBar] statusItemWithLength:NSVariableStatusItemLength];
    if (self.statusItem.button) {
        self.statusItem.button.title = @"PiuLink";
        if (@available(macOS 11.0, *)) {
            NSImage *img = [NSImage imageWithSystemSymbolName:@"display.2" accessibilityDescription:@"PiuLink"];
            if (img) {
                img.template = YES;
                self.statusItem.button.image = img;
                self.statusItem.button.title = @"";
            }
        }
    }
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@"PiuLink"];
    menu.autoenablesItems = NO;
    self.trayStatusMenuItem = [menu addItemWithTitle:@"主机状态：检查中…" action:nil keyEquivalent:@""];
    self.trayStatusMenuItem.enabled = NO;
    self.trayClientMenuItem = [menu addItemWithTitle:@"当前连接：空闲（0 台在线）" action:nil keyEquivalent:@""];
    self.trayClientMenuItem.enabled = NO;
    self.trayCopyAddressMenuItem = [menu addItemWithTitle:@"复制本机局域网地址" action:@selector(copyPrimaryAddressFromTray:) keyEquivalent:@""];
    self.trayCopyAddressMenuItem.target = self;
    [menu addItem:[NSMenuItem separatorItem]];
    NSMenuItem *openItem = [menu addItemWithTitle:@"打开 PiuLink 主界面" action:@selector(showMainWindowFromTray:) keyEquivalent:@""];
    openItem.target = self;
    [menu addItem:[NSMenuItem separatorItem]];
    [menu addItemWithTitle:@"退出 PiuLink" action:@selector(terminate:) keyEquivalent:@"q"];
    self.statusItem.menu = menu;
}

- (void)copyPrimaryAddressFromTray:(id)sender {
    (void)sender;
    if (self.cachedPrimaryAddress.length > 0) {
        [self copyTextToPasteboard:self.cachedPrimaryAddress];
    }
}

- (void)toggleHostFromTray:(id)sender {
    (void)sender;
    if (self.tornDown || !self.app) return;
    char *r = pl_apple_app_dispatch_mac_json(self.app, "{\"action\":\"host-toggle-service\"}");
    NSString *errMsg = nil;
    if (r) {
        NSData *data = [NSData dataWithBytes:r length:strlen(r)];
        pl_apple_app_free_string(r);
        NSDictionary *parsed = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
        if ([parsed isKindOfClass:NSDictionary.class] && ![parsed[@"ok"] boolValue]) {
            NSString *msg = [parsed[@"message"] isKindOfClass:NSString.class] ? parsed[@"message"] : nil;
            errMsg = msg.length > 0 ? msg : @"切换本机共享服务失败。";
        }
    }
    [self pushRustState];
    if (errMsg.length > 0) {
        NSAlert *alert = [[NSAlert alloc] init];
        alert.alertStyle = NSAlertStyleWarning;
        alert.messageText = @"本机共享服务操作失败";
        alert.informativeText = errMsg;
        [alert addButtonWithTitle:@"好"];
        [NSApp activateIgnoringOtherApps:YES];
        [alert runModal];
    }
}

- (void)showMainWindowFromTray:(id)sender {
    (void)sender;
    if (self.tornDown || !self.window) return;
    [self.window makeKeyAndOrderFront:nil];
    [NSApp activateIgnoringOtherApps:YES];
}

- (void)workspaceDidWake:(NSNotification *)notification {
    (void)notification;
    if (self.tornDown || !self.app) return;
    char *r = pl_apple_app_dispatch_mac_json(self.app, "{\"action\":\"host-refresh\"}");
    if (r) pl_apple_app_free_string(r);
    [self pushRustState];
}

- (BOOL)windowShouldClose:(NSWindow *)sender {
    [sender orderOut:nil];
    return NO;
}

- (BOOL)applicationShouldHandleReopen:(NSApplication *)sender hasVisibleWindows:(BOOL)flag {
    (void)sender;
    if (!flag && self.window) {
        [self.window makeKeyAndOrderFront:nil];
        [NSApp activateIgnoringOtherApps:YES];
    }
    return YES;
}

- (void)windowWillClose:(NSNotification *)notification {
    (void)notification;
    [self teardown];
}

- (void)applicationWillTerminate:(NSNotification *)notification {
    (void)notification;
    [self teardown];
}

- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(NSApplication *)sender {
    (void)sender;
    return NO;
}

- (void)webView:(WKWebView *)webView didFinishNavigation:(WKNavigation *)navigation {
    (void)webView;
    if (self.tornDown || (self.currentNavigation && navigation != self.currentNavigation)) return;
    self.allowsInitialBlank = NO;
    self.committed = YES;
    self.recoveryCount = 0;
    [self pushRustState];
}

- (void)webView:(WKWebView *)webView didFailProvisionalNavigation:(WKNavigation *)navigation withError:(NSError *)error {
    (void)webView;
    if (self.tornDown || error.code == NSURLErrorCancelled) return;
    if (self.currentNavigation && navigation != self.currentNavigation) return;
    [self recoverWebView];
}

- (void)webView:(WKWebView *)webView didFailNavigation:(WKNavigation *)navigation withError:(NSError *)error {
    (void)webView;
    if (self.tornDown || error.code == NSURLErrorCancelled) return;
    if (self.currentNavigation && navigation != self.currentNavigation) return;
    [self recoverWebView];
}

- (void)webViewWebContentProcessDidTerminate:(WKWebView *)webView {
    (void)webView;
    [self recoverWebView];
}

- (void)webView:(WKWebView *)webView decidePolicyForNavigationAction:(WKNavigationAction *)action
decisionHandler:(void (^)(WKNavigationActionPolicy))decide {
    (void)webView;
    BOOL isBlank = self.allowsInitialBlank && action.targetFrame.mainFrame &&
        [action.request.URL.absoluteString isEqualToString:@"about:blank"];
    decide(isBlank ? WKNavigationActionPolicyAllow : WKNavigationActionPolicyCancel);
}

- (BOOL)isRunningFromAppTranslocation {
    NSString *path = NSBundle.mainBundle.bundleURL.path ?: @"";
    return [path containsString:@"/AppTranslocation/"];
}

- (NSURL *)resolvedMacAppBundleURL {
    NSURL *mainURL = NSBundle.mainBundle.bundleURL;
    BOOL translocated = [self isRunningFromAppTranslocation];
    if (!translocated && mainURL && [mainURL.pathExtension.lowercaseString isEqualToString:@"app"]) {
        NSString *plist = [mainURL.path stringByAppendingPathComponent:@"Contents/Info.plist"];
        if ([NSFileManager.defaultManager fileExistsAtPath:plist]) {
            return mainURL;
        }
    }
    NSString *fallback = @"/Applications/PiuLink.app";
    if ([NSFileManager.defaultManager fileExistsAtPath:[fallback stringByAppendingPathComponent:@"Contents/Info.plist"]]) {
        return [NSURL fileURLWithPath:fallback];
    }
    if (mainURL && [mainURL.pathExtension.lowercaseString isEqualToString:@"app"]) {
        NSString *plist = [mainURL.path stringByAppendingPathComponent:@"Contents/Info.plist"];
        if ([NSFileManager.defaultManager fileExistsAtPath:plist]) {
            return mainURL;
        }
    }
    return nil;
}

- (void)closePermissionGuide {
    [self.permissionPollTimer invalidate];
    self.permissionPollTimer = nil;
    if (self.permissionGuidePanel) {
        [self.permissionGuidePanel orderOut:nil];
        [self.permissionGuidePanel close];
        self.permissionGuidePanel = nil;
    }
    self.permissionGuideKind = nil;
}

- (void)closePermissionGuideFromButton:(id)sender {
    (void)sender;
    [self closePermissionGuide];
}

- (void)showPermissionGuideForKind:(NSString *)kind {
    if (self.tornDown) return;
    BOOL isScreen = [kind isEqualToString:@"screen"];
    if (!isScreen && ![kind isEqualToString:@"accessibility"]) return;

    if (!isScreen) {
        NSDictionary *opts = @{(__bridge id)kAXTrustedCheckOptionPrompt: @YES};
        AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)opts);
    }

    [self closePermissionGuide];
    self.permissionGuideKind = kind;

    NSURL *bundleURL = [self resolvedMacAppBundleURL];
    NSOperatingSystemVersion osVer = NSProcessInfo.processInfo.operatingSystemVersion;
    BOOL isModernProtectionUi = osVer.majorVersion >= 26;
    NSString *pane = isScreen
        ? @"录屏与系统录音"
        : (isModernProtectionUi ? @"系统与 App 保护覆盖（原辅助功能）" : @"辅助功能");

    NSRect panelRect = NSMakeRect(0, 0, 356, isModernProtectionUi && !isScreen ? 286 : 254);
    NSWindowStyleMask style = NSWindowStyleMaskTitled | NSWindowStyleMaskClosable |
                              NSWindowStyleMaskUtilityWindow | NSWindowStyleMaskNonactivatingPanel;
    NSPanel *panel = [[NSPanel alloc] initWithContentRect:panelRect
                                                styleMask:style
                                                  backing:NSBackingStoreBuffered
                                                    defer:NO];
    panel.title = isScreen ? @"允许录屏与系统录音" : @"允许远程键鼠控制";
    panel.floatingPanel = YES;
    panel.level = NSFloatingWindowLevel;
    panel.hidesOnDeactivate = NO;
    panel.releasedWhenClosed = NO;
    panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary;

    NSScreen *screen = self.window.screen ?: NSScreen.mainScreen;
    if (screen) {
        NSRect vis = screen.visibleFrame;
        NSPoint origin = NSMakePoint(vis.origin.x + 24.0, vis.origin.y + 42.0);
        [panel setFrameOrigin:origin];
    }

    NSView *content = [[NSView alloc] initWithFrame:panelRect];
    CGFloat contentH = panelRect.size.height;

    BOOL translocated = [self isRunningFromAppTranslocation];
    NSString *promptText;
    if (translocated) {
        promptText = @"当前正运行在 macOS 临时沙盒路径（App Translocation），请先退出并将 PiuLink.app 移入 /Applications 后再授权。";
    } else if (!isScreen && isModernProtectionUi) {
        promptText = bundleURL
            ? @"新版 macOS 路径为「系统与 App 保护覆盖」：先把下方 PiuLink 拖入列表（或点「＋」添加），再点 PiuLink 右侧「(i)」图标，放行控制权限并点「完成」。"
            : @"新版 macOS 路径为「系统与 App 保护覆盖」：点列表「＋」添加 /Applications/PiuLink.app，再点 PiuLink 右侧「(i)」图标放行控制权限并点「完成」。";
    } else if (isScreen) {
        promptText = bundleURL
            ? @"把下面的 PiuLink 拖到「录屏与系统录音」列表并打开开关；授权后点击「退出并重新打开」立即生效。"
            : @"在「录屏与系统录音」列表点「＋」选择 PiuLink 并打开开关；授权后点击「退出并重新打开」立即生效。";
    } else {
        promptText = bundleURL
            ? [NSString stringWithFormat:@"把下面的 PiuLink 拖到「%@」列表，然后打开它的开关。", pane]
            : [NSString stringWithFormat:@"在「%@」列表点「＋」，选择 PiuLink 并打开开关。", pane];
    }
    CGFloat promptH = (!isScreen && isModernProtectionUi) ? 74.0 : 52.0;
    NSTextField *prompt = [NSTextField wrappingLabelWithString:promptText];
    prompt.frame = NSMakeRect(18.0, contentH - promptH - 14.0, 320.0, promptH);
    prompt.font = [NSFont systemFontOfSize:12.5 weight:NSFontWeightMedium];
    if (translocated) {
        prompt.textColor = NSColor.systemOrangeColor;
    }
    [content addSubview:prompt];

    CGFloat tileY = (!isScreen && isModernProtectionUi) ? 102.0 : 94.0;
    PLPermissionDragTileView *tile = [[PLPermissionDragTileView alloc] initWithFrame:NSMakeRect(118.0, tileY, 120.0, 84.0)
                                                                           bundleURL:bundleURL];
    [content addSubview:tile];

    NSString *fallbackText = (!isScreen && isModernProtectionUi)
        ? @"提示：在 PiuLink 的「(i)」详情页可点「＋」添加需放行的 App 或允许控制 Mac；覆盖升级后若无效请先点「重置旧版权限记录」。"
        : @"也可以点列表下方的「＋」选择 /Applications/PiuLink.app；覆盖升级后若开关已开但无效，请先点「重置旧版权限记录」。";
    NSTextField *fallback = [NSTextField wrappingLabelWithString:fallbackText];
    fallback.frame = NSMakeRect(18.0, 44.0, 320.0, 46.0);
    fallback.font = [NSFont systemFontOfSize:11.5];
    fallback.textColor = NSColor.secondaryLabelColor;
    [content addSubview:fallback];

    NSButton *closeBtn = [NSButton buttonWithTitle:@"关闭" target:self action:@selector(closePermissionGuideFromButton:)];
    closeBtn.bezelStyle = NSBezelStyleRounded;
    closeBtn.frame = NSMakeRect(270.0, 10.0, 68.0, 28.0);
    [content addSubview:closeBtn];

    panel.contentView = content;
    self.permissionGuidePanel = panel;
    [panel orderFrontRegardless];

    __weak typeof(self) weakSelf = self;
    self.permissionPollTimer = [NSTimer scheduledTimerWithTimeInterval:3.0 repeats:YES block:^(NSTimer *timer) {
        (void)timer;
        PLRustMacShell *strong = weakSelf;
        if (!strong || strong.tornDown || !strong.app || !strong.permissionGuidePanel.isVisible) return;
        char *r = pl_apple_app_dispatch_mac_json(strong.app, "{\"action\":\"host-settings-cmd\",\"cmd\":\"recheck-permissions\"}");
        if (r) pl_apple_app_free_string(r);
        [strong checkPermissionGuideCompletion];
        [strong pushRustState];
    }];
}

- (void)checkPermissionGuideCompletion {
    if (self.tornDown || !self.app || !self.permissionGuidePanel) return;
    char *stateRaw = pl_apple_app_state_json(self.app);
    if (!stateRaw) return;
    NSString *stateStr = [NSString stringWithUTF8String:stateRaw];
    pl_apple_app_free_string(stateRaw);
    NSDictionary *st = [self parseStateDictionaryFromJSON:stateStr];
    NSDictionary *hs = [st[@"hostSettings"] isKindOfClass:NSDictionary.class] ? st[@"hostSettings"] : nil;
    if (!hs) return;
    BOOL screenOk = [hs[@"screenAccessAllowed"] boolValue];
    BOOL inputOk = [hs[@"inputAccessAllowed"] boolValue];
    if ([self.permissionGuideKind isEqualToString:@"screen"] && screenOk) {
        if (!inputOk) {
            [self showPermissionGuideForKind:@"accessibility"];
            [self openValidatedURLString:@"x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
                          allowedSchemes:@[@"x-apple.systempreferences"]];
        } else {
            [self closePermissionGuide];
        }
    } else if ([self.permissionGuideKind isEqualToString:@"accessibility"] && inputOk) {
        [self closePermissionGuide];
    }
}

- (void)applicationDidBecomeActiveNotification:(NSNotification *)notification {
    (void)notification;
    if (self.tornDown || !self.app || !self.committed) return;
    char *r = pl_apple_app_dispatch_mac_json(self.app, "{\"action\":\"host-refresh\"}");
    if (r) pl_apple_app_free_string(r);
    [self checkPermissionGuideCompletion];
    [self pushRustState];
}

- (BOOL)isAllowedLocalPath:(NSString *)canonicalPath {
    if (!canonicalPath.length) return NO;
    NSString *ext = canonicalPath.pathExtension.lowercaseString;
    NSSet<NSString *> *blockedExts = [NSSet setWithArray:@[
        @"app", @"command", @"pkg", @"mpkg", @"terminal", @"sh", @"bash", @"zsh",
        @"scpt", @"applescript", @"workflow", @"dmg", @"exe", @"bat", @"cmd", @"action"
    ]];
    if (ext.length > 0 && [blockedExts containsObject:ext]) {
        return NO;
    }
    NSString *home = NSHomeDirectory();
    NSArray<NSString *> *allowedRoots = @[
        [home stringByAppendingPathComponent:@"Library/Application Support/PiuLink"],
        [home stringByAppendingPathComponent:@"Library/Logs/PiuLink"],
        [home stringByAppendingPathComponent:@"Downloads/PiuLink"],
        NSTemporaryDirectory()
    ];
    for (NSString *rawRoot in allowedRoots) {
        if (!rawRoot.length) continue;
        NSString *root = [[NSURL fileURLWithPath:rawRoot] URLByResolvingSymlinksInPath].URLByStandardizingPath.path;
        if (!root.length) continue;
        if ([canonicalPath isEqualToString:root]) return YES;
        NSString *prefix = [root hasSuffix:@"/"] ? root : [root stringByAppendingString:@"/"];
        if ([canonicalPath hasPrefix:prefix]) return YES;
    }
    return NO;
}

- (void)openValidatedURLString:(NSString *)urlString allowedSchemes:(NSArray<NSString *> *)schemes {
    if (![urlString isKindOfClass:NSString.class] || urlString.length == 0) return;
    if ([urlString.lowercaseString hasPrefix:@"file://"] && [schemes containsObject:@"file"]) {
        NSURL *parsed = [NSURL URLWithString:urlString];
        NSURL *rawFileURL = (parsed && parsed.isFileURL && parsed.path.length > 0)
            ? parsed
            : [NSURL fileURLWithPath:([urlString substringFromIndex:7].stringByRemovingPercentEncoding ?: [urlString substringFromIndex:7])];
        if (!rawFileURL || !rawFileURL.isFileURL) return;
        NSURL *resolvedURL = [[rawFileURL URLByResolvingSymlinksInPath] URLByStandardizingPath];
        NSString *canonicalPath = resolvedURL.path;
        if (![self isAllowedLocalPath:canonicalPath]) return;
        BOOL isDir = NO;
        if (![NSFileManager.defaultManager fileExistsAtPath:canonicalPath isDirectory:&isDir]) return;
        [NSWorkspace.sharedWorkspace activateFileViewerSelectingURLs:@[resolvedURL]];
        return;
    }
    NSURL *url = [NSURL URLWithString:urlString];
    if (!url || !url.scheme.length) return;
    NSString *scheme = url.scheme.lowercaseString;
    if (![schemes containsObject:scheme]) return;
    [NSWorkspace.sharedWorkspace openURL:url];
}

- (BOOL)copyTextToPasteboard:(NSString *)text {
    if (![text isKindOfClass:NSString.class] || text.length == 0) return NO;
    NSPasteboard *pb = [NSPasteboard generalPasteboard];
    [pb clearContents];
    return [pb setString:text forType:NSPasteboardTypeString];
}

- (void)webView:(WKWebView *)webView
    runJavaScriptAlertPanelWithMessage:(NSString *)message
                      initiatedByFrame:(WKFrameInfo *)frame
                     completionHandler:(void (^)(void))completionHandler {
    (void)webView; (void)frame;
    NSAlert *alert = [[NSAlert alloc] init];
    alert.messageText = @"PiuLink";
    alert.informativeText = message ?: @"";
    [alert addButtonWithTitle:@"好"];
    if (self.window) {
        [alert beginSheetModalForWindow:self.window completionHandler:^(NSModalResponse returnCode) {
            (void)returnCode;
            completionHandler();
        }];
    } else {
        [alert runModal];
        completionHandler();
    }
}

- (void)webView:(WKWebView *)webView
    runJavaScriptConfirmPanelWithMessage:(NSString *)message
                        initiatedByFrame:(WKFrameInfo *)frame
                       completionHandler:(void (^)(BOOL result))completionHandler {
    (void)webView; (void)frame;
    NSAlert *alert = [[NSAlert alloc] init];
    alert.messageText = @"确认操作";
    alert.informativeText = message ?: @"";
    [alert addButtonWithTitle:@"确定"];
    [alert addButtonWithTitle:@"取消"];
    if (self.window) {
        [alert beginSheetModalForWindow:self.window completionHandler:^(NSModalResponse returnCode) {
            completionHandler(returnCode == NSAlertFirstButtonReturn);
        }];
    } else {
        BOOL ok = ([alert runModal] == NSAlertFirstButtonReturn);
        completionHandler(ok);
    }
}

- (void)handleScriptMessage:(WKScriptMessage *)message {
    if (self.tornDown || !self.app || !message.frameInfo.mainFrame || ![message.body isKindOfClass:NSString.class]) return;
    NSString *json = (NSString *)message.body;
    const char *utf8 = json.UTF8String;
    if (!utf8 || strlen(utf8) > 32768) return;

    // Intercept paste so the Rust controller receives real macOS NSPasteboard text.
    NSData *inData = [json dataUsingEncoding:NSUTF8StringEncoding];
    NSDictionary *inDict = inData ? [NSJSONSerialization JSONObjectWithData:inData options:0 error:nil] : nil;
    if ([inDict isKindOfClass:NSDictionary.class] &&
        [inDict[@"action"] isKindOfClass:NSString.class]) {
        NSString *inAct = inDict[@"action"];
        if ([inAct isEqualToString:@"paste"]) {
            NSString *clip = [[NSPasteboard generalPasteboard] stringForType:NSPasteboardTypeString];
            if (clip.length > 0 && clip.length <= 4096) {
                NSMutableDictionary *mut = [inDict mutableCopy];
                mut[@"text"] = clip;
                NSData *patched = [NSJSONSerialization dataWithJSONObject:mut options:0 error:nil];
                if (patched) {
                    NSString *patchedStr = [[NSString alloc] initWithData:patched encoding:NSUTF8StringEncoding];
                    if (patchedStr.UTF8String) {
                        json = patchedStr;
                        utf8 = json.UTF8String;
                    }
                }
            }
        } else if ([inAct isEqualToString:@"host-onboarding-copy-template"]) {
            BOOL copied = [self copyTextToPasteboard:inDict[@"text"]];
            NSMutableDictionary *mut = [inDict mutableCopy];
            mut[@"copied"] = @(copied);
            NSData *patched = [NSJSONSerialization dataWithJSONObject:mut options:0 error:nil];
            if (patched) {
                NSString *patchedStr = [[NSString alloc] initWithData:patched encoding:NSUTF8StringEncoding];
                if (patchedStr.UTF8String) {
                    json = patchedStr;
                    utf8 = json.UTF8String;
                }
            }
        } else if (([inAct isEqualToString:@"transfer"] ||
                    [inAct isEqualToString:@"transfer-folder"] ||
                    [inAct isEqualToString:@"host-send-files"] ||
                    [inAct isEqualToString:@"send-file"] ||
                    (([inAct isEqualToString:@"host-settings-cmd"] ||
                      [inAct isEqualToString:@"host-settings-action"]) &&
                     [inDict[@"cmd"] isKindOfClass:NSString.class] &&
                     [(NSString *)inDict[@"cmd"] isEqualToString:@"send-files"])) &&
                   (![inDict[@"path"] isKindOfClass:NSString.class] || ((NSString *)inDict[@"path"]).length == 0)) {
            NSOpenPanel *panel = [NSOpenPanel openPanel];
            BOOL isDir = [inAct isEqualToString:@"transfer-folder"];
            panel.canChooseFiles = !isDir;
            panel.canChooseDirectories = isDir;
            panel.allowsMultipleSelection = NO;
            if ([panel runModal] == NSModalResponseOK && panel.URL.path.length > 0) {
                NSMutableDictionary *mut = [inDict mutableCopy];
                mut[@"path"] = panel.URL.path;
                mut[@"directory"] = @(isDir);
                NSData *patched = [NSJSONSerialization dataWithJSONObject:mut options:0 error:nil];
                if (patched) {
                    NSString *patchedStr = [[NSString alloc] initWithData:patched encoding:NSUTF8StringEncoding];
                    if (patchedStr.UTF8String) {
                        json = patchedStr;
                        utf8 = json.UTF8String;
                    }
                }
            } else {
                return;
            }
        }
    }

    char *resp = pl_apple_app_dispatch_mac_json(self.app, utf8);
    if (resp) {
        NSData *data = [NSData dataWithBytes:resp length:strlen(resp)];
        pl_apple_app_free_string(resp);
        NSDictionary *parsed = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
        if ([parsed isKindOfClass:NSDictionary.class]) {
            NSString *act = parsed[@"action"];
            if ([act isEqualToString:@"quit"]) {
                [NSApp terminate:nil];
                return;
            }
            if ([act isEqualToString:@"minimize"]) {
                [self.window miniaturize:nil];
            } else if ([act isEqualToString:@"maximize"]) {
                [self.window zoom:nil];
            } else if ([act isEqualToString:@"host-invite-copy"] || [act isEqualToString:@"host-copy-address"] || [act isEqualToString:@"host-copy-remote-code"] || [act isEqualToString:@"host-copy-temp-password"] || [act isEqualToString:@"copy-logs"]) {
                char *stateRaw = pl_apple_app_state_json(self.app);
                if (stateRaw) {
                    NSString *stateStr = [NSString stringWithUTF8String:stateRaw];
                    pl_apple_app_free_string(stateRaw);
                    NSDictionary *st = [self parseStateDictionaryFromJSON:stateStr];
                    if ([act isEqualToString:@"host-invite-copy"]) {
                        NSDictionary *hs = [st[@"hostSettings"] isKindOfClass:NSDictionary.class] ? st[@"hostSettings"] : nil;
                        [self copyTextToPasteboard:hs[@"inviteLink"]];
                    } else if ([act isEqualToString:@"host-copy-remote-code"]) {
                        NSDictionary *hs = [st[@"hostSettings"] isKindOfClass:NSDictionary.class] ? st[@"hostSettings"] : nil;
                        [self copyTextToPasteboard:hs[@"remoteCode"]];
                    } else if ([act isEqualToString:@"host-copy-temp-password"]) {
                        NSDictionary *hs = [st[@"hostSettings"] isKindOfClass:NSDictionary.class] ? st[@"hostSettings"] : nil;
                        [self copyTextToPasteboard:hs[@"tempPassword"]];
                    } else if ([act isEqualToString:@"host-copy-address"]) {
                        NSDictionary *hs = [st[@"hostSettings"] isKindOfClass:NSDictionary.class] ? st[@"hostSettings"] : nil;
                        NSArray *addrs = [hs[@"addresses"] isKindOfClass:NSArray.class] ? hs[@"addresses"] : nil;
                        NSString *primary = (addrs.count > 0 && [addrs.firstObject isKindOfClass:NSString.class])
                            ? addrs.firstObject
                            : [NSString stringWithFormat:@"127.0.0.1:%@", hs[@"port"] ?: @48989];
                        [self copyTextToPasteboard:primary];
                    } else {
                        [self copyTextToPasteboard:st[@"logsText"]];
                    }
                }
            }
            if ([parsed[@"requiresPasswordVerification"] isKindOfClass:NSNumber.class] &&
                [parsed[@"requiresPasswordVerification"] boolValue]) {
                NSAlert *alert = [[NSAlert alloc] init];
                alert.messageText = @"验证主机连接密码";
                alert.informativeText = @"授予设备永久信任前，请输入当前主机连接密码：";
                [alert addButtonWithTitle:@"确认信任"];
                [alert addButtonWithTitle:@"取消"];
                NSSecureTextField *pwdField = [[NSSecureTextField alloc] initWithFrame:NSMakeRect(0, 0, 240, 24)];
                alert.accessoryView = pwdField;
                [alert layout];
                alert.window.initialFirstResponder = pwdField;
                [NSApp activateIgnoringOtherApps:YES];
                if ([alert runModal] == NSAlertFirstButtonReturn && pwdField.stringValue.length > 0) {
                    NSString *retryAction = ([inDict[@"action"] isEqualToString:@"host-paired-trust"])
                        ? @"host-paired-trust"
                        : @"host-approval-trust";
                    NSMutableDictionary *retry = [@{
                        @"action": retryAction,
                        @"passwordVerified": @YES,
                        @"password": pwdField.stringValue
                    } mutableCopy];
                    if (inDict[@"id"]) {
                        retry[@"id"] = inDict[@"id"];
                    }
                    NSData *rd = [NSJSONSerialization dataWithJSONObject:retry options:0 error:nil];
                    if (rd) {
                        NSString *rs = [[NSString alloc] initWithData:rd encoding:NSUTF8StringEncoding];
                        char *rr = pl_apple_app_dispatch_mac_json(self.app, rs.UTF8String);
                        if (rr) {
                            NSData *retryData = [NSData dataWithBytes:rr length:strlen(rr)];
                            pl_apple_app_free_string(rr);
                            NSDictionary *retryParsed = [NSJSONSerialization JSONObjectWithData:retryData options:0 error:nil];
                            if ([retryParsed isKindOfClass:NSDictionary.class] && ![retryParsed[@"ok"] boolValue]) {
                                NSString *retryMsg = [retryParsed[@"message"] isKindOfClass:NSString.class]
                                    ? retryParsed[@"message"]
                                    : nil;
                                NSAlert *errAlert = [[NSAlert alloc] init];
                                errAlert.alertStyle = NSAlertStyleWarning;
                                errAlert.messageText = @"密码验证失败";
                                errAlert.informativeText = retryMsg.length > 0 ? retryMsg : @"主机连接密码不正确，请重试。";
                                [errAlert addButtonWithTitle:@"好"];
                                [NSApp activateIgnoringOtherApps:YES];
                                [errAlert runModal];
                            }
                        }
                    }
                }
            }
            NSString *guide = [parsed[@"permissionGuide"] isKindOfClass:NSString.class] ? parsed[@"permissionGuide"] : nil;
            if ([guide isEqualToString:@"close"]) {
                [self closePermissionGuide];
            } else if ([guide isEqualToString:@"screen"] || [guide isEqualToString:@"accessibility"]) {
                [self showPermissionGuideForKind:guide];
            }
            [self openValidatedURLString:parsed[@"sshUrl"] allowedSchemes:@[@"ssh"]];
            [self openValidatedURLString:parsed[@"externalUrl"]
                          allowedSchemes:@[@"https", @"http", @"file", @"x-apple.systempreferences"]];
        }
    }
    [self pushRustState];
}

@end

int32_t pl_macos_run_window(const char *html, PlAppleApp *app) {
    if (!html || !app) return -1;
    @autoreleasepool {
        NSString *markup = [NSString stringWithUTF8String:html];
        if (!markup) return -2;
        NSApplication *nsApp = [NSApplication sharedApplication];
        [nsApp setActivationPolicy:NSApplicationActivationPolicyRegular];
        PLRustMacShell *shell = [PLRustMacShell new];
        shell.app = app;
        shell.markup = markup;
        gActiveRustMacShell = shell;
        nsApp.delegate = shell;
        [nsApp run];
        [shell teardown];
        nsApp.delegate = nil;
    }
    return 0;
}
