#ifndef PL_MATTE_WEB_HOME_H
#define PL_MATTE_WEB_HOME_H

#import <WebKit/WebKit.h>
#import <objc/runtime.h>
#import "PLAndroidTheme.h"
#import "PLStreamGesturesGuide.h"
#include <stdio.h>
#include <arpa/inet.h>

@class PLMatteWebHome;
@interface PLMatteWebMessageSink : NSObject <WKScriptMessageHandler>
@property (nonatomic, weak) PLMatteWebHome *home;
@end

@interface PLMatteWebHome : WKWebView <WKNavigationDelegate>
@property (nonatomic, copy) void (^command)(NSString *, NSArray *);
@property (nonatomic, copy) void (^ready)(void);
@property (nonatomic, copy) void (^fallback)(void);
- (instancetype)initWithPage:(NSURL *)page settings:(NSDictionary *)settings;
- (void)updateSafeArea:(UIEdgeInsets)insets;
- (void)updateSettings:(NSDictionary *)settings;
- (void)updateComputers:(NSArray<NSDictionary *> *)computers;
- (void)selectComputer:(NSString *)identifier;
- (void)updateApps:(NSDictionary *)apps;
- (void)updatePairing:(NSDictionary *)pairing;
- (void)updateConnecting:(BOOL)connecting message:(NSString *)message hostID:(NSString *)hostID;
- (void)toast:(NSString *)message;
- (void)showAddressError:(NSString *)message;
- (void)closeNewConnection;
- (void)openNewConnection;
- (void)receive:(WKScriptMessage *)message;
- (BOOL)usesPage;
- (BOOL)hasPage;
@end

static inline NSString *PLWebJSONString(id value) {
    if (!value) return @"null";
    NSError *jsonError = nil;
    NSData *bytes = [NSJSONSerialization dataWithJSONObject:value options:NSJSONWritingFragmentsAllowed error:&jsonError];
    if (!bytes || jsonError) {
        NSLog(@"PiuLink Matte JSON serialization error: %@", jsonError);
        return @"null";
    }
    return [[NSString alloc] initWithData:bytes encoding:NSUTF8StringEncoding] ?: @"null";
}

static NSDictionary<NSString *, NSNumber *> *PLMatteWebCommands(void) {
    return @{
        @"addManual": @1, @"cancelConnect": @0, @"cancelPairing": @0, @"connectByRemoteCode": @2, @"connectDesktop": @2,
        @"launchApp": @4, @"loadApps": @2, @"openAssistant": @1,
        @"openDeviceRoutes": @1, @"openExternalUrl": @1, @"openFullSettings": @0, @"openGestureGuide": @0,
        @"openHistory": @0, @"openLogs": @0, @"openSetupWizard": @0, @"openSsh": @1,
        @"openTailscale": @0, @"openUpdates": @0, @"quitRunningApp": @1, @"refreshDiscovery": @0,
        @"removeComputer": @1, @"requestOwnerApproval": @0, @"resetHostPrefs": @1, @"scanQr": @0, @"sendFile": @1,
        @"selectHost": @1, @"setPref": @2, @"setRemark": @2, @"setSettingsScope": @1,
        @"submitAccessPassword": @1, @"submitAccessPasswordWithRemember": @2, @"wakeComputer": @1,
    };
}

@implementation PLMatteWebHome {
    NSURL *_page;
    WKNavigation *_navigation;
    NSString *_bridgeInstance;
    BOOL _loaded;
    NSTimeInterval _lastTerminateUptime;
    UIButton *_reloadButton;
    NSString *_selectedComputer;
    NSArray<NSDictionary *> *_computers;
    NSDictionary *_settings;
    UIEdgeInsets _insets;
}

- (void)dealloc {
    [self.configuration.userContentController removeScriptMessageHandlerForName:@"piulink"];
}
- (instancetype)initWithPage:(NSURL *)page settings:(NSDictionary *)settings {
    WKWebViewConfiguration *configuration = [WKWebViewConfiguration new];
    configuration.websiteDataStore = WKWebsiteDataStore.defaultDataStore;
    configuration.preferences.javaScriptCanOpenWindowsAutomatically = NO;
    WKUserContentController *content = configuration.userContentController;
    PLMatteWebMessageSink *sink = [PLMatteWebMessageSink new];
    [content addScriptMessageHandler:sink name:@"piulink"];
    NSString *initial = PLWebJSONString(settings);
    NSString *methods = PLWebJSONString(PLMatteWebCommands().allKeys);
    NSString *script = [NSString stringWithFormat:
        @"(()=>{const bridge=Object.create(null);let prefs=%@;"
         "const instance=Array.from(crypto.getRandomValues(new Uint8Array(16)),byte=>byte.toString(16).padStart(2,'0')).join('');"
         "Object.defineProperty(window,'plBridgeInstance',{value:instance});"
         "for(const method of %@) bridge[method]=(...args)=>window.webkit.messageHandlers.piulink.postMessage({instance,method,args});"
         "bridge.getSettingsJson=()=>JSON.stringify(prefs);"
         "Object.defineProperty(window,'PiuLinkNative',{value:Object.freeze(bridge)});"
         "window.plSetSettings=value=>{prefs=value;const body=document.querySelector('#p-modal .p-modal-body');const prevScroll=body?body.scrollTop:0;if(typeof loadSettingsFromNative==='function')loadSettingsFromNative();if(typeof renderModal==='function' && typeof state!=='undefined' && ['settings','ios_advanced_video','ios_shortcuts','ios_gamepad','ios_self_check','quality','input','audio','about'].includes(state.modal)){renderModal();const nextBody=document.querySelector('#p-modal .p-modal-body');if(nextBody&&prevScroll>0)nextBody.scrollTop=prevScroll;}};"
         "})();", initial, methods];
    [content addUserScript:[[WKUserScript alloc] initWithSource:script injectionTime:WKUserScriptInjectionTimeAtDocumentStart forMainFrameOnly:YES]];
    NSString *v66ThemeCss =
        @"#piulink-app{"
         "--bg:#f5f7fb;--piu-bg:#f5f7fb;--paper:#ffffff;--soft:#f1f4f9;--glass:#ffffffeb;"
         "--text:#182238;--ink:#182238;--sub:#5d6c82;--muted:#5d6c82;--mute:#718096;"
         "--line:#e5eaf1;--hover:#edf1f9;--blue:#315fdf;--accent:#315fdf;--tint:#edf3ff;"
         "--piu-primary:#3261e7;--piu-on-primary:#ffffff;--live:#087f60;--mint:#e2f6ed;"
         "--warn:#ab600c;--sand:#fff3df;--red:#c7424b;--rose:#fff0ef;--veil:#16254447;--knob:#c6cfde;"
         "--piu-glass-edge:#e5eaf1;--piu-input-bg:#ffffff;"
         "color-scheme:light;color:var(--text);background:var(--bg);font-variant-numeric:tabular-nums}"
         "#piulink-app[data-piu-theme='dark']{"
         "--bg:#0e1420;--piu-bg:#0e1420;--paper:#181f2e;--soft:#222c3e;--glass:#181f2ef0;"
         "--text:#f0f4ff;--ink:#f0f4ff;--sub:#b1bdd1;--muted:#b1bdd1;--mute:#96a7bf;"
         "--line:#2c374b;--hover:#2a364c;--blue:#94b7ff;--accent:#94b7ff;--tint:#20365a;"
         "--piu-primary:#3261e7;--piu-on-primary:#ffffff;--live:#63dfb6;--mint:#13392f;"
         "--warn:#ffc97e;--sand:#46331f;--red:#ff949a;--rose:#47212c;--veil:#05091388;--knob:#46546b;"
         "--piu-glass-edge:#2c374b;--piu-input-bg:#222c3e;color-scheme:dark}"
         "@media(prefers-color-scheme:dark){#piulink-app[data-piu-theme='system']{"
         "--bg:#0e1420;--piu-bg:#0e1420;--paper:#181f2e;--soft:#222c3e;--glass:#181f2ef0;"
         "--text:#f0f4ff;--ink:#f0f4ff;--sub:#b1bdd1;--muted:#b1bdd1;--mute:#96a7bf;"
         "--line:#2c374b;--hover:#2a364c;--blue:#94b7ff;--accent:#94b7ff;--tint:#20365a;"
         "--piu-primary:#3261e7;--piu-on-primary:#ffffff;--live:#63dfb6;--mint:#13392f;"
         "--warn:#ffc97e;--sand:#46331f;--red:#ff949a;--rose:#47212c;--veil:#05091388;--knob:#46546b;"
         "--piu-glass-edge:#2c374b;--piu-input-bg:#222c3e;color-scheme:dark}}"
         "#piulink-app #p-window::before{background:var(--bg)!important}"
         "#piulink-app.p-solid[data-piu-theme='dark'] #p-window::before,"
         "#piulink-app.p-solid[data-piu-theme='system'] #p-window::before{background:var(--bg)!important}"
         "#piulink-app.p-solid[data-piu-theme='dark'] #p-modal,"
         "#piulink-app.p-solid[data-piu-theme='system'] #p-modal,"
         "#piulink-app.p-solid[data-piu-theme='dark'] .p-modal-group,"
         "#piulink-app.p-solid[data-piu-theme='system'] .p-modal-group,"
         "#piulink-app.p-solid[data-piu-theme='dark'] .p-hero-card-mobile,"
         "#piulink-app.p-solid[data-piu-theme='system'] .p-hero-card-mobile{background:var(--paper)!important}"
         "#piulink-app .p-fold-cool,#piulink-app .p-fold-light,#piulink-app .p-fold-warm{opacity:.22!important}"
         "#piulink-app .p-topbar-inner,#piulink-app .p-home-inner{max-width:860px!important;width:100%!important;margin:0 auto!important}"
         "#piulink-app .p-hero-card-mobile,#piulink-app .p-modal-group,#piulink-app .p-flat-card,"
         "#piulink-app .p-glass-other-devices,#piulink-app .p-about-card,#piulink-app .p-banner{"
         "background:var(--paper)!important;border:1px solid var(--line)!important;border-radius:16px!important;"
         "box-shadow:0 3px 9px rgba(22,44,83,.025),0 1px 3px rgba(22,44,83,.018)!important;color:var(--text)!important}"
         "#piulink-app .p-hero-card-mobile{border-radius:20px!important;padding:18px!important}"
         "#piulink-app[data-piu-theme='dark'] .p-hero-card-mobile,"
         "#piulink-app[data-piu-theme='dark'] .p-modal-group,"
         "#piulink-app[data-piu-theme='dark'] .p-flat-card,"
         "#piulink-app[data-piu-theme='dark'] .p-glass-other-devices,"
         "#piulink-app[data-piu-theme='dark'] .p-about-card,"
         "#piulink-app[data-piu-theme='dark'] .p-banner{box-shadow:none!important}"
         "@media(prefers-color-scheme:dark){#piulink-app[data-piu-theme='system'] .p-hero-card-mobile,"
         "#piulink-app[data-piu-theme='system'] .p-modal-group,"
         "#piulink-app[data-piu-theme='system'] .p-flat-card,"
         "#piulink-app[data-piu-theme='system'] .p-glass-other-devices,"
         "#piulink-app[data-piu-theme='system'] .p-about-card,"
         "#piulink-app[data-piu-theme='system'] .p-banner{box-shadow:none!important}}"
         "#piulink-app #p-overlay{background:var(--veil)!important}"
         "#piulink-app #p-modal{background:var(--paper)!important;border:1px solid var(--line)!important;"
         "border-radius:21px!important;color:var(--text)!important;box-shadow:0 22px 72px rgba(14,35,65,.20)!important}"
         "#piulink-app .p-modal-head{padding:16px 18px 12px!important;border-bottom:1px solid var(--line)!important}"
         "#piulink-app .p-flat-settings-head{padding:14px 16px 8px!important;border-bottom:0!important;display:flex!important;align-items:center!important;justify-content:space-between!important;gap:10px!important}"
         "#piulink-app .p-ios-head-title{display:inline-flex!important;align-items:center!important;gap:8px!important;font-size:17px!important;font-weight:700!important;color:var(--text)!important}"
         "#piulink-app .p-ios-ver-pill{display:inline-flex!important;align-items:center!important;padding:2px 8px!important;border-radius:999px!important;background:var(--soft)!important;border:1px solid var(--line)!important;color:var(--sub)!important;font-size:11.5px!important;font-weight:600!important}"
         "#piulink-app .p-ios-status-card{margin:0 16px 10px!important;padding:10px 12px!important;border-radius:14px!important;background:var(--soft)!important;border:1px solid var(--line)!important;display:flex!important;align-items:center!important;justify-content:space-between!important;gap:8px!important}"
         "#piulink-app .p-ios-status-pills{display:flex!important;flex-wrap:wrap!important;align-items:center!important;gap:6px 10px!important;font-size:12px!important;font-weight:550!important;color:var(--text)!important;min-width:0!important}"
         "#piulink-app .p-ios-check-ok{color:var(--live)!important;font-weight:700!important;margin-right:3px!important}"
         "#piulink-app .p-ios-check-link{flex:none!important;display:inline-flex!important;align-items:center!important;gap:2px!important;padding:4px 9px!important;border-radius:999px!important;background:var(--paper)!important;border:1px solid var(--line)!important;color:var(--blue)!important;font-size:12px!important;font-weight:650!important}"
         "#piulink-app .p-ios-home-status{display:inline-flex!important;align-items:center!important;justify-content:center!important;flex-wrap:wrap!important;gap:6px!important;font-size:12.5px!important;color:var(--sub)!important;padding:4px 0!important}"
         "#piulink-app .p-ios-home-status button{background:transparent!important;border:0!important;padding:4px 6px!important;font-size:12.5px!important;color:var(--sub)!important;font-weight:550!important;display:inline-flex!important;align-items:center!important;gap:4px!important}"
         "#piulink-app .p-ios-home-status button.p-ios-selfcheck-btn{color:var(--text)!important}"
         "#piulink-app .p-modal-foot{border-top:1px solid var(--line)!important;background:var(--paper)!important;padding:12px 18px!important}"
         "#piulink-app .p-modal-group{padding:6px!important;display:flex!important;flex-direction:column!important;gap:2px!important}"
         "#piulink-app .p-list-item{min-height:48px!important;padding:10px 12px!important;border-radius:12px!important;color:var(--text)!important}"
         "#piulink-app .p-list-item:hover,#piulink-app .p-list-item:active{background:var(--hover)!important}"
         "#piulink-app .p-connect-button,#piulink-app .p-btn.p-primary,#piulink-app .p-tab.is-active{"
         "background:#3261e7!important;color:#fff!important;border:1px solid rgba(34,75,197,.14)!important;"
         "border-radius:12px!important;box-shadow:0 2px 6px rgba(27,69,181,.16)!important}"
         "#piulink-app .p-btn.p-secondary,#piulink-app .p-top-icon,#piulink-app .p-top-new,"
         "#piulink-app .p-brand-btn,#piulink-app .p-more-pill,#piulink-app .p-target-pill,#piulink-app .p-social-pill,#piulink-app .p-app-chip{"
         "background:var(--soft)!important;color:var(--text)!important;border:1px solid var(--line)!important;border-radius:10px!important;box-shadow:none!important}"
         "#piulink-app .p-flat-tabs{display:grid!important;grid-template-columns:repeat(4,minmax(0,1fr))!important;align-items:center!important;gap:4px!important;margin:0 16px 6px!important;padding:4px!important;border-radius:999px!important;border:1px solid var(--line)!important;background:var(--soft)!important}"
         "#piulink-app .p-flat-tab{flex:1 1 0%!important;min-width:0!important;display:inline-flex!important;align-items:center!important;justify-content:center!important;"
         "min-height:34px!important;padding:0 6px!important;border:0!important;border-radius:999px!important;white-space:nowrap!important;"
         "background:transparent!important;color:var(--sub)!important;font-size:13.5px!important;font-weight:560!important;position:relative}"
         "#piulink-app .p-flat-tab.is-active{color:#ffffff!important;font-weight:650!important;background:#3261e7!important;box-shadow:0 2px 6px rgba(50,97,231,.24)!important}"
         "#piulink-app .p-flat-tab.is-active::after{display:none!important}"
         "#piulink-app .p-setting-sub{font-size:12px!important;color:var(--sub)!important;margin-top:2px!important;line-height:1.35!important}"
         "#piulink-app .p-flat-settings-body{display:flex!important;flex-direction:column!important;gap:12px!important;padding:12px 16px 20px!important}"
         "#piulink-app .p-flat-card{padding:12px 16px!important}"
         "#piulink-app .p-flat-card-link{padding:4px 6px!important}"
         "#piulink-app .p-flat-card-label{font-size:13px!important;font-weight:560!important;color:var(--sub)!important;margin-bottom:8px!important}"
         "#piulink-app .p-divider-label{font-size:12.5px!important;font-weight:600!important;color:var(--sub)!important;padding:4px 4px 0!important}"
         "#piulink-app .p-flat-seg{display:grid!important;grid-auto-flow:column!important;grid-auto-columns:minmax(0,1fr)!important;align-items:center!important;gap:3px!important;padding:3px!important;"
         "border-radius:10px!important;background:var(--soft)!important;border:1px solid var(--line)!important}"
         "#piulink-app .p-flat-seg-btn{width:100%!important;min-width:0!important;min-height:34px!important;padding:0 8px!important;border:0!important;text-align:center!important;white-space:nowrap!important;"
         "border-radius:7.5px!important;background:transparent!important;color:var(--sub)!important;font-size:13px!important;font-weight:520!important}"
         "#piulink-app .p-flat-seg-btn.is-active{background:var(--paper)!important;color:var(--blue)!important;"
         "font-weight:650!important;box-shadow:0 1px 4px rgba(20,39,60,.10),0 0 0 1px rgba(21,42,67,.06)!important}"
         "#piulink-app .p-setting-row{min-height:46px!important;padding:10px 0!important;display:flex!important;align-items:center!important;justify-content:space-between!important;gap:12px!important;border-bottom:1px solid var(--line)!important}"
         "#piulink-app .p-flat-card>.p-setting-row:first-child{padding-top:2px!important}"
         "#piulink-app .p-flat-card>.p-setting-row:last-child{padding-bottom:2px!important;border-bottom:0!important}"
         "#piulink-app .p-setting-row select,#piulink-app .p-field{"
         "background:var(--soft)!important;color:var(--text)!important;border:1px solid var(--line)!important;border-radius:9px!important;min-height:34px!important}"
         "#piulink-app .p-switch{background:var(--knob)!important;flex:none!important}"
         "#piulink-app .p-switch:checked{background:#396af1!important}"
         "#piulink-app .p-switch:checked::after{background:#ffffff!important}"
         "#piulink-app .p-flat-slider-row{display:flex!important;align-items:center!important;gap:12px!important;padding:4px 0 2px!important}"
         "#piulink-app .p-flat-slider-row .p-range{accent-color:#3869ef!important}"
         "#piulink-app .p-flat-slider-val{min-width:58px!important;text-align:right!important;color:var(--blue)!important;font-weight:650!important}"
         "#piulink-app .p-port-pill{background:var(--tint)!important;color:var(--blue)!important;border-radius:8px!important;padding:4px 10px!important}"
         "#piulink-app .p-status{color:var(--live)!important}#piulink-app .p-status.offline{color:var(--mute)!important}"
         "#piulink-app .p-status.pending{color:var(--warn)!important}"
         "#piulink-app .p-target-pill.is-running,#piulink-app .p-launcher-tag,#piulink-app .p-app-chip.is-running{background:var(--mint)!important;color:var(--live)!important;border-color:transparent!important}"
         "#piulink-app .p-list-item.is-danger{background:var(--rose)!important;color:var(--red)!important}"
         "@media(min-width:720px){#piulink-app #p-topbar,#piulink-app #p-home-scroll{padding-left:max(24px,max(var(--safe-left,0px),env(safe-area-inset-left,0px)))!important;padding-right:max(24px,max(var(--safe-right,0px),env(safe-area-inset-right,0px)))!important}"
         "#piulink-app #p-modal{max-width:540px!important;width:min(540px,calc(100vw - 32px))!important}}"
         "#piulink-app #p-toast{background:rgba(21,32,57,.95)!important;border:1px solid rgba(255,255,255,.10)!important;"
         "border-radius:12px!important;color:#ffffff!important;box-shadow:0 8px 26px rgba(16,25,49,.18)!important}"
         "#piulink-app #p-window{padding-top:max(var(--safe-top,0px),env(safe-area-inset-top,0px))!important;"
         "padding-bottom:max(var(--safe-bottom,0px),env(safe-area-inset-bottom,0px))!important;"
         "padding-left:max(var(--safe-left,0px),env(safe-area-inset-left,0px))!important;"
         "padding-right:max(var(--safe-right,0px),env(safe-area-inset-right,0px))!important}"
         "#piulink-app #p-home-scroll{margin-bottom:0!important;padding-bottom:24px!important}"
         "#piulink-app .p-scroll-cue{white-space:nowrap!important;max-width:calc(100vw - 32px)!important;"
         "bottom:max(12px,calc(max(var(--safe-bottom,0px),env(safe-area-inset-bottom,0px)) + 4px))!important}"
         "#piulink-app .p-scroll-cue.is-hidden{display:none!important;pointer-events:none!important}"
         "#piulink-app .p-hero-code-input{padding-right:54px!important;text-overflow:ellipsis!important}"
         "#piulink-app .p-hero-pwd-input{padding-right:42px!important;text-overflow:ellipsis!important}"
         "#piulink-app .p-hero-input::placeholder{font-size:13px!important}"
         "@media(max-width:540px){"
         "#piulink-app .p-device-row{gap:8px!important}"
         "#piulink-app .p-device-main{display:grid!important;grid-template-columns:auto minmax(0,1fr)!important;grid-template-rows:auto auto!important;column-gap:10px!important;row-gap:2px!important;align-items:center!important;padding:8px 4px!important}"
         "#piulink-app .p-device-main .p-dev-thumb{grid-row:1/span 2!important;grid-column:1!important}"
         "#piulink-app .p-device-main .p-device-name{grid-row:1!important;grid-column:2!important;width:100%!important;min-width:0!important;font-size:14px!important}"
         "#piulink-app .p-device-main .p-device-meta{grid-row:2!important;grid-column:2!important;font-size:12px!important}"
         "}"
         "@media(max-height:480px){"
         "#piulink-app #p-overlay{align-items:center!important;padding:6px max(12px,env(safe-area-inset-left,0px)) 6px max(12px,env(safe-area-inset-right,0px))!important}"
         "#piulink-app #p-modal,#piulink-app.p-heavy-modal #p-modal{max-width:min(680px,calc(100vw - 24px))!important;width:min(680px,calc(100vw - 24px))!important;min-height:0!important;height:auto!important;max-height:calc(100dvh - 12px)!important;display:flex!important;flex-direction:column!important}"
         "#piulink-app #p-modal .p-modal-body,#piulink-app .p-flat-settings-body{flex:1 1 auto!important;min-height:0!important;overflow-y:auto!important;-webkit-overflow-scrolling:touch!important}"
         "#piulink-app .p-flat-settings-head,#piulink-app .p-modal-head{padding:8px 14px 6px!important;flex:none!important}"
         "#piulink-app .p-ios-status-card{display:none!important}"
         "#piulink-app .p-flat-tabs{margin:0 14px 4px!important;padding:2px!important;flex:none!important}"
         "#piulink-app .p-flat-tab{min-height:28px!important;font-size:12.5px!important}"
         "#piulink-app .p-flat-settings-body{padding:8px 14px 14px!important;gap:8px!important}"
         "#piulink-app .p-waiting-pill{padding:7px 12px!important;margin-bottom:6px!important}"
         "#piulink-app .p-approval-actions{display:flex!important;flex-direction:row!important;gap:8px!important;margin-top:8px!important}"
         "#piulink-app .p-approval-actions .p-btn{flex:1 1 0%!important;min-height:38px!important}"
         "#piulink-app .p-modal-foot{padding:8px 14px!important;flex:none!important}"
         "}";
    NSString *v66Script = [NSString stringWithFormat:
        @"(()=>{if(document.getElementById('pl-ios-v66-theme'))return;"
         "const s=document.createElement('style');s.id='pl-ios-v66-theme';s.textContent=%@;"
         "(document.head||document.documentElement).appendChild(s);})();",
        PLWebJSONString(v66ThemeCss)];
    [content addUserScript:[[WKUserScript alloc] initWithSource:v66Script injectionTime:WKUserScriptInjectionTimeAtDocumentEnd forMainFrameOnly:YES]];
    self = [super initWithFrame:CGRectZero configuration:configuration];
    if (self) {
        sink.home = self;
        _page = page;
        _settings = [settings copy];
        self.navigationDelegate = self;
        self.opaque = NO;
        self.backgroundColor = PLClientCanvas();
        self.scrollView.backgroundColor = self.backgroundColor;
        self.scrollView.contentInsetAdjustmentBehavior = UIScrollViewContentInsetAdjustmentNever;
        self.scrollView.bounces = NO;
        self.accessibilityIdentifier = @"piulink.matte.webHome";
        _navigation = [self loadFileURL:_page allowingReadAccessToURL:_page];
    }
    return self;
}

- (void)webView:(WKWebView *)webView decidePolicyForNavigationAction:(WKNavigationAction *)navigationAction
decisionHandler:(void (^)(WKNavigationActionPolicy))decisionHandler {
    BOOL localPage = navigationAction.targetFrame.mainFrame &&
        [_page.absoluteURL isEqual:navigationAction.request.URL.absoluteURL];
    decisionHandler(localPage ? WKNavigationActionPolicyAllow : WKNavigationActionPolicyCancel);
}

- (void)webView:(WKWebView *)webView didFinishNavigation:(WKNavigation *)navigation {
    if (navigation != _navigation) return;
    __weak typeof(self) weakSelf = self;
    [self evaluateJavaScript:@"document.querySelector('#piulink-app #p-home-scroll') && "
                             "window.PiuLinkNative && typeof window.onComputersUpdated === 'function' "
                             "? window.plBridgeInstance : null"
           completionHandler:^(id result, NSError *error) {
        PLMatteWebHome *owner = weakSelf;
        if (!owner || owner->_navigation != navigation) return;
        if (error || ![result isKindOfClass:NSString.class] || [result length] != 32) {
            [owner activateFallback:@"validation"];
            return;
        }
        owner->_bridgeInstance = [result copy];
        owner->_loaded = YES;
        if (owner->_reloadButton) {
            owner->_reloadButton.hidden = YES;
        }
        NSLog(@"PiuLink Matte startup: bundled WKWebView DOM and bridge ready");
        fputs("PiuLink Matte startup: bundled WKWebView DOM and bridge ready\n", stderr);
        [owner callPage:@"window.onComputersUpdated(value);" arguments:@{@"value": PLWebJSONString(owner->_computers ?: @[])}];
        [owner updateSettings:owner->_settings ?: @{}];
        [owner applySelectedComputer];
        [owner applyInsets];
        if (owner.ready) owner.ready();
    }];
}

- (void)activateFallback:(NSString *)stage {
    _loaded = NO;
    _bridgeInstance = nil;
    _navigation = nil;
    NSLog(@"PiuLink Matte startup: native fallback (%@)", stage);
    fprintf(stderr, "PiuLink Matte startup: native fallback (%s)\n", stage.UTF8String);
    if (self.fallback) self.fallback();
}

- (void)webView:(WKWebView *)webView didFailProvisionalNavigation:(WKNavigation *)navigation withError:(NSError *)error {
    if (navigation != _navigation) return;
    NSLog(@"PiuLink Matte load error: %@ %ld", error.domain, (long)error.code);
    [self activateFallback:@"navigation"];
}

- (void)webView:(WKWebView *)webView didFailNavigation:(WKNavigation *)navigation withError:(NSError *)error {
    if (navigation != _navigation) return;
    NSLog(@"PiuLink Matte commit error: %@ %ld", error.domain, (long)error.code);
    [self activateFallback:@"navigation"];
}

- (void)reloadMatteHomeTapped {
    if (_reloadButton) _reloadButton.hidden = YES;
    _lastTerminateUptime = 0;
    _navigation = [self loadFileURL:_page allowingReadAccessToURL:_page];
}

- (void)webViewWebContentProcessDidTerminate:(WKWebView *)webView {
    [self activateFallback:@"WebContent process"];
    NSTimeInterval now = NSProcessInfo.processInfo.systemUptime;
    if (_lastTerminateUptime > 0 && (now - _lastTerminateUptime) < 10.0) {
        if (!_reloadButton) {
            UIButton *btn = [UIButton buttonWithType:UIButtonTypeSystem];
            btn.translatesAutoresizingMaskIntoConstraints = NO;
            [btn setTitle:@"页面加载异常，点击重新加载" forState:UIControlStateNormal];
            btn.titleLabel.font = [UIFont systemFontOfSize:15 weight:UIFontWeightSemibold];
            btn.backgroundColor = PLClientSurface();
            btn.layer.cornerRadius = 12;
            btn.contentEdgeInsets = UIEdgeInsetsMake(10, 18, 10, 18);
            [btn addTarget:self action:@selector(reloadMatteHomeTapped) forControlEvents:UIControlEventTouchUpInside];
            [self addSubview:btn];
            [NSLayoutConstraint activateConstraints:@[
                [btn.centerXAnchor constraintEqualToAnchor:self.centerXAnchor],
                [btn.centerYAnchor constraintEqualToAnchor:self.centerYAnchor],
            ]];
            _reloadButton = btn;
        }
        _reloadButton.hidden = NO;
        return;
    }
    _lastTerminateUptime = now;
    _navigation = [self loadFileURL:_page allowingReadAccessToURL:_page];
}

- (void)receive:(WKScriptMessage *)message {
    if (!_loaded || !message.frameInfo.mainFrame || ![_page.absoluteURL isEqual:message.frameInfo.request.URL.absoluteURL] ||
        ![message.body isKindOfClass:NSDictionary.class]) return;
    NSDictionary *body = message.body;
    if (![_bridgeInstance isEqual:body[@"instance"]]) return;
    NSString *method = body[@"method"];
    NSArray *args = body[@"args"];
    if (![method isKindOfClass:NSString.class] || ![args isKindOfClass:NSArray.class]) return;
    NSNumber *count = PLMatteWebCommands()[method];
    if (!count) return;
    NSMutableArray *normalizedArgs = [NSMutableArray arrayWithCapacity:count.unsignedIntegerValue];
    if ([method isEqualToString:@"connectByRemoteCode"] && args.count == 1) {
        [normalizedArgs addObject:args[0]];
        [normalizedArgs addObject:@""];
    } else if (args.count == count.unsignedIntegerValue) {
        [normalizedArgs addObjectsFromArray:args];
    } else {
        return;
    }
    for (NSUInteger i = 0; i < normalizedArgs.count; i++) {
        id value = normalizedArgs[i];
        if (value == NSNull.null) {
            normalizedArgs[i] = @"";
        } else if ([value isKindOfClass:NSString.class]) {
            if ([(NSString *)value length] > 16384) {
                [self toast:@"请求参数过长，未执行该操作。"];
                return;
            }
        } else if (![value isKindOfClass:NSNumber.class]) {
            return;
        }
    }
    if (self.command) self.command(method, [normalizedArgs copy]);
}

- (void)callPage:(NSString *)source arguments:(NSDictionary *)args {
    if (!_loaded) return;
    [self callAsyncJavaScript:source arguments:args inFrame:nil inContentWorld:WKContentWorld.pageWorld completionHandler:nil];
}

- (void)applyInsets {
    UIEdgeInsets effective = _insets;
    if (UIEdgeInsetsEqualToEdgeInsets(effective, UIEdgeInsetsZero)) {
        UIEdgeInsets fallback = self.safeAreaInsets;
        if (UIEdgeInsetsEqualToEdgeInsets(fallback, UIEdgeInsetsZero) && self.window) {
            fallback = self.window.safeAreaInsets;
        }
        effective = fallback;
    }
    [self callPage:@"window.onInsetsChanged(top, bottom); "
                   "document.documentElement.style.setProperty('--safe-left', left + 'px'); "
                   "document.documentElement.style.setProperty('--safe-right', right + 'px');" arguments:@{
        @"top": @(MAX(0, effective.top)), @"bottom": @(MAX(0, effective.bottom)),
        @"left": @(MAX(0, effective.left)), @"right": @(MAX(0, effective.right))}];
}

- (void)updateSafeArea:(UIEdgeInsets)insets {
    if (UIEdgeInsetsEqualToEdgeInsets(insets, _insets)) return;
    _insets = insets;
    [self applyInsets];
}

- (void)updateSettings:(NSDictionary *)settings {
    _settings = [settings copy];
    [self callPage:@"window.plSetSettings(value);" arguments:@{@"value": settings}];
}

- (void)updateComputers:(NSArray<NSDictionary *> *)computers {
    if ([_computers isEqual:computers]) return;
    _computers = [computers copy];
    [self callPage:@"window.onComputersUpdated(value);" arguments:@{@"value": PLWebJSONString(computers)}];
}

- (void)selectComputer:(NSString *)identifier {
    _selectedComputer = [identifier copy];
    [self applySelectedComputer];
}

- (void)applySelectedComputer {
    if (!_selectedComputer.length || !_loaded) return;
    [self callPage:@"const match = state.devices.find(device => device.uuid && device.uuid.toLowerCase() === id.toLowerCase()); "
                   "if (match) { state.selectedUuid = match.uuid; renderHome(); }"
          arguments:@{@"id": _selectedComputer}];
}

- (void)updateApps:(NSDictionary *)apps {
    [self callPage:@"window.onAppsLoaded(value);" arguments:@{@"value": PLWebJSONString(apps)}];
}

- (void)updatePairing:(NSDictionary *)pairing {
    [self callPage:@"window.onPairingEvent(value);" arguments:@{@"value": PLWebJSONString(pairing)}];
}

- (void)updateConnecting:(BOOL)connecting message:(NSString *)message hostID:(NSString *)hostID {
    if (connecting && hostID.length) {
        [self selectComputer:hostID];
    }
    [self callPage:@"window.onConnectingState(connecting, message, device);" arguments:@{
        @"connecting": @(connecting), @"message": message ?: @"", @"device": hostID ?: @""}];
}

- (void)showAddressError:(NSString *)message {
    [self callPage:@"if (state.modal === 'new_conn') { state.addressError = error; renderModal(); }"
          arguments:@{@"error": message ?: @""}];
}
- (void)closeNewConnection {
    [self callPage:@"if (state.modal === 'new_conn') closeModal();" arguments:@{}];
}
- (void)openNewConnection {
    [self callPage:@"openModal('new_conn');" arguments:@{}];
}

- (void)toast:(NSString *)message {
    [self callPage:@"window.onToast(message);" arguments:@{@"message": message ?: @""}];
}

- (BOOL)hasPage { return _loaded; }

- (BOOL)usesPage {
    return _loaded && self.window && !self.hidden;
}
@end

@implementation PLMatteWebMessageSink
- (void)userContentController:(WKUserContentController *)userContentController didReceiveScriptMessage:(WKScriptMessage *)message {
    [self.home receive:message];
}
@end

#endif
