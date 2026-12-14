#import <Cocoa/Cocoa.h>
#import <WebKit/WebKit.h>
#include "piulink_apple_app.h"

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

@interface PLRustMacShell : NSObject <NSApplicationDelegate, NSWindowDelegate, WKNavigationDelegate>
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
@property(nonatomic, strong) NSTimer *pollTimer;
@property(nonatomic, strong) NSStatusItem *statusItem;
@property(nonatomic, strong) NSMenuItem *hostToggleMenuItem;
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
    [appMenu addItemWithTitle:@"最小化" action:@selector(performMiniaturize:) keyEquivalent:@"m"];
    [appMenu addItemWithTitle:@"关闭窗口" action:@selector(performClose:) keyEquivalent:@"w"];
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

    NSApp.mainMenu = mainMenu;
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
    NSString *js = [NSString stringWithFormat:@"window.PiuLinkRender && window.PiuLinkRender(%@)", json];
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

- (void)teardown {
    if (self.tornDown) return;
    self.tornDown = YES;
    [self.pollTimer invalidate];
    self.pollTimer = nil;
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

- (void)applicationDidFinishLaunching:(NSNotification *)notification {
    (void)notification;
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
    cfg.websiteDataStore = WKWebsiteDataStore.nonPersistentDataStore;
    cfg.preferences.javaScriptCanOpenWindowsAutomatically = NO;
    PLRustMacScriptSink *sink = [PLRustMacScriptSink new];
    sink.owner = self;
    [cfg.userContentController addScriptMessageHandler:sink name:@"piulink"];

    self.webView = [[PLRustMacWebView alloc] initWithFrame:self.vibrancyView.bounds configuration:cfg];
    self.webView.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    self.webView.navigationDelegate = self;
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

    [self.window makeKeyAndOrderFront:nil];
    [NSApp activateIgnoringOtherApps:YES];

    __weak typeof(self) weakSelf = self;
    self.pollTimer = [NSTimer scheduledTimerWithTimeInterval:0.5 repeats:YES block:^(NSTimer *timer) {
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
    [menu addItemWithTitle:@"打开 PiuLink 主界面" action:@selector(showMainWindowFromTray:) keyEquivalent:@""];
    self.hostToggleMenuItem = [menu addItemWithTitle:@"切换本机共享服务" action:@selector(toggleHostFromTray:) keyEquivalent:@""];
    [menu addItem:[NSMenuItem separatorItem]];
    [menu addItemWithTitle:@"退出 PiuLink" action:@selector(terminate:) keyEquivalent:@"q"];
    for (NSMenuItem *item in menu.itemArray) {
        if (item.action == @selector(showMainWindowFromTray:) || item.action == @selector(toggleHostFromTray:)) {
            item.target = self;
        }
    }
    self.statusItem.menu = menu;
}

- (void)toggleHostFromTray:(id)sender {
    (void)sender;
    if (self.tornDown || !self.app) return;
    char *r = pl_apple_app_dispatch_mac_json(self.app, "{\"action\":\"host-toggle-service\"}");
    if (r) pl_apple_app_free_string(r);
    [self pushRustState];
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
    return YES;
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

- (void)openValidatedURLString:(NSString *)urlString allowedSchemes:(NSArray<NSString *> *)schemes {
    if (![urlString isKindOfClass:NSString.class] || urlString.length == 0) return;
    NSURL *url = [NSURL URLWithString:urlString];
    if (!url || !url.scheme.length) return;
    NSString *scheme = url.scheme.lowercaseString;
    if (![schemes containsObject:scheme]) return;
    [NSWorkspace.sharedWorkspace openURL:url];
}

- (void)copyTextToPasteboard:(NSString *)text {
    if (![text isKindOfClass:NSString.class] || text.length == 0) return;
    NSPasteboard *pb = [NSPasteboard generalPasteboard];
    [pb clearContents];
    [pb setString:text forType:NSPasteboardTypeString];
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
        } else if (([inAct isEqualToString:@"transfer"] ||
                    [inAct isEqualToString:@"transfer-folder"] ||
                    [inAct isEqualToString:@"host-send-files"] ||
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
            } else if ([act isEqualToString:@"host-invite-copy"] || [act isEqualToString:@"copy-logs"]) {
                char *stateRaw = pl_apple_app_state_json(self.app);
                if (stateRaw) {
                    NSString *stateStr = [NSString stringWithUTF8String:stateRaw];
                    pl_apple_app_free_string(stateRaw);
                    NSDictionary *st = [self parseStateDictionaryFromJSON:stateStr];
                    if ([act isEqualToString:@"host-invite-copy"]) {
                        NSDictionary *hs = [st[@"hostSettings"] isKindOfClass:NSDictionary.class] ? st[@"hostSettings"] : nil;
                        [self copyTextToPasteboard:hs[@"inviteLink"]];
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
                if ([alert runModal] == NSAlertFirstButtonReturn && pwdField.stringValue.length > 0) {
                    NSDictionary *retry = @{
                        @"action": @"host-approval-trust",
                        @"passwordVerified": @YES,
                        @"password": pwdField.stringValue
                    };
                    NSData *rd = [NSJSONSerialization dataWithJSONObject:retry options:0 error:nil];
                    if (rd) {
                        NSString *rs = [[NSString alloc] initWithData:rd encoding:NSUTF8StringEncoding];
                        char *rr = pl_apple_app_dispatch_mac_json(self.app, rs.UTF8String);
                        if (rr) pl_apple_app_free_string(rr);
                    }
                }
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
