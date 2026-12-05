#import <AppKit/AppKit.h>
#import <Foundation/Foundation.h>

#include "receiver-client-engine.h"

extern "C" {
#include "piulink_client_stream_bar.h"
#include "piulink_portable.h"
}

#include <SDL.h>
#include <atomic>
#include <cerrno>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <string>
#include <sys/socket.h>
#include <sys/un.h>
#include <thread>
#include <unistd.h>
#include <vector>

namespace {

struct MacDisplayItem {
    std::string key;
    std::string name;
    bool isVirtual = false;
    bool isCapture = false;
    bool isActive = false;
};

struct MacStreamUiState {
    bool muted = false;
    std::string mic = "off";
    std::string micDetail;
    bool hud = false;
    bool localCursor = false;
    bool compact = false;
    bool fullscreen = false;
    bool autoBitrate = true;
    int bitrateKbps = 0;
    int ceilingKbps = 0;
    bool canRestoreAuto = true;
    std::string bitrateStatus;
    std::string displayStatus;
    std::vector<MacDisplayItem> displays;
    std::vector<std::string> resolutions;
    std::vector<int> fpsList;
    int currentW = 0;
    int currentH = 0;
    int currentFps = 0;
};

std::mutex gStateMutex;
MacStreamUiState gUiState;
std::atomic<bool> gRunning{false};
std::atomic<int> gSocketFd{-1};
std::mutex gWriteMutex;
std::thread gIpcThread;

bool isHeadlessMode() {
    const char* qtHeadless = std::getenv("PIULINK_QT_HEADLESS");
    const char* loopback = std::getenv("PIULINK_TEST_HEADLESS_LOOPBACK");
    return (qtHeadless && std::strcmp(qtHeadless, "1") == 0) ||
           (loopback && std::strcmp(loopback, "1") == 0);
}

std::string resolveIpcPath() {
    const char* envPath = std::getenv("PIULINK_STREAM_IPC");
    if (envPath && envPath[0] != '\0') {
        return std::string(envPath);
    }
    const char* tmpDir = std::getenv("TMPDIR");
    std::string base = (tmpDir && tmpDir[0] != '\0') ? tmpDir : "/tmp/";
    if (base.back() != '/') {
        base.push_back('/');
    }
    char buf[256];
    std::snprintf(buf, sizeof(buf), "%spiulink-stream-%d.sock", base.c_str(), static_cast<int>(getppid()));
    return std::string(buf);
}

void writeJsonLine(NSDictionary* dict) {
    if (!dict) return;
    @autoreleasepool {
        NSError* error = nil;
        NSData* data = [NSJSONSerialization dataWithJSONObject:dict options:0 error:&error];
        if (!data || error) return;
        NSMutableData* line = [NSMutableData dataWithData:data];
        const char newline = '\n';
        [line appendBytes:&newline length:1];

        int fd = gSocketFd.load();
        if (fd < 0) {
            return;
        }
        std::lock_guard<std::mutex> lock(gWriteMutex);
        const uint8_t* bytes = static_cast<const uint8_t*>(line.bytes);
        size_t remaining = line.length;
        while (remaining > 0) {
            ssize_t written = ::send(fd, bytes, remaining, 0);
            if (written <= 0) {
                if (written < 0 && errno == EINTR) continue;
                break;
            }
            bytes += written;
            remaining -= static_cast<size_t>(written);
        }
    }
}

void sendActionJson(const char* cmd, id value) {
    @autoreleasepool {
        NSMutableDictionary* dict = [NSMutableDictionary dictionaryWithObjectsAndKeys:
            @"action", @"type",
            [NSString stringWithUTF8String:cmd], @"cmd",
            nil];
        if (value) {
            dict[@"value"] = value;
        }
        writeJsonLine(dict);
    }
}

int micStringToEnum(const std::string& mic) {
    if (mic == "starting") return PL_STREAM_MIC_STARTING;
    if (mic == "on") return PL_STREAM_MIC_ON;
    if (mic == "stopping") return PL_STREAM_MIC_STOPPING;
    if (mic == "failed") return PL_STREAM_MIC_FAILED;
    return PL_STREAM_MIC_OFF;
}

void syncRustStateLocked() {
    PlStreamControlState ctrl = {};
    ctrl.chinese = true;
    ctrl.fullscreen = gUiState.fullscreen;
    ctrl.stats = gUiState.hud;
    ctrl.muted = gUiState.muted;
    ctrl.local_cursor = gUiState.localCursor;
    ctrl.local_cursor_available = true;
    ctrl.compact = gUiState.compact;
    ctrl.live_display = !gUiState.displays.empty() || !gUiState.resolutions.empty();
    ctrl.mic_state = micStringToEnum(gUiState.mic);
    pl_client_stream_controls_set(&ctrl);
    pl_client_stream_controls_set_mic(ctrl.mic_state, gUiState.micDetail.c_str());

    PlStreamBitrateState br = {};
    if (pl_client_stream_bitrate_state(&br)) {
        if (gUiState.ceilingKbps > 0) {
            pl_client_stream_bitrate_set_ceiling(gUiState.ceilingKbps, gUiState.canRestoreAuto);
        }
        if (gUiState.bitrateKbps > 0) {
            pl_client_stream_bitrate_confirm(gUiState.bitrateKbps, gUiState.autoBitrate, true);
        }
    }
}

void applyCommandFromParent(NSString* cmd, id value) {
    if (!cmd) return;
    std::string c = cmd.UTF8String ? cmd.UTF8String : "";
    if (c == "disconnect") {
        pl_client_stream_controls_request_disconnect();
        SDL_Event ev = {};
        ev.type = SDL_QUIT;
        SDL_PushEvent(&ev);
        return;
    }
    if (c == "set-bitrate" && [value isKindOfClass:[NSNumber class]]) {
        int kbps = [value intValue];
        if (kbps > 0) {
            pl_client_stream_bitrate_request(kbps);
            piulinkSendPiuLinkControl(1, kbps);
        }
    } else if (c == "set-auto-bitrate") {
        bool enable = [value isKindOfClass:[NSNumber class]] ? [value boolValue] : true;
        if (enable) {
            pl_client_stream_bitrate_request(0);
            piulinkSendPiuLinkControl(2, 2);
        }
    } else if (c == "set-mute" && [value isKindOfClass:[NSNumber class]]) {
        std::lock_guard<std::mutex> lock(gStateMutex);
        gUiState.muted = [value boolValue];
        syncRustStateLocked();
    } else if (c == "set-hud" && [value isKindOfClass:[NSNumber class]]) {
        std::lock_guard<std::mutex> lock(gStateMutex);
        gUiState.hud = [value boolValue];
        syncRustStateLocked();
    } else if (c == "set-cursor" && [value isKindOfClass:[NSNumber class]]) {
        std::lock_guard<std::mutex> lock(gStateMutex);
        gUiState.localCursor = [value boolValue];
        syncRustStateLocked();
    } else if (c == "set-compact" && [value isKindOfClass:[NSNumber class]]) {
        std::lock_guard<std::mutex> lock(gStateMutex);
        gUiState.compact = [value boolValue];
        syncRustStateLocked();
    } else if (c == "set-fullscreen" && [value isKindOfClass:[NSNumber class]]) {
        std::lock_guard<std::mutex> lock(gStateMutex);
        gUiState.fullscreen = [value boolValue];
        syncRustStateLocked();
    }
}

void handleIncomingJsonLine(NSData* lineData) {
    if (!lineData || lineData.length == 0) return;
    @autoreleasepool {
        NSError* error = nil;
        id obj = [NSJSONSerialization JSONObjectWithData:lineData options:0 error:&error];
        if (![obj isKindOfClass:[NSDictionary class]] || error) return;
        NSDictionary* dict = static_cast<NSDictionary*>(obj);
        NSString* type = dict[@"type"];
        if (![type isKindOfClass:[NSString class]]) return;

        if ([type isEqualToString:@"state"]) {
            std::lock_guard<std::mutex> lock(gStateMutex);
            if ([dict[@"muted"] isKindOfClass:[NSNumber class]])
                gUiState.muted = [dict[@"muted"] boolValue];
            if ([dict[@"mic"] isKindOfClass:[NSString class]])
                gUiState.mic = [dict[@"mic"] UTF8String];
            if ([dict[@"micDetail"] isKindOfClass:[NSString class]])
                gUiState.micDetail = [dict[@"micDetail"] UTF8String];
            if ([dict[@"hud"] isKindOfClass:[NSNumber class]])
                gUiState.hud = [dict[@"hud"] boolValue];
            if ([dict[@"localCursor"] isKindOfClass:[NSNumber class]])
                gUiState.localCursor = [dict[@"localCursor"] boolValue];
            if ([dict[@"compact"] isKindOfClass:[NSNumber class]])
                gUiState.compact = [dict[@"compact"] boolValue];
            if ([dict[@"fullscreen"] isKindOfClass:[NSNumber class]])
                gUiState.fullscreen = [dict[@"fullscreen"] boolValue];
            if ([dict[@"autoBitrate"] isKindOfClass:[NSNumber class]])
                gUiState.autoBitrate = [dict[@"autoBitrate"] boolValue];
            if ([dict[@"bitrateKbps"] isKindOfClass:[NSNumber class]])
                gUiState.bitrateKbps = [dict[@"bitrateKbps"] intValue];
            if ([dict[@"ceilingKbps"] isKindOfClass:[NSNumber class]])
                gUiState.ceilingKbps = [dict[@"ceilingKbps"] intValue];
            if ([dict[@"bitrateStatus"] isKindOfClass:[NSString class]])
                gUiState.bitrateStatus = [dict[@"bitrateStatus"] UTF8String];
            if ([dict[@"displayStatus"] isKindOfClass:[NSString class]])
                gUiState.displayStatus = [dict[@"displayStatus"] UTF8String];
            syncRustStateLocked();
        } else if ([type isEqualToString:@"displays"]) {
            std::lock_guard<std::mutex> lock(gStateMutex);
            gUiState.displays.clear();
            NSArray* items = dict[@"items"];
            if ([items isKindOfClass:[NSArray class]]) {
                for (id entry in items) {
                    if (![entry isKindOfClass:[NSDictionary class]]) continue;
                    NSDictionary* d = static_cast<NSDictionary*>(entry);
                    MacDisplayItem item;
                    if ([d[@"key"] isKindOfClass:[NSString class]]) item.key = [d[@"key"] UTF8String];
                    if ([d[@"name"] isKindOfClass:[NSString class]]) item.name = [d[@"name"] UTF8String];
                    if ([d[@"virtual"] isKindOfClass:[NSNumber class]]) item.isVirtual = [d[@"virtual"] boolValue];
                    if ([d[@"capture"] isKindOfClass:[NSNumber class]]) item.isCapture = [d[@"capture"] boolValue];
                    if ([d[@"active"] isKindOfClass:[NSNumber class]]) item.isActive = [d[@"active"] boolValue];
                    gUiState.displays.push_back(std::move(item));
                }
            }
            gUiState.resolutions.clear();
            NSArray* res = dict[@"resolutions"];
            if ([res isKindOfClass:[NSArray class]]) {
                for (id r in res) {
                    if ([r isKindOfClass:[NSString class]]) {
                        gUiState.resolutions.emplace_back([r UTF8String]);
                    }
                }
            }
            gUiState.fpsList.clear();
            NSArray* fps = dict[@"fps"];
            if ([fps isKindOfClass:[NSArray class]]) {
                for (id f in fps) {
                    if ([f isKindOfClass:[NSNumber class]]) {
                        gUiState.fpsList.push_back([f intValue]);
                    }
                }
            }
            if ([dict[@"currentW"] isKindOfClass:[NSNumber class]])
                gUiState.currentW = [dict[@"currentW"] intValue];
            if ([dict[@"currentH"] isKindOfClass:[NSNumber class]])
                gUiState.currentH = [dict[@"currentH"] intValue];
            if ([dict[@"currentFps"] isKindOfClass:[NSNumber class]])
                gUiState.currentFps = [dict[@"currentFps"] intValue];
            syncRustStateLocked();
        } else if ([type isEqualToString:@"command"]) {
            applyCommandFromParent(dict[@"cmd"], dict[@"value"]);
        }
    }
}

void ipcLoop() {
    std::string path = resolveIpcPath();
    if (path.empty() || path.size() >= sizeof(sockaddr_un::sun_path)) {
        return;
    }

    while (gRunning.load()) {
        int fd = ::socket(AF_UNIX, SOCK_STREAM, 0);
        if (fd < 0) {
            std::this_thread::sleep_for(std::chrono::milliseconds(500));
            continue;
        }
        sockaddr_un addr = {};
        addr.sun_family = AF_UNIX;
        std::strncpy(addr.sun_path, path.c_str(), sizeof(addr.sun_path) - 1);
        if (::connect(fd, reinterpret_cast<sockaddr*>(&addr), sizeof(addr)) != 0) {
            ::close(fd);
            std::this_thread::sleep_for(std::chrono::milliseconds(400));
            continue;
        }

        gSocketFd.store(fd);
        std::string buffer;
        char chunk[4096];
        while (gRunning.load()) {
            ssize_t n = ::recv(fd, chunk, sizeof(chunk), 0);
            if (n <= 0) {
                if (n < 0 && errno == EINTR) continue;
                break;
            }
            buffer.append(chunk, static_cast<size_t>(n));
            size_t pos = 0;
            while ((pos = buffer.find('\n')) != std::string::npos) {
                std::string line = buffer.substr(0, pos);
                buffer.erase(0, pos + 1);
                if (!line.empty()) {
                    NSData* data = [NSData dataWithBytes:line.data() length:line.size()];
                    handleIncomingJsonLine(data);
                }
            }
        }
        gSocketFd.store(-1);
        ::close(fd);
    }
}

} // namespace

@interface PiuLinkMacStreamBarController : NSObject
@property(nonatomic, strong) NSPanel* panel;
@property(nonatomic, strong) NSButton* menuButton;
@property(nonatomic, strong) NSButton* disconnectButton;
@property(nonatomic, strong) NSTimer* followTimer;
- (void)show;
- (void)hide;
@end

@implementation PiuLinkMacStreamBarController

+ (instancetype)shared {
    static PiuLinkMacStreamBarController* instance = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        instance = [[PiuLinkMacStreamBarController alloc] init];
    });
    return instance;
}

- (void)ensurePanel {
    if (self.panel) return;
    const CGFloat width = pl_client_stream_bar_width();
    const CGFloat height = pl_client_stream_bar_height();
    NSRect frame = NSMakeRect(0, 0, width, height);
    NSPanel* panel = [[NSPanel alloc]
        initWithContentRect:frame
                  styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
                    backing:NSBackingStoreBuffered
                      defer:NO];
    panel.level = NSFloatingWindowLevel;
    panel.opaque = NO;
    panel.backgroundColor = [NSColor clearColor];
    panel.hasShadow = YES;
    panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary;

    NSView* content = [[NSView alloc] initWithFrame:frame];
    content.wantsLayer = YES;
    content.layer.backgroundColor = [NSColor colorWithSRGBRed:0x14 / 255.0 green:0x1d / 255.0 blue:0x1c / 255.0 alpha:0.96].CGColor;
    content.layer.cornerRadius = 10.0;
    content.layer.borderWidth = 1.0;
    content.layer.borderColor = [NSColor colorWithWhite:1.0 alpha:0.12].CGColor;

    NSTextField* title = [NSTextField labelWithString:@"PiuLink"];
    title.frame = NSMakeRect(10, 10, 70, 22);
    title.textColor = [NSColor colorWithSRGBRed:0xf3 / 255.0 green:0xfb / 255.0 blue:0xf8 / 255.0 alpha:1.0];
    title.font = [NSFont systemFontOfSize:13 weight:NSFontWeightSemibold];
    [content addSubview:title];

    NSButton* menuBtn = [[NSButton alloc] initWithFrame:NSMakeRect(85, 5, 121, height - 10)];
    menuBtn.title = @"串流控制";
    menuBtn.bordered = NO;
    menuBtn.wantsLayer = YES;
    menuBtn.layer.backgroundColor = [NSColor colorWithSRGBRed:0x2a / 255.0 green:0x45 / 255.0 blue:0x3f / 255.0 alpha:1.0].CGColor;
    menuBtn.layer.cornerRadius = 6.0;
    menuBtn.contentTintColor = [NSColor colorWithSRGBRed:0xf3 / 255.0 green:0xfb / 255.0 blue:0xf8 / 255.0 alpha:1.0];
    menuBtn.font = [NSFont systemFontOfSize:12 weight:NSFontWeightMedium];
    menuBtn.target = self;
    menuBtn.action = @selector(onOpenMenu:);
    [content addSubview:menuBtn];

    NSButton* discBtn = [[NSButton alloc] initWithFrame:NSMakeRect(212, 5, 96, height - 10)];
    discBtn.title = @"断开串流";
    discBtn.bordered = NO;
    discBtn.wantsLayer = YES;
    discBtn.layer.backgroundColor = [NSColor colorWithSRGBRed:0x62 / 255.0 green:0x36 / 255.0 blue:0x35 / 255.0 alpha:1.0].CGColor;
    discBtn.layer.cornerRadius = 6.0;
    discBtn.contentTintColor = [NSColor colorWithSRGBRed:0xf3 / 255.0 green:0xfb / 255.0 blue:0xf8 / 255.0 alpha:1.0];
    discBtn.font = [NSFont systemFontOfSize:12 weight:NSFontWeightMedium];
    discBtn.target = self;
    discBtn.action = @selector(onDisconnect:);
    [content addSubview:discBtn];

    panel.contentView = content;
    self.panel = panel;
    self.menuButton = menuBtn;
    self.disconnectButton = discBtn;
}

- (void)reposition {
    if (!self.panel) return;
    NSWindow* target = nil;
    for (NSWindow* win in [NSApp windows]) {
        if (win != self.panel && win.isVisible && win.frame.size.width >= 320) {
            target = win;
            break;
        }
    }
    if (!target) {
        [self.panel orderOut:nil];
        return;
    }
    NSRect winFrame = target.frame;
    CGFloat barW = self.panel.frame.size.width;
    CGFloat barH = self.panel.frame.size.height;
    CGFloat x = NSMinX(winFrame) + (NSWidth(winFrame) - barW) * 0.5;
    CGFloat y = NSMaxY(winFrame) - barH - 8.0;
    [self.panel setFrameOrigin:NSMakePoint(x, y)];
    if (!self.panel.isVisible) {
        [self.panel orderFront:nil];
    }
}

- (void)show {
    if (isHeadlessMode()) return;
    dispatch_async(dispatch_get_main_queue(), ^{
        [self ensurePanel];
        [self reposition];
        [self.followTimer invalidate];
        self.followTimer = [NSTimer scheduledTimerWithTimeInterval:0.25
                                                            target:self
                                                          selector:@selector(reposition)
                                                          userInfo:nil
                                                           repeats:YES];
    });
}

- (void)hide {
    dispatch_async(dispatch_get_main_queue(), ^{
        [self.followTimer invalidate];
        self.followTimer = nil;
        [self.panel orderOut:nil];
    });
}

- (void)onDisconnect:(id)sender {
    (void)sender;
    pl_client_stream_controls_request_disconnect();
    sendActionJson("disconnect", nil);
    SDL_Event ev = {};
    ev.type = SDL_QUIT;
    SDL_PushEvent(&ev);
}

- (void)onSelectDisplay:(NSMenuItem*)item {
    NSString* key = item.representedObject;
    if ([key isKindOfClass:[NSString class]]) {
        sendActionJson("select-display", key);
    }
}

- (void)onSelectResolution:(NSMenuItem*)item {
    NSDictionary* mode = item.representedObject;
    if ([mode isKindOfClass:[NSDictionary class]]) {
        sendActionJson("select-mode", mode);
    }
}

- (void)onSelectFps:(NSMenuItem*)item {
    NSNumber* fps = item.representedObject;
    if ([fps isKindOfClass:[NSNumber class]]) {
        int currentW = 0;
        int currentH = 0;
        {
            std::lock_guard<std::mutex> lock(gStateMutex);
            currentW = gUiState.currentW;
            currentH = gUiState.currentH;
        }
        sendActionJson("select-mode", @{@"width": @(currentW), @"height": @(currentH), @"fps": fps});
    }
}

- (void)onRefreshDisplays:(id)sender {
    (void)sender;
    pl_client_stream_display_queue(-1);
    sendActionJson("refresh-displays", nil);
}

- (void)onSelectAutoBitrate:(id)sender {
    (void)sender;
    pl_client_stream_bitrate_request(0);
    piulinkSendPiuLinkControl(2, 2);
    sendActionJson("set-auto-bitrate", @YES);
}

- (void)onSelectBitrate:(NSMenuItem*)item {
    NSNumber* kbps = item.representedObject;
    if (![kbps isKindOfClass:[NSNumber class]]) return;
    int rate = kbps.intValue;
    pl_client_stream_bitrate_request(rate);
    piulinkSendPiuLinkControl(1, rate);
    sendActionJson("set-bitrate", kbps);
}

- (void)onToggleMute:(id)sender {
    (void)sender;
    sendActionJson("toggle-mute", nil);
}

- (void)onToggleMic:(id)sender {
    (void)sender;
    sendActionJson("toggle-mic", nil);
}

- (void)onToggleHud:(id)sender {
    (void)sender;
    sendActionJson("toggle-hud", nil);
}

- (void)onToggleCursor:(id)sender {
    (void)sender;
    sendActionJson("toggle-cursor", nil);
}

- (void)onToggleCompact:(id)sender {
    (void)sender;
    sendActionJson("toggle-compact", nil);
}

- (void)onToggleFullscreen:(id)sender {
    (void)sender;
    sendActionJson("toggle-fullscreen", nil);
}

- (void)onOpenMenu:(id)sender {
    (void)sender;
    MacStreamUiState snapshot;
    {
        std::lock_guard<std::mutex> lock(gStateMutex);
        snapshot = gUiState;
    }
    PlStreamBitrateState brState = {};
    pl_client_stream_bitrate_state(&brState);

    NSMenu* menu = [[NSMenu alloc] initWithTitle:@"串流控制"];
    menu.autoenablesItems = NO;

    // Resolution submenu
    if (!snapshot.resolutions.empty()) {
        NSMenu* resMenu = [[NSMenu alloc] initWithTitle:@"分辨率"];
        resMenu.autoenablesItems = NO;
        for (const auto& res : snapshot.resolutions) {
            int w = 0, h = 0;
            if (std::sscanf(res.c_str(), "%dx%d", &w, &h) == 2) {
                NSString* label = [NSString stringWithFormat:@"%d × %d", w, h];
                NSMenuItem* item = [[NSMenuItem alloc] initWithTitle:label
                                                              action:@selector(onSelectResolution:)
                                                       keyEquivalent:@""];
                item.target = self;
                item.representedObject = @{@"width": @(w), @"height": @(h), @"fps": @(snapshot.currentFps)};
                if (w == snapshot.currentW && h == snapshot.currentH) {
                    item.state = NSControlStateValueOn;
                }
                [resMenu addItem:item];
            }
        }
        NSMenuItem* resParent = [[NSMenuItem alloc] initWithTitle:@"分辨率" action:nil keyEquivalent:@""];
        [menu addItem:resParent];
        [menu setSubmenu:resMenu forItem:resParent];
    }

    // FPS submenu
    NSMenu* fpsMenu = [[NSMenu alloc] initWithTitle:@"帧率"];
    fpsMenu.autoenablesItems = NO;
    std::vector<int> rates = snapshot.fpsList;
    if (rates.empty()) {
        rates = {24, 30, 45, 60, 90, 120, 144, 165};
    }
    for (int rate : rates) {
        NSString* label = [NSString stringWithFormat:@"%d FPS", rate];
        NSMenuItem* item = [[NSMenuItem alloc] initWithTitle:label action:@selector(onSelectFps:) keyEquivalent:@""];
        item.target = self;
        item.representedObject = @(rate);
        if (rate == snapshot.currentFps) {
            item.state = NSControlStateValueOn;
        }
        [fpsMenu addItem:item];
    }
    NSMenuItem* fpsParent = [[NSMenuItem alloc] initWithTitle:@"帧率" action:nil keyEquivalent:@""];
    [menu addItem:fpsParent];
    [menu setSubmenu:fpsMenu forItem:fpsParent];

    // Display switcher submenu
    if (!snapshot.displays.empty()) {
        NSMenu* dispMenu = [[NSMenu alloc] initWithTitle:@"切换显示器"];
        dispMenu.autoenablesItems = NO;
        for (const auto& d : snapshot.displays) {
            NSString* label = [NSString stringWithUTF8String:d.name.c_str()];
            NSMenuItem* item = [[NSMenuItem alloc] initWithTitle:label ?: @"Display"
                                                          action:@selector(onSelectDisplay:)
                                                   keyEquivalent:@""];
            item.target = self;
            item.representedObject = [NSString stringWithUTF8String:d.key.c_str()];
            if (d.isCapture) {
                item.state = NSControlStateValueOn;
            }
            [dispMenu addItem:item];
        }
        NSMenuItem* dispParent = [[NSMenuItem alloc] initWithTitle:@"切换显示器" action:nil keyEquivalent:@""];
        [menu addItem:dispParent];
        [menu setSubmenu:dispMenu forItem:dispParent];
    }

    NSMenuItem* refreshItem = [[NSMenuItem alloc] initWithTitle:@"刷新显示器列表"
                                                         action:@selector(onRefreshDisplays:)
                                                  keyEquivalent:@""];
    refreshItem.target = self;
    [menu addItem:refreshItem];

    if (!snapshot.displayStatus.empty()) {
        NSMenuItem* st = [[NSMenuItem alloc] initWithTitle:[NSString stringWithUTF8String:snapshot.displayStatus.c_str()]
                                                    action:nil
                                             keyEquivalent:@""];
        st.enabled = NO;
        [menu addItem:st];
    }

    // Video bitrate submenu
    int ceiling = snapshot.ceilingKbps > 0 ? snapshot.ceilingKbps : brState.ceiling_kbps;
    if (ceiling >= 500) {
        NSMenu* brMenu = [[NSMenu alloc] initWithTitle:@"视频码率"];
        brMenu.autoenablesItems = NO;

        NSMenuItem* autoItem = [[NSMenuItem alloc] initWithTitle:@"自动"
                                                          action:@selector(onSelectAutoBitrate:)
                                                   keyEquivalent:@""];
        autoItem.target = self;
        if (snapshot.autoBitrate) {
            autoItem.state = NSControlStateValueOn;
        }
        [brMenu addItem:autoItem];
        [brMenu addItem:[NSMenuItem separatorItem]];

        int32_t presets[16] = {};
        size_t presetCount = pl_client_stream_bitrate_presets(presets, 16);
        for (size_t i = 0; i < presetCount; ++i) {
            if (presets[i] >= ceiling) continue;
            NSString* label = [NSString stringWithFormat:@"%d Mbps", presets[i] / 1000];
            NSMenuItem* item = [[NSMenuItem alloc] initWithTitle:label
                                                          action:@selector(onSelectBitrate:)
                                                   keyEquivalent:@""];
            item.target = self;
            item.representedObject = @(presets[i]);
            if (!snapshot.autoBitrate && snapshot.bitrateKbps == presets[i]) {
                item.state = NSControlStateValueOn;
            }
            [brMenu addItem:item];
        }

        NSString* maxLabel = [NSString stringWithFormat:@"会话上限 (%.1f Mbps)", ceiling / 1000.0];
        NSMenuItem* maxItem = [[NSMenuItem alloc] initWithTitle:maxLabel
                                                         action:@selector(onSelectBitrate:)
                                                  keyEquivalent:@""];
        maxItem.target = self;
        maxItem.representedObject = @(ceiling);
        if (!snapshot.autoBitrate && snapshot.bitrateKbps == ceiling) {
            maxItem.state = NSControlStateValueOn;
        }
        [brMenu addItem:maxItem];

        if (!snapshot.bitrateStatus.empty()) {
            NSMenuItem* brSt = [[NSMenuItem alloc] initWithTitle:[NSString stringWithUTF8String:snapshot.bitrateStatus.c_str()]
                                                          action:nil
                                                   keyEquivalent:@""];
            brSt.enabled = NO;
            [brMenu addItem:brSt];
        }

        NSMenuItem* brParent = [[NSMenuItem alloc] initWithTitle:@"视频码率" action:nil keyEquivalent:@""];
        [menu addItem:brParent];
        [menu setSubmenu:brMenu forItem:brParent];
    }

    [menu addItem:[NSMenuItem separatorItem]];

    NSMenuItem* fsItem = [[NSMenuItem alloc] initWithTitle:(snapshot.fullscreen ? @"退出全屏" : @"进入全屏")
                                                    action:@selector(onToggleFullscreen:)
                                             keyEquivalent:@""];
    fsItem.target = self;
    [menu addItem:fsItem];

    NSMenuItem* compactItem = [[NSMenuItem alloc] initWithTitle:(snapshot.compact ? @"退出小窗" : @"进入小窗")
                                                         action:@selector(onToggleCompact:)
                                                  keyEquivalent:@""];
    compactItem.target = self;
    compactItem.state = snapshot.compact ? NSControlStateValueOn : NSControlStateValueOff;
    [menu addItem:compactItem];

    NSMenuItem* muteItem = [[NSMenuItem alloc] initWithTitle:@"静音串流声音"
                                                      action:@selector(onToggleMute:)
                                               keyEquivalent:@""];
    muteItem.target = self;
    muteItem.state = snapshot.muted ? NSControlStateValueOn : NSControlStateValueOff;
    [menu addItem:muteItem];

    bool micEnabled = (snapshot.mic == "starting" || snapshot.mic == "on");
    NSMenuItem* micItem = [[NSMenuItem alloc] initWithTitle:(micEnabled ? @"关闭麦克风" : @"开启麦克风")
                                                     action:@selector(onToggleMic:)
                                              keyEquivalent:@""];
    micItem.target = self;
    micItem.state = micEnabled ? NSControlStateValueOn : NSControlStateValueOff;
    micItem.enabled = (snapshot.mic != "stopping");
    [menu addItem:micItem];

    if (!snapshot.micDetail.empty()) {
        NSMenuItem* micDetailItem = [[NSMenuItem alloc] initWithTitle:[NSString stringWithUTF8String:snapshot.micDetail.c_str()]
                                                               action:nil
                                                        keyEquivalent:@""];
        micDetailItem.enabled = NO;
        [menu addItem:micDetailItem];
    }

    NSMenuItem* hudItem = [[NSMenuItem alloc] initWithTitle:@"性能数据"
                                                     action:@selector(onToggleHud:)
                                              keyEquivalent:@""];
    hudItem.target = self;
    hudItem.state = snapshot.hud ? NSControlStateValueOn : NSControlStateValueOff;
    [menu addItem:hudItem];

    NSMenuItem* cursorItem = [[NSMenuItem alloc] initWithTitle:@"切换本地鼠标指针"
                                                        action:@selector(onToggleCursor:)
                                                 keyEquivalent:@""];
    cursorItem.target = self;
    cursorItem.state = snapshot.localCursor ? NSControlStateValueOn : NSControlStateValueOff;
    [menu addItem:cursorItem];

    [menu addItem:[NSMenuItem separatorItem]];

    NSMenuItem* discItem = [[NSMenuItem alloc] initWithTitle:@"断开串流"
                                                      action:@selector(onDisconnect:)
                                               keyEquivalent:@""];
    discItem.target = self;
    [menu addItem:discItem];

    [menu popUpMenuPositioningItem:nil atLocation:NSMakePoint(0, 0) inView:self.menuButton];
}

@end

void piulinkMacStreamBarStart() {
    if (gRunning.exchange(true)) {
        return;
    }
    pl_client_stream_display_reset();
    pl_client_stream_controls_reset();
    pl_client_stream_bitrate_reset(0, true, true, 0);
    gIpcThread = std::thread(ipcLoop);
    [[PiuLinkMacStreamBarController shared] show];
}

void piulinkMacStreamBarStop() {
    if (!gRunning.exchange(false)) {
        return;
    }
    int fd = gSocketFd.exchange(-1);
    if (fd >= 0) {
        ::shutdown(fd, SHUT_RDWR);
        ::close(fd);
    }
    if (gIpcThread.joinable()) {
        gIpcThread.join();
    }
    [[PiuLinkMacStreamBarController shared] hide];
}

void piulinkMacStreamBarSendTelemetry(double fps, double renderedFps, double receivedMbps,
                                      double lossPercent, double rttMs, double hostMs,
                                      double decodeMs, double renderMs, int targetKbps,
                                      bool autoBitrateActive, int bitrateAck) {
    @autoreleasepool {
        writeJsonLine(@{
            @"type": @"telemetry",
            @"fps": @(fps),
            @"renderedFps": @(renderedFps),
            @"receivedMbps": @(receivedMbps),
            @"lossPercent": @(lossPercent),
            @"rttMs": @(rttMs),
            @"hostMs": @(hostMs),
            @"decodeMs": @(decodeMs),
            @"renderMs": @(renderMs),
            @"targetKbps": @(targetKbps),
            @"autoBitrateActive": @(autoBitrateActive),
            @"bitrateAck": @(bitrateAck),
        });
    }
}
