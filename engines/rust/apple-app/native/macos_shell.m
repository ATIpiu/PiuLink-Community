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
@property(nonatomic, assign) BOOL committed;
@property(nonatomic, assign) BOOL presented;
@property(nonatomic, assign) BOOL tornDown;
@property(nonatomic, assign) NSUInteger recoveryCount;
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

- (void)syncWindowAppearanceFromStateJSON:(NSString *)json {
    if (!self.window || !json) return;
    if ([json containsString:@"\"theme\":\"dark\""]) {
        self.window.appearance = [NSAppearance appearanceNamed:NSAppearanceNameDarkAqua];
    } else if ([json containsString:@"\"theme\":\"light\""]) {
        self.window.appearance = [NSAppearance appearanceNamed:NSAppearanceNameAqua];
    } else {
        self.window.appearance = nil;
    }
    BOOL solid = [json containsString:@"\"transparent\":false"];
    self.vibrancyView.state = solid ? NSVisualEffectStateInactive : NSVisualEffectStateActive;
}

- (void)pushRustState {
    if (self.tornDown || !self.committed || !self.app || !self.webView) return;
    char *stateJson = pl_apple_app_state_json(self.app);
    if (!stateJson) return;
    NSString *json = [NSString stringWithUTF8String:stateJson];
    pl_apple_app_free_string(stateJson);
    if (!json) return;
    [self syncWindowAppearanceFromStateJSON:json];
    NSString *js = [NSString stringWithFormat:@"window.PiuLinkRender && window.PiuLinkRender(%@)", json];
    __weak typeof(self) weakSelf = self;
    [self.webView evaluateJavaScript:js completionHandler:^(id result, NSError *error) {
        (void)result;
        PLRustMacShell *strong = weakSelf;
        if (!strong || strong.tornDown || error) return;
        if (!strong.presented) {
            strong.presented = YES;
            strong.webView.hidden = NO;
        }
    }];
}

- (void)teardown {
    if (self.tornDown) return;
    self.tornDown = YES;
    [NSWorkspace.sharedWorkspace.notificationCenter removeObserver:self];
    [self.webView stopLoading];
    [self.webView.configuration.userContentController removeScriptMessageHandlerForName:@"piulink"];
    self.webView.navigationDelegate = nil;
    self.window.delegate = nil;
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
    [self.webView loadHTMLString:self.markup baseURL:nil];
}

- (void)applicationDidFinishLaunching:(NSNotification *)notification {
    (void)notification;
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
    self.vibrancyView.state = NSVisualEffectStateActive;
    self.window.contentView = self.vibrancyView;

    WKWebViewConfiguration *cfg = [WKWebViewConfiguration new];
    cfg.websiteDataStore = WKWebsiteDataStore.nonPersistentDataStore;
    PLRustMacScriptSink *sink = [PLRustMacScriptSink new];
    sink.owner = self;
    [cfg.userContentController addScriptMessageHandler:sink name:@"piulink"];

    self.webView = [[PLRustMacWebView alloc] initWithFrame:self.vibrancyView.bounds configuration:cfg];
    self.webView.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    self.webView.navigationDelegate = self;
    self.webView.hidden = YES;
    [self.webView setValue:@NO forKey:@"drawsBackground"];
    if (@available(macOS 12.0, *)) {
        self.webView.underPageBackgroundColor = NSColor.clearColor;
    }
    [self.vibrancyView addSubview:self.webView];
    [self.webView loadHTMLString:self.markup baseURL:nil];

    [self.window makeKeyAndOrderFront:nil];
    [NSApp activateIgnoringOtherApps:YES];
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
    (void)navigation;
    if (self.tornDown) return;
    self.committed = YES;
    self.recoveryCount = 0;
    [self pushRustState];
}

- (void)webView:(WKWebView *)webView didFailProvisionalNavigation:(WKNavigation *)navigation withError:(NSError *)error {
    (void)webView;
    (void)navigation;
    (void)error;
    [self recoverWebView];
}

- (void)webView:(WKWebView *)webView didFailNavigation:(WKNavigation *)navigation withError:(NSError *)error {
    (void)webView;
    (void)navigation;
    (void)error;
    [self recoverWebView];
}

- (void)webViewWebContentProcessDidTerminate:(WKWebView *)webView {
    (void)webView;
    [self recoverWebView];
}

- (void)webView:(WKWebView *)webView decidePolicyForNavigationAction:(WKNavigationAction *)action
decisionHandler:(void (^)(WKNavigationActionPolicy))decide {
    (void)webView;
    BOOL isBlank = action.targetFrame.mainFrame &&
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

- (void)handleScriptMessage:(WKScriptMessage *)message {
    if (self.tornDown || !self.app || !message.frameInfo.mainFrame || ![message.body isKindOfClass:NSString.class]) return;
    NSString *json = (NSString *)message.body;
    const char *utf8 = json.UTF8String;
    if (!utf8 || strlen(utf8) > 32768) return;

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
            }
            [self openValidatedURLString:parsed[@"sshUrl"] allowedSchemes:@[@"ssh"]];
            [self openValidatedURLString:parsed[@"externalUrl"] allowedSchemes:@[@"https", @"http"]];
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
