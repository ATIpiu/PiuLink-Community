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

@interface PLRustMacShell : NSObject <NSApplicationDelegate, NSWindowDelegate, WKScriptMessageHandler, WKNavigationDelegate>
@property(nonatomic, assign) PlAppleApp *app;
@property(nonatomic, copy) NSString *markup;
@property(nonatomic, strong) NSWindow *window;
@property(nonatomic, strong) NSVisualEffectView *vibrancyView;
@property(nonatomic, strong) PLRustMacWebView *webView;
@property(nonatomic, assign) BOOL committed;
@property(nonatomic, assign) BOOL presented;
@end

static PLRustMacShell *gActiveRustMacShell = nil;

@implementation PLRustMacShell

- (void)syncSystemAccessibilityToRust {
    if (!self.app) return;
    BOOL reduceMotion = NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion;
    BOOL reduceTransparency = NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceTransparency;
    NSString *motionPayload = [NSString stringWithFormat:
        @"{\"action\":\"appearance\",\"key\":\"reducedMotion\",\"value\":%@}",
        reduceMotion ? @"true" : @"false"];
    char *r1 = pl_apple_app_dispatch_mac_json(self.app, motionPayload.UTF8String);
    if (r1) pl_apple_app_free_string(r1);
    if (reduceTransparency) {
        char *r2 = pl_apple_app_dispatch_mac_json(
            self.app, "{\"action\":\"appearance\",\"key\":\"transparent\",\"value\":false}");
        if (r2) pl_apple_app_free_string(r2);
    }
}

- (void)accessibilityOptionsDidChange:(NSNotification *)notification {
    (void)notification;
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
    if (!self.committed || !self.app || !self.webView) return;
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
        if (!strong || error) return;
        if (!strong.presented) {
            strong.presented = YES;
            strong.webView.hidden = NO;
        }
    }];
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
    NSWindowStyleMask style = NSWindowStyleMaskTitled | NSWindowStyleMaskClosable |
                              NSWindowStyleMaskMiniaturizable | NSWindowStyleMaskResizable |
                              NSWindowStyleMaskFullSizeContentView;
    self.window = [[NSWindow alloc] initWithContentRect:frame
                                              styleMask:style
                                                backing:NSBackingStoreBuffered
                                                  defer:NO];
    self.window.delegate = self;
    self.window.title = @"PiuLink";
    self.window.titlebarAppearsTransparent = YES;
    self.window.titleVisibility = NSWindowTitleHidden;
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
    [cfg.userContentController addScriptMessageHandler:self name:@"piulink"];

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
    [NSWorkspace.sharedWorkspace.notificationCenter removeObserver:self];
    [self.webView.configuration.userContentController removeScriptMessageHandlerForName:@"piulink"];
    self.webView.navigationDelegate = nil;
    gActiveRustMacShell = nil;
}

- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(NSApplication *)sender {
    (void)sender;
    return YES;
}

- (void)webView:(WKWebView *)webView didFinishNavigation:(WKNavigation *)navigation {
    (void)webView;
    (void)navigation;
    self.committed = YES;
    [self pushRustState];
}

- (void)webView:(WKWebView *)webView decidePolicyForNavigationAction:(WKNavigationAction *)action
decisionHandler:(void (^)(WKNavigationActionPolicy))decide {
    (void)webView;
    BOOL isBlank = action.targetFrame.mainFrame &&
        [action.request.URL.absoluteString isEqualToString:@"about:blank"];
    decide(isBlank ? WKNavigationActionPolicyAllow : WKNavigationActionPolicyCancel);
}

- (void)userContentController:(WKUserContentController *)controller
      didReceiveScriptMessage:(WKScriptMessage *)message {
    (void)controller;
    if (!self.app || !message.frameInfo.mainFrame || ![message.body isKindOfClass:NSString.class]) return;
    NSString *json = (NSString *)message.body;
    const char *utf8 = json.UTF8String;
    if (!utf8 || strlen(utf8) > 32768) return;

    char *resp = pl_apple_app_dispatch_mac_json(self.app, utf8);
    if (resp) {
        NSData *data = [NSData dataWithBytes:resp length:strlen(resp)];
        pl_apple_app_free_string(resp);
        NSDictionary *parsed = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
        NSString *act = [parsed isKindOfClass:NSDictionary.class] ? parsed[@"action"] : nil;
        if ([act isEqualToString:@"quit"]) {
            [NSApp terminate:nil];
            return;
        }
        if ([act isEqualToString:@"minimize"]) {
            [self.window miniaturize:nil];
        } else if ([act isEqualToString:@"maximize"]) {
            [self.window zoom:nil];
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
        gActiveRustMacShell = nil;
    }
    return 0;
}
