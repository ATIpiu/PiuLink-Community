#import <AudioToolbox/AudioToolbox.h>
#import <AudioUnit/AudioUnit.h>
#import <CoreAudio/CoreAudio.h>
#import <Cocoa/Cocoa.h>
#import <CoreFoundation/CoreFoundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <GameController/GameController.h>
#import <CoreHaptics/CoreHaptics.h>
#import <IOKit/pwr_mgt/IOPMLib.h>
#import <QuartzCore/QuartzCore.h>
#import <VideoToolbox/VideoToolbox.h>

#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

// -----------------------------------------------------------------------------
// Shared Event & Gamepad FFI Structs (must match src/native.rs)
// -----------------------------------------------------------------------------

typedef enum {
    PL_EV_NONE = 0,
    PL_EV_CLOSE = 1,
    PL_EV_KEY = 2,
    PL_EV_MOUSE_BUTTON = 3,
    PL_EV_MOUSE_ABS = 4,
    PL_EV_MOUSE_REL = 5,
    PL_EV_SCROLL = 6,
    PL_EV_RESIZED = 7,
    PL_EV_TOOLBAR = 8,
    PL_EV_FOCUS_LOST = 9,
    PL_EV_SELECT_DISPLAY = 10,
    PL_EV_SET_ZOOM = 11,
} PLWindowEventKind;

typedef struct {
    int32_t kind;
    int32_t a;
    int32_t b;
    int32_t c;
    int32_t d;
} PLWindowEvent;

typedef struct {
    int32_t index;
    const char *title_utf8;
    bool is_primary;
    bool is_current;
} PLRawDisplayTab;

typedef struct {
    int16_t slot;
    int16_t active_mask;
    int32_t button_flags;
    uint8_t lt;
    uint8_t rt;
    int16_t lx;
    int16_t ly;
    int16_t rx;
    int16_t ry;
} PLGamepadState;

// Codec IDs matching Rust side
enum {
    PL_CODEC_H264 = 1,
    PL_CODEC_HEVC = 2,
    PL_CODEC_AV1 = 3,
};

// -----------------------------------------------------------------------------
// Window / Cocoa / IOSurface Presentation / Input Ring Buffer
// -----------------------------------------------------------------------------

#define PL_EVENT_CAP 512
#define PL_TEXT_QUEUE_CAP 64
#define PL_TEXT_ITEM_MAX 1024

typedef struct PLWindowHandle PLWindowHandle;

@interface PLDisplayTabModel : NSObject
@property (nonatomic, assign) int32_t index;
@property (nonatomic, copy) NSString *title;
@property (nonatomic, assign) BOOL isPrimary;
@property (nonatomic, assign) BOOL isCurrent;
- (NSString *)labelForTier:(int)tier;
@end

@class PLDisplayTabChipView;

@interface PLDisplayTabChipView : NSView
@property (nonatomic, assign) int32_t chipKind; // 0 = display, 1 = expand (⋯), 2 = overflow (▾)
@property (nonatomic, assign) int32_t displayIndex;
@property (nonatomic, copy) NSString *displayText;
@property (nonatomic, assign) BOOL isPrimary;
@property (nonatomic, assign) BOOL isCurrent;
@property (nonatomic, assign) BOOL isPending;
@property (nonatomic, assign) BOOL isCapsuleMode;
@property (nonatomic, assign) BOOL showTrailingDivider;
@property (nonatomic, assign) BOOL hovered;
@property (nonatomic, assign) BOOL pressed;
@property (nonatomic, assign) CGFloat pulsePhase;
@property (nonatomic, copy) void (^onActivate)(PLDisplayTabChipView *sender);
+ (CGFloat)preferredWidthForText:(NSString *)text
                         hasIcon:(BOOL)hasIcon
                       isPending:(BOOL)isPending
                       isCapsule:(BOOL)isCapsule;
@end

@interface PLStreamBarController : NSObject
@property (nonatomic, assign) PLWindowHandle *owner;
@property (nonatomic, strong) NSVisualEffectView *barView;
@property (nonatomic, strong) NSView *handlePill;
@property (nonatomic, strong) NSTextField *hintLabel;
@property (nonatomic, strong) NSView *compactTabBar;
@property (nonatomic, strong) NSView *inlineCapsuleTrack;
@property (nonatomic, strong) NSLayoutConstraint *inlineCapsuleWidthConstraint;
@property (nonatomic, copy) NSArray<PLDisplayTabModel *> *displayTabs;
@property (nonatomic, assign) int32_t pendingDisplayIndex;
@property (nonatomic, strong) NSMutableArray<PLDisplayTabChipView *> *activeChips;
@property (nonatomic, strong) NSTimer *pulseTimer;
@property (nonatomic, assign) double pulsePhaseStep;
@property (nonatomic, assign) BOOL autoExpandedForGuide;
@property (nonatomic, strong) NSStackView *rootStack;
@property (nonatomic, strong) NSButton *toggleBtn;
@property (nonatomic, strong) NSStackView *actionsStack;
@property (nonatomic, strong) NSButton *fullscreenBtn;
@property (nonatomic, strong) NSButton *zoomBtn;
@property (nonatomic, strong) NSButton *mouseBtn;
@property (nonatomic, strong) NSButton *viewOnlyBtn;
@property (nonatomic, strong) NSButton *micBtn;
@property (nonatomic, strong) NSButton *shortcutBtn;
@property (nonatomic, strong) NSButton *hudBtn;
@property (nonatomic, strong) NSTextField *statusLabel;
@property (nonatomic, strong) NSVisualEffectView *guideView;
@property (nonatomic, strong) NSTextField *guideLabel;
@property (nonatomic, strong) NSButton *guideDismissBtn;
@property (nonatomic, assign) BOOL expanded;
@property (nonatomic, assign) BOOL pinned;
@property (nonatomic, assign) BOOL showingHint;
@property (nonatomic, assign) BOOL showingGuide;
@property (nonatomic, assign) uint64_t hintGeneration;
@property (nonatomic, assign) uint64_t guideGeneration;
@property (nonatomic, assign) CFAbsoluteTime keepExpandedUntil;
- (void)layoutInBounds:(NSRect)bounds animated:(BOOL)animated;
- (void)layoutInBounds:(NSRect)bounds;
- (void)setExpanded:(BOOL)expanded animated:(BOOL)animated;
- (void)expandTemporarily:(NSTimeInterval)seconds;
- (void)showCaptureHint:(NSString *)text duration:(NSTimeInterval)seconds;
- (void)showEntryGuide:(BOOL)fullscreen duration:(NSTimeInterval)seconds;
- (void)showToast:(NSString *)text duration:(NSTimeInterval)seconds;
- (void)dismissGuide;
- (void)updateForMousePoint:(NSPoint)loc inBounds:(NSRect)bounds;
- (void)syncLabels;
- (void)setStatusText:(NSString *)text;
- (void)setDisplayTabs:(NSArray<PLDisplayTabModel *> *)tabs pendingIndex:(int32_t)pendingIndex;
- (void)invalidateTimers;
@end

@interface PLPlayerView : NSView <NSTextInputClient>
@property (nonatomic, assign) PLWindowHandle *owner;
@property (nonatomic, strong) CALayer *videoLayer;
@property (nonatomic, strong) CALayer *hudContainer;
@property (nonatomic, strong) CATextLayer *hudLayer;
@property (nonatomic, strong) PLStreamBarController *barController;
@property (nonatomic, copy) NSString *markedTextBuf;
@property (nonatomic, assign) BOOL mouseCaptured;
@property (nonatomic, assign) CVPixelBufferRef displayedPixelBuffer;
@property (nonatomic, strong) NSCursor *styledCursor;
@property (nonatomic, assign) double relAccumX;
@property (nonatomic, assign) double relAccumY;
@property (nonatomic, assign) double scrollAccumX;
@property (nonatomic, assign) double scrollAccumY;
- (void)layoutVideoLayer;
@end

@interface PLWindowDelegate : NSObject <NSWindowDelegate>
@property (nonatomic, assign) PLWindowHandle *owner;
@end

struct PLWindowHandle {
    NSWindow *window;
    PLPlayerView *view;
    PLWindowDelegate *delegate;
    pthread_mutex_t lock;
    PLWindowEvent events[PL_EVENT_CAP];
    int32_t ev_head;
    int32_t ev_tail;
    char text_queue[PL_TEXT_QUEUE_CAP][PL_TEXT_ITEM_MAX];
    int32_t text_lens[PL_TEXT_QUEUE_CAP];
    int32_t text_head;
    int32_t text_tail;
    int32_t width;
    int32_t height;
    _Atomic uint64_t video_dims;
    _Atomic int32_t zoom_percent;
    int32_t cursor_shape;
    int32_t cursor_scale;
    bool local_cursor;
    bool compact;
    NSRect normal_frame;
    NSInteger normal_level;
    _Atomic int32_t mic_state;
    _Atomic bool mic_available;
    bool desktop_mouse_mode;
    bool mouse_captured;
    bool auto_mouse_captured;
    bool auto_capture_escaped;
    bool fullscreen;
    bool view_only;
    int32_t capture_system_keys_mode; // 0 = never, 1 = fullscreen, 2 = always
    CFMachPortRef syskey_tap;
    CFRunLoopSourceRef syskey_tap_src;
    bool ungrab_chord_armed;
    bool ungrab_chord_tainted;
    uint32_t last_flags;
    uint16_t active_mod_mask;
    IOPMAssertionID sleep_assertion;
    bool has_sleep_assertion;
    _Atomic bool present_pending;
    _Atomic(CVPixelBufferRef) pending_pb;
    uint64_t resize_debounce_gen;
};

static inline uint64_t pl_pack_video_dims(int32_t w, int32_t h) {
    return ((uint64_t)(uint32_t)w << 32) | (uint64_t)(uint32_t)h;
}

static inline void pl_load_video_dims(PLWindowHandle *h, int32_t *out_w, int32_t *out_h) {
    uint64_t packed = h ? atomic_load_explicit(&h->video_dims, memory_order_acquire) : 0;
    *out_w = (int32_t)(uint32_t)(packed >> 32);
    *out_h = (int32_t)(uint32_t)(packed & 0xFFFFFFFFu);
}

static double pl_window_zoom_scale(PLWindowHandle *h) {
    int32_t pct = h ? atomic_load_explicit(&h->zoom_percent, memory_order_acquire) : 100;
    if (pct < 100) pct = 100;
    if (pct > 200) pct = 200;
    return (double)pct / 100.0;
}

static void pl_push_event(PLWindowHandle *h, PLWindowEvent ev) {
    if (!h) return;
    pthread_mutex_lock(&h->lock);
    int32_t next = (h->ev_tail + 1) % PL_EVENT_CAP;
    if (next != h->ev_head) {
        h->events[h->ev_tail] = ev;
        h->ev_tail = next;
    }
    pthread_mutex_unlock(&h->lock);
}

static void pl_push_text(PLWindowHandle *h, const char *utf8, int32_t len) {
    if (!h || !utf8 || len <= 0) return;
    pthread_mutex_lock(&h->lock);
    int32_t offset = 0;
    while (offset < len) {
        int32_t next = (h->text_tail + 1) % PL_TEXT_QUEUE_CAP;
        if (next == h->text_head) {
            break;
        }
        int32_t chunk = len - offset;
        if (chunk > PL_TEXT_ITEM_MAX) {
            chunk = PL_TEXT_ITEM_MAX;
            // Back up to avoid splitting a multi-byte UTF-8 sequence.
            while (chunk > 0 && ((uint8_t)utf8[offset + chunk] & 0xC0u) == 0x80u) {
                chunk--;
            }
            if (chunk <= 0) {
                chunk = PL_TEXT_ITEM_MAX;
            }
        }
        memcpy(h->text_queue[h->text_tail], utf8 + offset, (size_t)chunk);
        h->text_lens[h->text_tail] = chunk;
        h->text_tail = next;
        offset += chunk;
    }
    pthread_mutex_unlock(&h->lock);
}

static int32_t pl_modifiers_from_flags(NSEventModifierFlags flags) {
    int32_t mods = 0;
    if (flags & NSEventModifierFlagShift) mods |= 0x01;
    if (flags & NSEventModifierFlagControl) mods |= 0x02;
    if (flags & NSEventModifierFlagOption) mods |= 0x04;
    if (flags & NSEventModifierFlagCommand) mods |= 0x08;
    return mods;
}

static int pl_mod_slot_for_keycode(uint16_t keyCode) {
    switch (keyCode) {
        case 56: return 0; // LShift
        case 60: return 1; // RShift
        case 59: return 2; // LControl
        case 62: return 3; // RControl
        case 58: return 4; // LOption
        case 61: return 5; // ROption
        case 55: return 6; // LCommand
        case 54: return 7; // RCommand
        default: return -1;
    }
}

static void pl_layout_hud_with_bar(PLPlayerView *view, NSRect barFrame) {
    if (!view || !view.hudContainer || !view.hudLayer) return;
    NSRect b = view.bounds;
    CGFloat w = 360.0;
    CGFloat h = 58.0;
    CGFloat y = b.size.height - h - 10.0;
    if (barFrame.size.width > 0.0 && barFrame.size.height > 14.0 && (12.0 + w + 10.0 > barFrame.origin.x)) {
        CGFloat belowBar = barFrame.origin.y - h - 8.0;
        if (belowBar < y) y = belowBar;
    }
    if (y < 10.0) y = 10.0;
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    view.hudContainer.frame = CGRectMake(12.0, y, w, h);
    view.hudLayer.frame = CGRectMake(10.0, 5.0, w - 20.0, h - 10.0);
    [CATransaction commit];
}

static void pl_layout_hud(PLPlayerView *view) {
    NSRect barFrame = (view && view.barController && view.barController.barView && !view.barController.barView.isHidden)
        ? view.barController.barView.frame
        : NSZeroRect;
    pl_layout_hud_with_bar(view, barFrame);
}

static void pl_sync_system_keys_tap(PLWindowHandle *h);

@implementation PLWindowDelegate
- (BOOL)windowShouldClose:(NSWindow *)sender {
    (void)sender;
    PLWindowEvent ev = { PL_EV_CLOSE, 0, 0, 0, 0 };
    pl_push_event(self.owner, ev);
    return NO;
}

- (void)windowDidResize:(NSNotification *)notification {
    (void)notification;
    if (!self.owner || !self.owner->view) return;
    NSRect bounds = self.owner->view.bounds;
    NSRect backing = [self.owner->view convertRectToBacking:bounds];
    int32_t phys_w = ((int32_t)llround(backing.size.width)) & ~1;
    int32_t phys_h = ((int32_t)llround(backing.size.height)) & ~1;
    if (phys_w <= 0) phys_w = ((int32_t)bounds.size.width) & ~1;
    if (phys_h <= 0) phys_h = ((int32_t)bounds.size.height) & ~1;
    self.owner->width = phys_w;
    self.owner->height = phys_h;
    [self.owner->view layoutVideoLayer];
    pl_layout_hud(self.owner->view);
    if (self.owner->view.barController) {
        [self.owner->view.barController layoutInBounds:bounds];
    }
    PLWindowHandle *owner = self.owner;
    uint64_t gen = ++owner->resize_debounce_gen;
    BOOL isFullscreen = owner->fullscreen;
    PLPlayerView *view = owner->view;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(150 * NSEC_PER_MSEC)), dispatch_get_main_queue(), ^{
        if (!view.owner || view.owner != owner || owner->resize_debounce_gen != gen) return;
        PLWindowEvent ev = { PL_EV_RESIZED, phys_w, phys_h, isFullscreen ? 1 : 0, 0 };
        pl_push_event(owner, ev);
    });
}

static void pl_flush_held_modifiers(PLWindowHandle *h) {
    if (!h) return;
    h->ungrab_chord_armed = false;
    h->ungrab_chord_tainted = false;
    static const int32_t kModKeyCodes[8] = { 56, 60, 59, 62, 58, 61, 55, 54 };
    static const NSEventModifierFlags kModMasks[8] = {
        NSEventModifierFlagShift, NSEventModifierFlagShift,
        NSEventModifierFlagControl, NSEventModifierFlagControl,
        NSEventModifierFlagOption, NSEventModifierFlagOption,
        NSEventModifierFlagCommand, NSEventModifierFlagCommand,
    };
    uint16_t mask = h->active_mod_mask;
    uint32_t prev_flags = h->last_flags;
    h->active_mod_mask = 0;
    // Preserve Caps Lock state bit so the next flagsChanged knows whether Caps actually flipped.
    h->last_flags = prev_flags & (uint32_t)NSEventModifierFlagCapsLock;
    for (int i = 0; i < 8; i++) {
        bool was_down = ((mask & (1u << i)) != 0) ||
                        (mask == 0 && (i % 2 == 0) && (prev_flags & kModMasks[i]) != 0);
        if (was_down) {
            PLWindowEvent ev = { PL_EV_KEY, kModKeyCodes[i], 0, 0, 0 };
            pl_push_event(h, ev);
        }
    }
    PLWindowEvent focusLostEv = { PL_EV_FOCUS_LOST, 0, 0, 0, 0 };
    pl_push_event(h, focusLostEv);
}

static int32_t pl_modifier_down_from_event(uint16_t keyCode, NSEventModifierFlags flags, uint32_t cur, uint32_t prev) {
    NSUInteger raw = (NSUInteger)flags;
    switch (keyCode) {
        case 56: // LShift (NX_DEVICELSHIFTKEYMASK = 0x0002, R = 0x0004)
            if (!(flags & NSEventModifierFlagShift)) return 0;
            return ((raw & 0x0006u) != 0) ? ((raw & 0x0002u) ? 1 : 0) : 1;
        case 60: // RShift
            if (!(flags & NSEventModifierFlagShift)) return 0;
            return ((raw & 0x0006u) != 0) ? ((raw & 0x0004u) ? 1 : 0) : 1;
        case 59: // LControl (NX_DEVICELCTLKEYMASK = 0x0001, R = 0x2000)
            if (!(flags & NSEventModifierFlagControl)) return 0;
            return ((raw & 0x2001u) != 0) ? ((raw & 0x0001u) ? 1 : 0) : 1;
        case 62: // RControl
            if (!(flags & NSEventModifierFlagControl)) return 0;
            return ((raw & 0x2001u) != 0) ? ((raw & 0x2000u) ? 1 : 0) : 1;
        case 58: // LOption (NX_DEVICELALTKEYMASK = 0x0020, R = 0x0040)
            if (!(flags & NSEventModifierFlagOption)) return 0;
            return ((raw & 0x0060u) != 0) ? ((raw & 0x0020u) ? 1 : 0) : 1;
        case 61: // ROption
            if (!(flags & NSEventModifierFlagOption)) return 0;
            return ((raw & 0x0060u) != 0) ? ((raw & 0x0040u) ? 1 : 0) : 1;
        case 55: // LCommand (NX_DEVICELCMDKEYMASK = 0x0008, R = 0x0010)
            if (!(flags & NSEventModifierFlagCommand)) return 0;
            return ((raw & 0x0018u) != 0) ? ((raw & 0x0008u) ? 1 : 0) : 1;
        case 54: // RCommand
            if (!(flags & NSEventModifierFlagCommand)) return 0;
            return ((raw & 0x0018u) != 0) ? ((raw & 0x0010u) ? 1 : 0) : 1;
        default:
            return (cur > prev) ? 1 : 0;
    }
}

- (void)windowWillEnterFullScreen:(NSNotification *)notification {
    (void)notification;
    pl_flush_held_modifiers(self.owner);
}

- (void)windowDidEnterFullScreen:(NSNotification *)notification {
    (void)notification;
    if (!self.owner) return;
    self.owner->fullscreen = true;
    pl_sync_system_keys_tap(self.owner);
    if (self.owner->view) {
        NSRect bounds = self.owner->view.bounds;
        NSRect backing = [self.owner->view convertRectToBacking:bounds];
        int32_t phys_w = (int32_t)llround(backing.size.width);
        int32_t phys_h = (int32_t)llround(backing.size.height);
        if (phys_w > 0 && phys_h > 0) {
            self.owner->width = phys_w;
            self.owner->height = phys_h;
            PLWindowEvent ev = { PL_EV_RESIZED, phys_w, phys_h, 1, 0 };
            pl_push_event(self.owner, ev);
        }
        if (self.owner->view.barController) {
            [self.owner->view.barController syncLabels];
            [self.owner->view.barController showEntryGuide:YES duration:6.0];
            [self.owner->view.barController layoutInBounds:bounds];
        }
    }
}

- (void)windowWillExitFullScreen:(NSNotification *)notification {
    (void)notification;
    pl_flush_held_modifiers(self.owner);
}

- (void)windowDidExitFullScreen:(NSNotification *)notification {
    (void)notification;
    if (!self.owner) return;
    self.owner->fullscreen = false;
    pl_sync_system_keys_tap(self.owner);
    if (self.owner->view) {
        NSRect bounds = self.owner->view.bounds;
        NSRect backing = [self.owner->view convertRectToBacking:bounds];
        int32_t phys_w = (int32_t)llround(backing.size.width);
        int32_t phys_h = (int32_t)llround(backing.size.height);
        if (phys_w > 0 && phys_h > 0) {
            self.owner->width = phys_w;
            self.owner->height = phys_h;
            PLWindowEvent ev = { PL_EV_RESIZED, phys_w, phys_h, 0, 0 };
            pl_push_event(self.owner, ev);
        }
        if (self.owner->view.barController) {
            [self.owner->view.barController dismissGuide];
            [self.owner->view.barController syncLabels];
            [self.owner->view.barController layoutInBounds:bounds];
        }
    }
}

static void pl_sync_auto_mouse_capture(PLWindowHandle *h);

- (void)windowDidBecomeKey:(NSNotification *)notification {
    (void)notification;
    if (!self.owner) return;
    uint32_t capsBit = (uint32_t)([NSEvent modifierFlags] & NSEventModifierFlagCapsLock);
    self.owner->last_flags = (self.owner->last_flags & ~(uint32_t)NSEventModifierFlagCapsLock) | capsBit;
    pl_sync_auto_mouse_capture(self.owner);
    pl_sync_system_keys_tap(self.owner);
}

- (void)appDidBecomeActive:(NSNotification *)notification {
    (void)notification;
    if (!self.owner) return;
    pl_sync_auto_mouse_capture(self.owner);
    pl_sync_system_keys_tap(self.owner);
}

- (void)windowDidResignKey:(NSNotification *)notification {
    (void)notification;
    if (!self.owner) return;
    pl_sync_system_keys_tap(self.owner);
    pl_flush_held_modifiers(self.owner);
    if (!self.owner->mouse_captured) return;
    self.owner->mouse_captured = false;
    self.owner->auto_mouse_captured = false;
    if (self.owner->view) {
        self.owner->view.mouseCaptured = NO;
    }
    CGAssociateMouseAndMouseCursorPosition(true);
    [NSCursor unhide];
    if (self.owner->view && self.owner->view.barController) {
        [self.owner->view.barController syncLabels];
    }
}

- (void)dealloc {
    [[NSNotificationCenter defaultCenter] removeObserver:self];
}
@end

static NSImage *pl_load_app_icon(void) {
    NSBundle *main = [NSBundle mainBundle];
    NSString *icnsPath = [main pathForResource:@"PiuLink" ofType:@"icns"];
    if (!icnsPath) {
        NSString *parentIcns = [[main.bundlePath stringByAppendingPathComponent:@"../../Resources/PiuLink.icns"] stringByStandardizingPath];
        if ([[NSFileManager defaultManager] fileExistsAtPath:parentIcns]) {
            icnsPath = parentIcns;
        }
    }
    if (icnsPath) {
        NSImage *img = [[NSImage alloc] initWithContentsOfFile:icnsPath];
        if (img) return img;
    }
    return nil;
}

static NSImage *pl_make_smooth_icon(NSImage *src, CGFloat size, CGFloat cornerRadius, CGFloat insetPx) {
    if (!src) return nil;
    return [NSImage imageWithSize:NSMakeSize(size, size)
                          flipped:NO
                   drawingHandler:^BOOL(NSRect dstRect) {
        NSGraphicsContext *ctx = [NSGraphicsContext currentContext];
        ctx.shouldAntialias = YES;
        ctx.imageInterpolation = NSImageInterpolationHigh;
        NSRect inset = NSInsetRect(dstRect, insetPx, insetPx);
        NSBezierPath *clip = [NSBezierPath bezierPathWithRoundedRect:inset
                                                             xRadius:cornerRadius
                                                             yRadius:cornerRadius];
        [clip addClip];
        [src drawInRect:inset
               fromRect:NSZeroRect
              operation:NSCompositingOperationSourceOver
               fraction:1.0];
        return YES;
    }];
}

static NSButton *pl_make_pill_button(NSString *title, id target, SEL action, BOOL danger) {
    NSButton *btn = [NSButton buttonWithTitle:title target:target action:action];
    btn.bezelStyle = NSBezelStyleRecessed;
    btn.bordered = NO;
    btn.wantsLayer = YES;
    btn.layer.cornerRadius = 11.0;
    btn.layer.backgroundColor = danger
        ? [[NSColor colorWithRed:0.86 green:0.22 blue:0.22 alpha:0.88] CGColor]
        : [[NSColor colorWithWhite:1.0 alpha:0.13] CGColor];
    btn.contentTintColor = [NSColor whiteColor];
    NSAttributedString *attr = [[NSAttributedString alloc] initWithString:title attributes:@{
        NSForegroundColorAttributeName: [NSColor whiteColor],
        NSFontAttributeName: [NSFont systemFontOfSize:12.0 weight:NSFontWeightMedium],
    }];
    btn.attributedTitle = attr;
    [btn sizeToFit];
    NSRect f = btn.frame;
    f.size.width += 14.0;
    f.size.height = 24.0;
    btn.frame = f;
    [btn setTranslatesAutoresizingMaskIntoConstraints:NO];
    [btn.widthAnchor constraintGreaterThanOrEqualToConstant:f.size.width].active = YES;
    [btn.heightAnchor constraintEqualToConstant:24.0].active = YES;
    return btn;
}

@implementation PLDisplayTabModel
- (NSString *)labelForTier:(int)tier {
    if (tier == 0 && self.title.length > 0) {
        return self.title;
    }
    if (tier == 1) {
        return [NSString stringWithFormat:@"屏幕 %d", self.index + 1];
    }
    return [NSString stringWithFormat:@"%d", self.index + 1];
}
@end

@implementation PLDisplayTabChipView
- (BOOL)acceptsFirstResponder { return NO; }
- (BOOL)acceptsFirstMouse:(NSEvent *)event { (void)event; return YES; }
- (BOOL)mouseDownCanMoveWindow { return NO; }

- (void)updateTrackingAreas {
    [super updateTrackingAreas];
    for (NSTrackingArea *area in [self.trackingAreas copy]) {
        [self removeTrackingArea:area];
    }
    NSTrackingAreaOptions opts = NSTrackingMouseEnteredAndExited | NSTrackingActiveAlways | NSTrackingInVisibleRect;
    NSTrackingArea *area = [[NSTrackingArea alloc] initWithRect:self.bounds options:opts owner:self userInfo:nil];
    [self addTrackingArea:area];
}

- (void)mouseEntered:(NSEvent *)event {
    (void)event;
    self.hovered = YES;
    [self setNeedsDisplay:YES];
}

- (void)mouseExited:(NSEvent *)event {
    (void)event;
    self.hovered = NO;
    self.pressed = NO;
    [self setNeedsDisplay:YES];
}

- (void)mouseDown:(NSEvent *)event {
    (void)event;
    self.pressed = YES;
    [self setNeedsDisplay:YES];
}

- (void)mouseUp:(NSEvent *)event {
    BOOL wasPressed = self.pressed;
    self.pressed = NO;
    NSPoint pt = [self convertPoint:event.locationInWindow fromView:nil];
    self.hovered = NSPointInRect(pt, self.bounds);
    [self setNeedsDisplay:YES];
    if (wasPressed && self.hovered && self.onActivate) {
        self.onActivate(self);
    }
}

+ (CGFloat)preferredWidthForText:(NSString *)text
                         hasIcon:(BOOL)hasIcon
                       isPending:(BOOL)isPending
                       isCapsule:(BOOL)isCapsule {
    NSFont *font = [NSFont systemFontOfSize:11.5 weight:NSFontWeightSemibold];
    CGSize sz = [text ?: @"" sizeWithAttributes:@{ NSFontAttributeName: font }];
    CGFloat pad = isCapsule ? 14.0 : 18.0;
    CGFloat iconW = hasIcon ? 16.5 : 0.0;
    CGFloat pendW = isPending ? 9.0 : 0.0;
    CGFloat total = ceil(sz.width + pad + iconW + pendW);
    CGFloat minW = isCapsule ? 38.0 : 44.0;
    CGFloat maxW = isCapsule ? 112.0 : 168.0;
    if (total < minW) total = minW;
    if (total > maxW) total = maxW;
    return total;
}

- (void)drawRect:(NSRect)dirtyRect {
    (void)dirtyRect;
    NSGraphicsContext *ctx = [NSGraphicsContext currentContext];
    ctx.shouldAntialias = YES;
    NSRect b = self.bounds;

    // ChipKind == 1: "⋯" button on the right edge of the compact multi-display tab bar
    if (self.chipKind == 1) {
        NSRect pill = NSInsetRect(b, 2.0, 3.0);
        if (self.pressed || self.hovered) {
            NSColor *bg = self.pressed
                ? [NSColor colorWithSRGBRed:0.149 green:0.196 blue:0.239 alpha:0.95]
                : [NSColor colorWithSRGBRed:0.114 green:0.133 blue:0.161 alpha:0.94];
            [bg setFill];
            [[NSBezierPath bezierPathWithRoundedRect:pill xRadius:6.5 yRadius:6.5] fill];
        }
        NSColor *dotColor = self.hovered
            ? [NSColor colorWithSRGBRed:0.957 green:0.957 blue:0.965 alpha:1.0]
            : [NSColor colorWithSRGBRed:0.620 green:0.624 blue:0.655 alpha:0.96];
        [dotColor setFill];
        CGFloat cy = NSMidY(b) - 1.4;
        CGFloat cx = NSMidX(b);
        for (int i = -1; i <= 1; i++) {
            NSRect dr = NSMakeRect(cx + (CGFloat)i * 4.8 - 1.4, cy, 2.8, 2.8);
            [[NSBezierPath bezierPathWithOvalInRect:dr] fill];
        }
        return;
    }

    NSRect pill = NSInsetRect(b, 1.5, 2.5);
    CGFloat radius = self.isCapsuleMode ? 6.5 : 7.5;
    NSColor *glacier = [NSColor colorWithSRGBRed:0.557 green:0.773 blue:0.816 alpha:1.0]; // #8EC5D0

    if (self.isPending) {
        [[NSColor colorWithSRGBRed:0.122 green:0.173 blue:0.212 alpha:0.96] setFill];
        NSBezierPath *bgPath = [NSBezierPath bezierPathWithRoundedRect:pill xRadius:radius yRadius:radius];
        [bgPath fill];
        CGFloat pulseAlpha = 0.42 + 0.56 * self.pulsePhase;
        [[glacier colorWithAlphaComponent:pulseAlpha] setStroke];
        NSBezierPath *strokePath = [NSBezierPath bezierPathWithRoundedRect:NSInsetRect(pill, 0.6, 0.6)
                                                                   xRadius:radius - 0.5
                                                                   yRadius:radius - 0.5];
        strokePath.lineWidth = 1.25;
        [strokePath stroke];
    } else if (self.isCurrent) {
        [[NSColor colorWithSRGBRed:0.149 green:0.196 blue:0.239 alpha:0.98] setFill]; // #26323D
        NSBezierPath *bgPath = [NSBezierPath bezierPathWithRoundedRect:pill xRadius:radius yRadius:radius];
        [bgPath fill];
        [[glacier colorWithAlphaComponent:0.24] setStroke];
        NSBezierPath *rim = [NSBezierPath bezierPathWithRoundedRect:NSInsetRect(pill, 0.5, 0.5)
                                                            xRadius:radius - 0.5
                                                            yRadius:radius - 0.5];
        rim.lineWidth = 1.0;
        [rim stroke];
        // 2px Glacier Cyan bottom indicator bar (#8EC5D0)
        CGFloat barW = fmax(10.0, NSWidth(pill) - 12.0);
        NSRect indRect = NSMakeRect(NSMidX(pill) - barW * 0.5, NSMinY(pill) + 0.5, barW, 2.0);
        [glacier setFill];
        [[NSBezierPath bezierPathWithRoundedRect:indRect xRadius:1.0 yRadius:1.0] fill];
    } else if (self.pressed || self.hovered) {
        NSColor *hov = self.pressed
            ? [NSColor colorWithSRGBRed:0.133 green:0.165 blue:0.200 alpha:0.95]
            : [NSColor colorWithSRGBRed:0.114 green:0.133 blue:0.161 alpha:0.92]; // #1D2229
        [hov setFill];
        [[NSBezierPath bezierPathWithRoundedRect:pill xRadius:radius yRadius:radius] fill];
    }

    CGFloat leftX = NSMinX(pill) + (self.isCapsuleMode ? 6.5 : 8.0);
    CGFloat rightEdge = NSMaxX(pill) - (self.isCapsuleMode ? 6.0 : 7.5);
    CGFloat midY = NSMidY(pill) + (self.isCurrent ? 0.5 : 0.0);

    if (self.chipKind == 0) {
        NSColor *iconStroke = (self.isCurrent || self.isPending)
            ? glacier
            : (self.hovered
                ? [NSColor colorWithSRGBRed:0.86 green:0.90 blue:0.93 alpha:1.0]
                : [NSColor colorWithSRGBRed:0.620 green:0.624 blue:0.655 alpha:0.95]);
        [iconStroke setStroke];
        NSRect screenRect = NSMakeRect(leftX, midY - 2.3, 11.2, 7.2);
        NSBezierPath *mon = [NSBezierPath bezierPathWithRoundedRect:screenRect xRadius:1.5 yRadius:1.5];
        mon.lineWidth = 1.2;
        [mon stroke];
        NSBezierPath *stand = [NSBezierPath bezierPath];
        stand.lineWidth = 1.15;
        [stand moveToPoint:NSMakePoint(NSMidX(screenRect), NSMinY(screenRect))];
        [stand lineToPoint:NSMakePoint(NSMidX(screenRect), NSMinY(screenRect) - 2.0)];
        [stand moveToPoint:NSMakePoint(NSMidX(screenRect) - 2.8, NSMinY(screenRect) - 2.0)];
        [stand lineToPoint:NSMakePoint(NSMidX(screenRect) + 2.8, NSMinY(screenRect) - 2.0)];
        [stand stroke];
        if (self.isPrimary) {
            NSColor *core = (self.isCurrent || self.isPending)
                ? glacier
                : [NSColor colorWithSRGBRed:0.188 green:0.820 blue:0.345 alpha:0.95]; // #30D158
            [core setFill];
            NSRect dot = NSMakeRect(NSMidX(screenRect) - 1.3, NSMidY(screenRect) - 1.3, 2.6, 2.6);
            [[NSBezierPath bezierPathWithOvalInRect:dot] fill];
        }
        leftX += 15.2;
    }

    if (self.isPending) {
        CGFloat dotAlpha = 0.35 + 0.65 * self.pulsePhase;
        [[glacier colorWithAlphaComponent:dotAlpha] setFill];
        NSRect pDot = NSMakeRect(rightEdge - 4.0, midY - 2.0, 4.0, 4.0);
        [[NSBezierPath bezierPathWithOvalInRect:pDot] fill];
        rightEdge -= 6.5;
    }

    NSString *label = self.displayText ?: @"";
    if (label.length > 0 && rightEdge > leftX + 4.0) {
        NSFont *font = [NSFont systemFontOfSize:11.5
                                         weight:(self.isCurrent || self.isPending) ? NSFontWeightSemibold : NSFontWeightMedium];
        NSColor *fg = self.isCurrent
            ? [NSColor colorWithSRGBRed:0.957 green:0.957 blue:0.965 alpha:1.0] // #F4F4F6
            : ((self.isPending || self.hovered)
                ? [NSColor colorWithSRGBRed:0.902 green:0.925 blue:0.949 alpha:1.0] // #E6ECF2
                : [NSColor colorWithSRGBRed:0.620 green:0.624 blue:0.655 alpha:1.0]); // #9E9FA7
        NSMutableParagraphStyle *ps = [[NSMutableParagraphStyle alloc] init];
        ps.lineBreakMode = NSLineBreakByTruncatingTail;
        ps.alignment = (self.chipKind == 2) ? NSTextAlignmentCenter : NSTextAlignmentLeft;
        NSDictionary *attrs = @{
            NSFontAttributeName: font,
            NSForegroundColorAttributeName: fg,
            NSParagraphStyleAttributeName: ps,
        };
        CGSize ts = [label sizeWithAttributes:attrs];
        NSRect tr = NSMakeRect(leftX, floor(midY - ts.height * 0.5), rightEdge - leftX, ceil(ts.height));
        [label drawInRect:tr withAttributes:attrs];
    }

    // 1px x 14px breathing divider (#2E3138) between adjacent inactive tabs
    if (self.showTrailingDivider && !self.isCurrent && !self.isPending && !self.hovered) {
        [[NSColor colorWithSRGBRed:0.180 green:0.192 blue:0.220 alpha:0.95] setFill];
        NSRect divRect = NSMakeRect(NSMaxX(b) - 0.5, floor((NSHeight(b) - 14.0) * 0.5), 1.0, 14.0);
        NSRectFill(divRect);
    }
}
@end

@implementation PLStreamBarController
- (instancetype)initWithOwner:(PLWindowHandle *)owner icon:(NSImage *)icon {
    self = [super init];
    if (!self) return nil;
    _owner = owner;
    _expanded = NO;
    _pinned = NO;
    _pendingDisplayIndex = -1;
    _displayTabs = @[];
    _activeChips = [NSMutableArray array];

    NSVisualEffectView *bar = [[NSVisualEffectView alloc] initWithFrame:NSMakeRect(0, 0, 56, 12)];
    bar.material = NSVisualEffectMaterialHUDWindow;
    bar.blendingMode = NSVisualEffectBlendingModeWithinWindow;
    bar.state = NSVisualEffectStateActive;
    bar.appearance = [NSAppearance appearanceNamed:NSAppearanceNameVibrantDark];
    bar.wantsLayer = YES;
    bar.layer.cornerRadius = 6.0;
    bar.layer.borderWidth = 1.0;
    bar.layer.borderColor = [[NSColor colorWithWhite:1.0 alpha:0.20] CGColor];
    bar.layer.backgroundColor = [[NSColor colorWithSRGBRed:0.086 green:0.133 blue:0.169 alpha:0.78] CGColor];
    bar.layer.masksToBounds = YES;
    bar.alphaValue = 0.58;
    _barView = bar;

    // Docked Windowed Multi-Display Tab Bar (Plan B Mist-Teal & Glacier Vibrancy)
    NSView *compactTabs = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, 200, 32)];
    compactTabs.hidden = YES;
    [bar addSubview:compactTabs];
    _compactTabBar = compactTabs;

    // Tiny grabber pill shown when collapsed
    NSView *handle = [[NSView alloc] initWithFrame:NSMakeRect(16, 4, 24, 3.5)];
    handle.wantsLayer = YES;
    handle.layer.cornerRadius = 1.75;
    handle.layer.backgroundColor = [[NSColor colorWithWhite:1.0 alpha:0.72] CGColor];
    handle.translatesAutoresizingMaskIntoConstraints = NO;
    [bar addSubview:handle];
    [NSLayoutConstraint activateConstraints:@[
        [handle.centerXAnchor constraintEqualToAnchor:bar.centerXAnchor],
        [handle.centerYAnchor constraintEqualToAnchor:bar.centerYAnchor],
        [handle.widthAnchor constraintEqualToConstant:24.0],
        [handle.heightAnchor constraintEqualToConstant:3.5],
    ]];
    _handlePill = handle;

    // Brief capture hint shown when entering locked/native mouse mode
    NSTextField *hint = [NSTextField labelWithString:@"已锁定鼠标 · 轻按 ⌃⌥ 释放并打开设置"];
    hint.textColor = [NSColor colorWithWhite:0.96 alpha:1.0];
    hint.font = [NSFont systemFontOfSize:11.5 weight:NSFontWeightMedium];
    hint.alignment = NSTextAlignmentCenter;
    hint.translatesAutoresizingMaskIntoConstraints = NO;
    hint.hidden = YES;
    [bar addSubview:hint];
    [NSLayoutConstraint activateConstraints:@[
        [hint.centerXAnchor constraintEqualToAnchor:bar.centerXAnchor],
        [hint.centerYAnchor constraintEqualToAnchor:bar.centerYAnchor],
    ]];
    _hintLabel = hint;

    NSStackView *root = [[NSStackView alloc] initWithFrame:bar.bounds];
    root.orientation = NSUserInterfaceLayoutOrientationHorizontal;
    root.alignment = NSLayoutAttributeCenterY;
    root.spacing = 6.0;
    root.edgeInsets = NSEdgeInsetsMake(4, 10, 4, 10);
    root.translatesAutoresizingMaskIntoConstraints = NO;
    root.hidden = YES;
    [bar addSubview:root];
    [NSLayoutConstraint activateConstraints:@[
        [root.leadingAnchor constraintEqualToAnchor:bar.leadingAnchor],
        [root.trailingAnchor constraintEqualToAnchor:bar.trailingAnchor],
        [root.topAnchor constraintEqualToAnchor:bar.topAnchor],
        [root.bottomAnchor constraintEqualToAnchor:bar.bottomAnchor],
    ]];
    _rootStack = root;

    NSButton *toggle = [NSButton buttonWithTitle:@"" target:self action:@selector(onTogglePin:)];
    toggle.bordered = NO;
    toggle.imagePosition = NSImageLeft;
    toggle.translatesAutoresizingMaskIntoConstraints = NO;
    if (icon) {
        toggle.image = pl_make_smooth_icon(icon, 18.0, 4.5, 0.5);
    }
    toggle.attributedTitle = [[NSAttributedString alloc] initWithString:@" PiuLink" attributes:@{
        NSForegroundColorAttributeName: [NSColor whiteColor],
        NSFontAttributeName: [NSFont systemFontOfSize:12.0 weight:NSFontWeightSemibold],
    }];
    [toggle sizeToFit];
    [toggle.widthAnchor constraintGreaterThanOrEqualToConstant:78.0].active = YES;
    [toggle.heightAnchor constraintEqualToConstant:24.0].active = YES;
    [toggle setContentCompressionResistancePriority:NSLayoutPriorityRequired
                                     forOrientation:NSLayoutConstraintOrientationHorizontal];
    [toggle setContentHuggingPriority:NSLayoutPriorityRequired
                       forOrientation:NSLayoutConstraintOrientationHorizontal];
    _toggleBtn = toggle;
    [root addArrangedSubview:toggle];

    // Recessed Segmented Capsule Track (#101820) shown inside fullscreen/expanded floating control pod
    NSView *capsuleTrack = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, 120, 26)];
    capsuleTrack.wantsLayer = YES;
    capsuleTrack.layer.cornerRadius = 8.5;
    capsuleTrack.layer.borderWidth = 1.0;
    capsuleTrack.layer.borderColor = [[NSColor colorWithSRGBRed:0.557 green:0.773 blue:0.816 alpha:0.18] CGColor];
    capsuleTrack.layer.backgroundColor = [[NSColor colorWithSRGBRed:0.063 green:0.094 blue:0.125 alpha:0.92] CGColor];
    capsuleTrack.translatesAutoresizingMaskIntoConstraints = NO;
    capsuleTrack.hidden = YES;
    NSLayoutConstraint *capW = [capsuleTrack.widthAnchor constraintEqualToConstant:120.0];
    capW.active = YES;
    [capsuleTrack.heightAnchor constraintEqualToConstant:26.0].active = YES;
    [capsuleTrack setContentCompressionResistancePriority:NSLayoutPriorityRequired
                                           forOrientation:NSLayoutConstraintOrientationHorizontal];
    _inlineCapsuleTrack = capsuleTrack;
    _inlineCapsuleWidthConstraint = capW;
    [root addArrangedSubview:capsuleTrack];

    NSStackView *actions = [[NSStackView alloc] initWithFrame:NSZeroRect];
    actions.orientation = NSUserInterfaceLayoutOrientationHorizontal;
    actions.alignment = NSLayoutAttributeCenterY;
    actions.spacing = 6.0;
    actions.translatesAutoresizingMaskIntoConstraints = NO;
    _actionsStack = actions;

    _statusLabel = [NSTextField labelWithString:@""];
    _statusLabel.textColor = [NSColor colorWithWhite:0.84 alpha:1.0];
    _statusLabel.font = [NSFont monospacedDigitSystemFontOfSize:11.0 weight:NSFontWeightMedium];
    _statusLabel.translatesAutoresizingMaskIntoConstraints = NO;
    [_statusLabel setContentCompressionResistancePriority:NSLayoutPriorityDefaultHigh
                                           forOrientation:NSLayoutConstraintOrientationHorizontal];

    _fullscreenBtn = pl_make_pill_button(@"全屏", self, @selector(onFullscreen:), NO);
    _zoomBtn = pl_make_pill_button(@"缩放 100% ▾", self, @selector(onZoomMenu:), NO);
    _mouseBtn = pl_make_pill_button(@"桌面模式", self, @selector(onMouseMode:), NO);
    _viewOnlyBtn = pl_make_pill_button(@"只看", self, @selector(onViewOnly:), NO);
    _micBtn = pl_make_pill_button(@"麦克风", self, @selector(onMic:), NO);
    _shortcutBtn = pl_make_pill_button(@"快捷键 ▾", self, @selector(onShortcutsMenu:), NO);
    _hudBtn = pl_make_pill_button(@"HUD", self, @selector(onHud:), NO);
    NSButton *idrBtn = pl_make_pill_button(@"刷新", self, @selector(onIdr:), NO);
    NSButton *discBtn = pl_make_pill_button(@"断开串流", self, @selector(onDisconnect:), YES);

    [actions addArrangedSubview:_statusLabel];
    [actions addArrangedSubview:_fullscreenBtn];
    [actions addArrangedSubview:_zoomBtn];
    [actions addArrangedSubview:_mouseBtn];
    [actions addArrangedSubview:_viewOnlyBtn];
    [actions addArrangedSubview:_micBtn];
    [actions addArrangedSubview:_shortcutBtn];
    [actions addArrangedSubview:_hudBtn];
    [actions addArrangedSubview:idrBtn];
    [actions addArrangedSubview:discBtn];
    [root addArrangedSubview:actions];

    // Floating onboarding / fullscreen-exit guide pill displayed below the bar on entry & fullscreen
    NSVisualEffectView *guide = [[NSVisualEffectView alloc] initWithFrame:NSMakeRect(0, 0, 460, 32)];
    guide.material = NSVisualEffectMaterialHUDWindow;
    guide.blendingMode = NSVisualEffectBlendingModeWithinWindow;
    guide.state = NSVisualEffectStateActive;
    guide.appearance = [NSAppearance appearanceNamed:NSAppearanceNameVibrantDark];
    guide.wantsLayer = YES;
    guide.layer.cornerRadius = 15.0;
    guide.layer.borderWidth = 1.0;
    guide.layer.borderColor = [[NSColor colorWithWhite:1.0 alpha:0.22] CGColor];
    guide.layer.backgroundColor = [[NSColor colorWithRed:0.08 green:0.10 blue:0.13 alpha:0.84] CGColor];
    guide.layer.masksToBounds = YES;
    guide.hidden = YES;
    _guideView = guide;

    NSStackView *guideStack = [[NSStackView alloc] initWithFrame:guide.bounds];
    guideStack.orientation = NSUserInterfaceLayoutOrientationHorizontal;
    guideStack.alignment = NSLayoutAttributeCenterY;
    guideStack.spacing = 10.0;
    guideStack.edgeInsets = NSEdgeInsetsMake(4, 14, 4, 8);
    guideStack.translatesAutoresizingMaskIntoConstraints = NO;
    [guide addSubview:guideStack];
    [NSLayoutConstraint activateConstraints:@[
        [guideStack.leadingAnchor constraintEqualToAnchor:guide.leadingAnchor],
        [guideStack.trailingAnchor constraintEqualToAnchor:guide.trailingAnchor],
        [guideStack.topAnchor constraintEqualToAnchor:guide.topAnchor],
        [guideStack.bottomAnchor constraintEqualToAnchor:guide.bottomAnchor],
    ]];

    NSTextField *guideLabel = [NSTextField labelWithString:@""];
    guideLabel.textColor = [NSColor colorWithWhite:0.96 alpha:1.0];
    guideLabel.font = [NSFont systemFontOfSize:11.5 weight:NSFontWeightMedium];
    guideLabel.lineBreakMode = NSLineBreakByTruncatingTail;
    guideLabel.translatesAutoresizingMaskIntoConstraints = NO;
    _guideLabel = guideLabel;

    NSButton *dismissBtn = pl_make_pill_button(@"知道了", self, @selector(onDismissGuide:), NO);
    _guideDismissBtn = dismissBtn;

    [guideStack addArrangedSubview:guideLabel];
    [guideStack addArrangedSubview:dismissBtn];

    [self syncLabels];
    return self;
}

- (void)setStatusText:(NSString *)text {
    if (_statusLabel) {
        _statusLabel.stringValue = text ?: @"";
    }
}

- (void)syncLabels {
    if (!_owner) return;
    NSString *fsTitle = _owner->fullscreen ? @"退出全屏" : @"全屏";
    _fullscreenBtn.attributedTitle = [[NSAttributedString alloc] initWithString:fsTitle attributes:@{
        NSForegroundColorAttributeName: [NSColor whiteColor],
        NSFontAttributeName: [NSFont systemFontOfSize:12.0 weight:_owner->fullscreen ? NSFontWeightSemibold : NSFontWeightMedium],
    }];
    _fullscreenBtn.layer.backgroundColor = _owner->fullscreen
        ? [[NSColor colorWithRed:0.20 green:0.38 blue:0.91 alpha:0.95] CGColor]
        : [[NSColor colorWithWhite:1.0 alpha:0.13] CGColor];
    int32_t zoomPct = atomic_load_explicit(&_owner->zoom_percent, memory_order_acquire);
    if (zoomPct < 100) zoomPct = 100;
    BOOL zoomed = (zoomPct != 100);
    NSString *zTitle = [NSString stringWithFormat:@"缩放 %d%% ▾", zoomPct];
    _zoomBtn.attributedTitle = [[NSAttributedString alloc] initWithString:zTitle attributes:@{
        NSForegroundColorAttributeName: [NSColor whiteColor],
        NSFontAttributeName: [NSFont systemFontOfSize:12.0 weight:zoomed ? NSFontWeightSemibold : NSFontWeightMedium],
    }];
    _zoomBtn.layer.backgroundColor = zoomed
        ? [[NSColor colorWithRed:0.20 green:0.38 blue:0.91 alpha:0.95] CGColor]
        : [[NSColor colorWithWhite:1.0 alpha:0.13] CGColor];
    NSString *mTitle = _owner->mouse_captured ? @"游戏模式（锁鼠）" : @"桌面模式";
    _mouseBtn.attributedTitle = [[NSAttributedString alloc] initWithString:mTitle attributes:@{
        NSForegroundColorAttributeName: [NSColor whiteColor],
        NSFontAttributeName: [NSFont systemFontOfSize:12.0 weight:_owner->mouse_captured ? NSFontWeightSemibold : NSFontWeightMedium],
    }];
    _mouseBtn.layer.backgroundColor = _owner->mouse_captured
        ? [[NSColor colorWithRed:0.20 green:0.38 blue:0.91 alpha:0.95] CGColor]
        : [[NSColor colorWithWhite:1.0 alpha:0.13] CGColor];
    NSString *vTitle = _owner->view_only ? @"只看中" : @"只看";
    _viewOnlyBtn.attributedTitle = [[NSAttributedString alloc] initWithString:vTitle attributes:@{
        NSForegroundColorAttributeName: [NSColor whiteColor],
        NSFontAttributeName: [NSFont systemFontOfSize:12.0 weight:NSFontWeightMedium],
    }];
    _viewOnlyBtn.layer.backgroundColor = _owner->view_only
        ? [[NSColor colorWithRed:0.16 green:0.52 blue:0.96 alpha:0.92] CGColor]
        : [[NSColor colorWithWhite:1.0 alpha:0.13] CGColor];
    if (_micBtn) {
        bool micAvail = atomic_load_explicit(&_owner->mic_available, memory_order_acquire);
        int32_t micState = atomic_load_explicit(&_owner->mic_state, memory_order_acquire);
        _micBtn.hidden = !micAvail;
        NSString *micTitle = @"麦克风";
        NSColor *micBgColor = [NSColor colorWithWhite:1.0 alpha:0.13];
        NSFontWeight micWeight = NSFontWeightMedium;
        if (micState == 2) {
            micTitle = @"麦克风开";
            micBgColor = [NSColor colorWithRed:0.14 green:0.62 blue:0.44 alpha:0.94];
            micWeight = NSFontWeightSemibold;
        } else if (micState == 1) {
            micTitle = @"连接中…";
            micBgColor = [NSColor colorWithRed:0.20 green:0.38 blue:0.91 alpha:0.92];
            micWeight = NSFontWeightSemibold;
        }
        _micBtn.attributedTitle = [[NSAttributedString alloc] initWithString:micTitle attributes:@{
            NSForegroundColorAttributeName: [NSColor whiteColor],
            NSFontAttributeName: [NSFont systemFontOfSize:12.0 weight:micWeight],
        }];
        _micBtn.layer.backgroundColor = [micBgColor CGColor];
    }
    NSString *tTitle = _pinned ? @" PiuLink ·" : @" PiuLink";
    _toggleBtn.attributedTitle = [[NSAttributedString alloc] initWithString:tTitle attributes:@{
        NSForegroundColorAttributeName: [NSColor whiteColor],
        NSFontAttributeName: [NSFont systemFontOfSize:12.0 weight:NSFontWeightSemibold],
    }];
}

- (void)invalidateTimers {
    if (_pulseTimer) {
        [_pulseTimer invalidate];
        _pulseTimer = nil;
    }
}

- (void)selectDisplayAtIndex:(int32_t)idx {
    if (!_owner || idx < 0) return;
    PLWindowEvent ev = { PL_EV_SELECT_DISPLAY, idx, 0, 0, 0 };
    pl_push_event(_owner, ev);
    if (_owner->window && _owner->view) {
        [_owner->window makeFirstResponder:_owner->view];
    }
}

- (void)onOverflowDisplayMenuItem:(NSMenuItem *)item {
    [self selectDisplayAtIndex:(int32_t)item.tag];
}

- (void)showOverflowDisplayMenuFromView:(NSView *)anchor {
    if (_displayTabs.count < 2 || !anchor) return;
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@"切换屏幕"];
    for (PLDisplayTabModel *m in _displayTabs) {
        NSString *hk = (m.index >= 0 && m.index < 9)
            ? [NSString stringWithFormat:@"  ⌃⌥⇧%d", m.index + 1]
            : @"";
        NSString *pri = m.isPrimary ? @" (主屏)" : @"";
        NSString *title = [NSString stringWithFormat:@"%@%@%@", [m labelForTier:0], pri, hk];
        NSMenuItem *mi = [[NSMenuItem alloc] initWithTitle:title
                                                    action:@selector(onOverflowDisplayMenuItem:)
                                             keyEquivalent:@""];
        mi.target = self;
        mi.tag = m.index;
        mi.state = m.isCurrent ? NSControlStateValueOn : NSControlStateValueOff;
        [menu addItem:mi];
    }
    [menu addItem:[NSMenuItem separatorItem]];
    NSMenuItem *zoomSubItem = [[NSMenuItem alloc] initWithTitle:@"画面缩放" action:nil keyEquivalent:@""];
    zoomSubItem.submenu = [self buildZoomMenu];
    [menu addItem:zoomSubItem];
    NSPoint pt = NSMakePoint(0, anchor.bounds.size.height + 4.0);
    [menu popUpMenuPositioningItem:nil atLocation:pt inView:anchor];
    if (_owner && _owner->window && _owner->view) {
        [_owner->window makeFirstResponder:_owner->view];
    }
}

- (void)updatePulseTimerState {
    if (_pendingDisplayIndex >= 0 && _displayTabs.count >= 2) {
        if (!_pulseTimer) {
            __weak PLStreamBarController *weakSelf = self;
            _pulseTimer = [NSTimer timerWithTimeInterval:0.06
                                                 repeats:YES
                                                   block:^(NSTimer *timer) {
                (void)timer;
                PLStreamBarController *strongSelf = weakSelf;
                if (!strongSelf) return;
                strongSelf.pulsePhaseStep += 0.30;
                CGFloat phase = (CGFloat)(0.5 + 0.5 * sin(strongSelf.pulsePhaseStep));
                for (PLDisplayTabChipView *chip in strongSelf.activeChips) {
                    if (chip.isPending) {
                        chip.pulsePhase = phase;
                        [chip setNeedsDisplay:YES];
                    }
                }
            }];
            [[NSRunLoop mainRunLoop] addTimer:_pulseTimer forMode:NSRunLoopCommonModes];
        }
    } else {
        [self invalidateTimers];
    }
}

- (CGFloat)rebuildDisplayTabViewsForBounds:(NSRect)bounds {
    [_activeChips removeAllObjects];
    for (NSView *sub in [_compactTabBar.subviews copy]) {
        [sub removeFromSuperview];
    }
    for (NSView *sub in [_inlineCapsuleTrack.subviews copy]) {
        [sub removeFromSuperview];
    }

    NSUInteger total = _displayTabs.count;
    if (total < 2) {
        _inlineCapsuleTrack.hidden = YES;
        return 0.0;
    }

    CGFloat curPulse = (CGFloat)(0.5 + 0.5 * sin(_pulsePhaseStep));
    __weak PLStreamBarController *weakSelf = self;

    // 1. Build inline recessed segmented capsule chips for Fullscreen / Expanded control pod
    _inlineCapsuleTrack.hidden = NO;
    NSUInteger capMaxDirect = (total > 4) ? 3 : total;
    CGFloat capX = 3.0;
    for (NSUInteger i = 0; i < capMaxDirect; i++) {
        PLDisplayTabModel *m = _displayTabs[i];
        BOOL isPend = (_pendingDisplayIndex == m.index);
        BOOL isCur = m.isCurrent && (_pendingDisplayIndex < 0);
        NSString *txt = (total <= 3) ? [m labelForTier:1] : [m labelForTier:2];
        CGFloat w = [PLDisplayTabChipView preferredWidthForText:txt hasIcon:YES isPending:isPend isCapsule:YES];
        PLDisplayTabChipView *chip = [[PLDisplayTabChipView alloc] initWithFrame:NSMakeRect(capX, 0, w, 26.0)];
        chip.chipKind = 0;
        chip.displayIndex = m.index;
        chip.displayText = txt;
        chip.isPrimary = m.isPrimary;
        chip.isCurrent = isCur;
        chip.isPending = isPend;
        chip.isCapsuleMode = YES;
        chip.pulsePhase = curPulse;
        int32_t targetIdx = m.index;
        chip.onActivate = ^(PLDisplayTabChipView *sender) {
            (void)sender;
            [weakSelf selectDisplayAtIndex:targetIdx];
        };
        [_inlineCapsuleTrack addSubview:chip];
        [_activeChips addObject:chip];
        capX += w + 2.0;
    }
    if (total > capMaxDirect) {
        BOOL ovPend = NO;
        BOOL ovCur = NO;
        for (NSUInteger k = capMaxDirect; k < total; k++) {
            PLDisplayTabModel *om = _displayTabs[k];
            if (_pendingDisplayIndex == om.index) ovPend = YES;
            if (om.isCurrent && _pendingDisplayIndex < 0) ovCur = YES;
        }
        NSString *moreTxt = [NSString stringWithFormat:@"+%lu ▾", (unsigned long)(total - capMaxDirect)];
        CGFloat w = [PLDisplayTabChipView preferredWidthForText:moreTxt hasIcon:NO isPending:ovPend isCapsule:YES];
        PLDisplayTabChipView *ov = [[PLDisplayTabChipView alloc] initWithFrame:NSMakeRect(capX, 0, w, 26.0)];
        ov.chipKind = 2;
        ov.displayIndex = -2;
        ov.displayText = moreTxt;
        ov.isCurrent = ovCur;
        ov.isPending = ovPend;
        ov.isCapsuleMode = YES;
        ov.pulsePhase = curPulse;
        ov.onActivate = ^(PLDisplayTabChipView *sender) {
            [weakSelf showOverflowDisplayMenuFromView:sender];
        };
        [_inlineCapsuleTrack addSubview:ov];
        [_activeChips addObject:ov];
        capX += w + 2.0;
    }
    _inlineCapsuleWidthConstraint.constant = capX + 1.0;

    // 2. Build Windowed docked UU远程 / Windows Terminal Mist-Teal Tab Bar + right "⋯" expand button
    CGFloat maxAvailW = fmax(220.0, bounds.size.width - 24.0);
    NSUInteger maxDirect = (total > 5) ? 4 : total;
    int chosenTier = 2;
    for (int tier = 0; tier <= 2; tier++) {
        CGFloat sumW = 10.0 + 33.0; // padding + right divider + "⋯" button
        for (NSUInteger i = 0; i < maxDirect; i++) {
            PLDisplayTabModel *m = _displayTabs[i];
            BOOL isPend = (_pendingDisplayIndex == m.index);
            sumW += [PLDisplayTabChipView preferredWidthForText:[m labelForTier:tier]
                                                        hasIcon:YES
                                                      isPending:isPend
                                                      isCapsule:NO] + 2.0;
        }
        if (total > maxDirect) sumW += 48.0;
        if (sumW <= maxAvailW) {
            chosenTier = tier;
            break;
        }
    }

    CGFloat x = 4.0;
    for (NSUInteger i = 0; i < maxDirect; i++) {
        PLDisplayTabModel *m = _displayTabs[i];
        BOOL isPend = (_pendingDisplayIndex == m.index);
        BOOL isCur = m.isCurrent && (_pendingDisplayIndex < 0);
        BOOL nextActive = NO;
        if (i + 1 < maxDirect) {
            PLDisplayTabModel *nm = _displayTabs[i + 1];
            nextActive = (nm.isCurrent && _pendingDisplayIndex < 0) || (_pendingDisplayIndex == nm.index);
        }
        NSString *txt = [m labelForTier:chosenTier];
        CGFloat w = [PLDisplayTabChipView preferredWidthForText:txt hasIcon:YES isPending:isPend isCapsule:NO];
        PLDisplayTabChipView *chip = [[PLDisplayTabChipView alloc] initWithFrame:NSMakeRect(x, 0, w, 32.0)];
        chip.chipKind = 0;
        chip.displayIndex = m.index;
        chip.displayText = txt;
        chip.isPrimary = m.isPrimary;
        chip.isCurrent = isCur;
        chip.isPending = isPend;
        chip.isCapsuleMode = NO;
        chip.showTrailingDivider = ((i + 1 < maxDirect) && !isCur && !isPend && !nextActive);
        chip.pulsePhase = curPulse;
        int32_t targetIdx = m.index;
        chip.onActivate = ^(PLDisplayTabChipView *sender) {
            (void)sender;
            [weakSelf selectDisplayAtIndex:targetIdx];
        };
        [_compactTabBar addSubview:chip];
        [_activeChips addObject:chip];
        x += w + 2.0;
    }
    if (total > maxDirect) {
        BOOL ovPend = NO;
        BOOL ovCur = NO;
        for (NSUInteger k = maxDirect; k < total; k++) {
            PLDisplayTabModel *om = _displayTabs[k];
            if (_pendingDisplayIndex == om.index) ovPend = YES;
            if (om.isCurrent && _pendingDisplayIndex < 0) ovCur = YES;
        }
        NSString *ovTxt = [NSString stringWithFormat:@"+%lu ▾", (unsigned long)(total - maxDirect)];
        CGFloat ow = [PLDisplayTabChipView preferredWidthForText:ovTxt hasIcon:NO isPending:ovPend isCapsule:NO];
        PLDisplayTabChipView *ov = [[PLDisplayTabChipView alloc] initWithFrame:NSMakeRect(x, 0, ow, 32.0)];
        ov.chipKind = 2;
        ov.displayIndex = -2;
        ov.displayText = ovTxt;
        ov.isCurrent = ovCur;
        ov.isPending = ovPend;
        ov.pulsePhase = curPulse;
        ov.onActivate = ^(PLDisplayTabChipView *sender) {
            [weakSelf showOverflowDisplayMenuFromView:sender];
        };
        [_compactTabBar addSubview:ov];
        [_activeChips addObject:ov];
        x += ow + 2.0;
    }

    // 1px x 14px separator before right "⋯" toolbar expand button
    NSView *sep = [[NSView alloc] initWithFrame:NSMakeRect(x + 2.0, 9.0, 1.0, 14.0)];
    sep.wantsLayer = YES;
    sep.layer.backgroundColor = [[NSColor colorWithSRGBRed:0.180 green:0.192 blue:0.220 alpha:0.95] CGColor];
    [_compactTabBar addSubview:sep];
    x += 6.0;

    PLDisplayTabChipView *moreBtn = [[PLDisplayTabChipView alloc] initWithFrame:NSMakeRect(x, 0, 28.0, 32.0)];
    moreBtn.chipKind = 1;
    moreBtn.displayIndex = -1;
    moreBtn.toolTip = @"展开串流控制栏";
    moreBtn.onActivate = ^(PLDisplayTabChipView *sender) {
        (void)sender;
        [weakSelf expandTemporarily:4.0];
    };
    [_compactTabBar addSubview:moreBtn];
    x += 32.0;

    _compactTabBar.frame = NSMakeRect(0, 0, x, 32.0);
    return x;
}

- (void)setDisplayTabs:(NSArray<PLDisplayTabModel *> *)tabs pendingIndex:(int32_t)pendingIndex {
    _displayTabs = tabs ? [tabs copy] : @[];
    _pendingDisplayIndex = pendingIndex;
    [self updatePulseTimerState];
    if (_displayTabs.count >= 2 && _autoExpandedForGuide && !_pinned && _owner && !_owner->fullscreen) {
        _autoExpandedForGuide = NO;
        _keepExpandedUntil = 0;
        _expanded = NO;
        if (_showingGuide && _guideLabel) {
            _guideLabel.stringValue = @"顶部标签栏一键无中断切屏 · ⌃⌥⇧1..9 快捷键秒切 · 点右侧 ⋯ 展开控制栏";
        }
    }
    if (_owner && _owner->view) {
        [self layoutInBounds:_owner->view.bounds animated:YES];
    }
}

- (void)layoutInBounds:(NSRect)bounds {
    [self layoutInBounds:bounds animated:NO];
}

- (void)layoutInBounds:(NSRect)bounds animated:(BOOL)animated {
    BOOL hasMulti = (_displayTabs.count >= 2);
    BOOL isFs = (_owner && _owner->fullscreen);
    BOOL isCaptured = (_owner && _owner->mouse_captured);
    CGFloat compactW = [self rebuildDisplayTabViewsForBounds:bounds];

    BOOL showFull = _expanded || _pinned;
    BOOL showHint = !showFull && _showingHint;
    BOOL showCompactTabs = !showFull && !showHint && hasMulti && !isFs && !isCaptured && compactW > 0.0;

    CGFloat maxFullW = bounds.size.width > 40.0 ? bounds.size.width - 16.0 : 880.0;
    CGFloat desiredFullW = hasMulti ? (854.0 + _inlineCapsuleWidthConstraint.constant) : 846.0;
    CGFloat fullW = fmin(desiredFullW, maxFullW);

    CGFloat barW = showFull ? fullW : (showHint ? 256.0 : (showCompactTabs ? compactW : 56.0));
    CGFloat barH = showFull ? (hasMulti ? 36.0 : 34.0) : (showHint ? 26.0 : (showCompactTabs ? 32.0 : 12.0));
    CGFloat topMargin = (showFull || showHint) ? 10.0 : (showCompactTabs ? 5.0 : 4.0);
    CGFloat x = floor((bounds.size.width - barW) * 0.5);
    CGFloat y = bounds.size.height - barH - topMargin;
    if (x < 8.0) x = 8.0;
    if (y < 4.0) y = 4.0;
    NSRect targetFrame = NSMakeRect(x, y, barW, barH);
    CGFloat targetRadius = showFull ? (hasMulti ? 13.0 : 17.0) : (showHint ? 13.0 : (showCompactTabs ? 10.0 : 6.0));
    CGFloat targetAlpha = showFull ? 0.98 : (showHint ? 0.92 : (showCompactTabs ? 0.96 : 0.58));

    _rootStack.hidden = !showFull;
    _hintLabel.hidden = !showHint;
    _compactTabBar.hidden = !showCompactTabs;
    _handlePill.hidden = (showFull || showHint || showCompactTabs);
    if (showCompactTabs) {
        _compactTabBar.frame = NSMakeRect(0, 0, barW, barH);
    }
    _barView.layer.borderColor = (showCompactTabs || (showFull && hasMulti))
        ? [[NSColor colorWithSRGBRed:0.557 green:0.773 blue:0.816 alpha:0.24] CGColor]
        : [[NSColor colorWithWhite:1.0 alpha:0.20] CGColor];

    CGFloat guideMaxW = bounds.size.width > 40.0 ? bounds.size.width - 24.0 : 480.0;
    CGFloat guideW = fmin(isFs ? 516.0 : (hasMulti ? 476.0 : 420.0), guideMaxW);
    CGFloat guideH = 32.0;
    CGFloat guideX = floor((bounds.size.width - guideW) * 0.5);
    CGFloat guideY = y - guideH - 8.0;
    if (guideX < 8.0) guideX = 8.0;
    if (guideY < 8.0) guideY = 8.0;
    NSRect guideFrame = NSMakeRect(guideX, guideY, guideW, guideH);
    _guideView.hidden = !_showingGuide;

    if (animated) {
        [NSAnimationContext runAnimationGroup:^(NSAnimationContext *ctx) {
            ctx.duration = 0.16;
            ctx.timingFunction = [CAMediaTimingFunction functionWithName:kCAMediaTimingFunctionEaseOut];
            self.barView.animator.frame = targetFrame;
            self.barView.animator.alphaValue = targetAlpha;
            self.barView.layer.cornerRadius = targetRadius;
            if (self.showingGuide) {
                self.guideView.animator.frame = guideFrame;
                self.guideView.animator.alphaValue = 0.96;
            }
        } completionHandler:nil];
    } else {
        _barView.frame = targetFrame;
        _barView.alphaValue = targetAlpha;
        _barView.layer.cornerRadius = targetRadius;
        _guideView.frame = guideFrame;
        _guideView.alphaValue = _showingGuide ? 0.96 : 0.0;
    }
    if (_owner && _owner->view) {
        pl_layout_hud_with_bar(_owner->view, targetFrame);
    }
}

- (void)setExpanded:(BOOL)expanded animated:(BOOL)animated {
    if (_expanded == expanded) return;
    _expanded = expanded;
    if (expanded) {
        _showingHint = NO;
    }
    if (_owner && _owner->view) {
        [self layoutInBounds:_owner->view.bounds animated:animated];
    }
}

- (void)expandTemporarily:(NSTimeInterval)seconds {
    _showingHint = NO;
    _keepExpandedUntil = CFAbsoluteTimeGetCurrent() + seconds;
    _expanded = YES;
    if (_owner && _owner->view) {
        [self layoutInBounds:_owner->view.bounds animated:YES];
    }
}

- (void)showCaptureHint:(NSString *)text duration:(NSTimeInterval)seconds {
    _hintLabel.stringValue = text;
    _showingHint = YES;
    _expanded = NO;
    _pinned = NO;
    uint64_t gen = ++_hintGeneration;
    if (_owner && _owner->view) {
        [self layoutInBounds:_owner->view.bounds animated:YES];
    }
    __weak PLStreamBarController *weakSelf = self;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(seconds * NSEC_PER_SEC)),
                   dispatch_get_main_queue(), ^{
        PLStreamBarController *strongSelf = weakSelf;
        if (!strongSelf || strongSelf.hintGeneration != gen) return;
        strongSelf.showingHint = NO;
        if (strongSelf.owner && strongSelf.owner->view) {
            [strongSelf layoutInBounds:strongSelf.owner->view.bounds animated:YES];
        }
    });
}

- (void)showEntryGuide:(BOOL)fullscreen duration:(NSTimeInterval)seconds {
    BOOL hasMulti = (_displayTabs.count >= 2);
    if (_guideLabel) {
        if (fullscreen) {
            _guideLabel.stringValue = hasMulti
                ? @"全屏模式 · 移至顶部呼出多屏胶囊与控制栏 · ⌃⌥⇧1..9 切屏 · ⌃⌘F 退出全屏"
                : @"全屏模式 · 移至顶部居中呼出控制栏 · ⌃⌘F 退出全屏 · ⌃⌥⇧Q 断开";
        } else {
            _guideLabel.stringValue = hasMulti
                ? @"顶部标签栏一键无中断切屏 · ⌃⌥⇧1..9 快捷键秒切 · 点右侧 ⋯ 展开控制栏"
                : @"顶部居中悬浮栏可切换全屏与快捷键 · 按 ⌃⌘F 切换全屏";
        }
    }
    _showingGuide = YES;
    uint64_t gen = ++_guideGeneration;
    if (_owner && !_owner->mouse_captured && (fullscreen || !hasMulti)) {
        _autoExpandedForGuide = !fullscreen;
        [self expandTemporarily:seconds];
    } else if (_owner && _owner->view) {
        [self layoutInBounds:_owner->view.bounds animated:YES];
    }
    __weak PLStreamBarController *weakSelf = self;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(seconds * NSEC_PER_SEC)),
                   dispatch_get_main_queue(), ^{
        PLStreamBarController *strongSelf = weakSelf;
        if (!strongSelf || strongSelf.guideGeneration != gen) return;
        strongSelf.showingGuide = NO;
        strongSelf.autoExpandedForGuide = NO;
        if (strongSelf.owner && strongSelf.owner->view) {
            [strongSelf layoutInBounds:strongSelf.owner->view.bounds animated:YES];
        }
    });
}

- (void)showToast:(NSString *)text duration:(NSTimeInterval)seconds {
    if (!text || text.length == 0) return;
    if (_guideLabel) {
        _guideLabel.stringValue = text;
    }
    _showingGuide = YES;
    uint64_t gen = ++_guideGeneration;
    if (_owner && _owner->view) {
        [self layoutInBounds:_owner->view.bounds animated:YES];
    }
    __weak PLStreamBarController *weakSelf = self;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(seconds * NSEC_PER_SEC)),
                   dispatch_get_main_queue(), ^{
        PLStreamBarController *strongSelf = weakSelf;
        if (!strongSelf || strongSelf.guideGeneration != gen) return;
        strongSelf.showingGuide = NO;
        if (strongSelf.owner && strongSelf.owner->view) {
            [strongSelf layoutInBounds:strongSelf.owner->view.bounds animated:YES];
        }
    });
}

- (void)dismissGuide {
    _guideGeneration++;
    if (!_showingGuide) return;
    _showingGuide = NO;
    if (_owner && _owner->view) {
        [self layoutInBounds:_owner->view.bounds animated:YES];
        if (_owner->window) {
            [_owner->window makeFirstResponder:_owner->view];
        }
    }
}

- (void)onDismissGuide:(id)sender {
    (void)sender;
    [self dismissGuide];
}

- (void)updateForMousePoint:(NSPoint)loc inBounds:(NSRect)bounds {
    if (_pinned) {
        if (!_expanded) [self setExpanded:YES animated:YES];
        return;
    }
    if (_owner && _owner->mouse_captured) {
        if (_expanded) [self setExpanded:NO animated:YES];
        return;
    }
    BOOL hasMulti = (_displayTabs.count >= 2);
    BOOL isFs = (_owner && _owner->fullscreen);
    if (!_expanded) {
        // In Windowed multi-display mode, the compact tab bar is permanently docked at top center;
        // hovering a display tab must stay rock-steady without auto-expanding the full toolbar
        // (users click the trailing "⋯" button to expand the full toolbar).
        if (hasMulti && !isFs) {
            return;
        }
        CGFloat centerX = bounds.size.width * 0.5;
        CGFloat halfHotW = (hasMulti && isFs) ? 140.0 : 64.0;
        if (fabs(loc.x - centerX) <= halfHotW && loc.y >= bounds.size.height - 22.0) {
            [self setExpanded:YES animated:YES];
        }
    } else {
        NSRect hotZone = NSInsetRect(_barView.frame, -14.0, -14.0);
        BOOL inGuide = _showingGuide && NSPointInRect(loc, NSInsetRect(_guideView.frame, -8.0, -8.0));
        if (NSPointInRect(loc, hotZone) || inGuide) {
            _keepExpandedUntil = 0;
        } else if (CFAbsoluteTimeGetCurrent() >= _keepExpandedUntil) {
            _autoExpandedForGuide = NO;
            [self setExpanded:NO animated:YES];
        }
    }
}

- (void)onTogglePin:(id)sender {
    (void)sender;
    _pinned = !_pinned;
    _expanded = _pinned;
    [self syncLabels];
    if (_owner && _owner->view) {
        [self layoutInBounds:_owner->view.bounds animated:YES];
        [_owner->window makeFirstResponder:_owner->view];
    }
}

- (void)emitAction:(int32_t)code {
    if (!_owner) return;
    PLWindowEvent ev = { PL_EV_TOOLBAR, code, 0, 0, 0 };
    pl_push_event(_owner, ev);
    if (_owner->window && _owner->view) {
        [_owner->window makeFirstResponder:_owner->view];
    }
}

- (void)onFullscreen:(id)sender { (void)sender; [self emitAction:1]; }
- (void)onMouseMode:(id)sender { (void)sender; [self emitAction:2]; }
- (void)onHud:(id)sender { (void)sender; [self emitAction:3]; }
- (void)onIdr:(id)sender { (void)sender; [self emitAction:4]; }
- (void)onDisconnect:(id)sender { (void)sender; [self emitAction:5]; }
- (void)onViewOnly:(id)sender { (void)sender; [self emitAction:6]; }
- (void)onShortcutCad:(id)sender { (void)sender; [self emitAction:7]; }
- (void)onShortcutWinD:(id)sender { (void)sender; [self emitAction:8]; }
- (void)onShortcutAltTab:(id)sender { (void)sender; [self emitAction:9]; }
- (void)onShortcutTaskMgr:(id)sender { (void)sender; [self emitAction:10]; }
- (void)onMic:(id)sender { (void)sender; [self emitAction:11]; }

- (void)onZoomMenuItem:(NSMenuItem *)item {
    if (!_owner) return;
    int32_t pct = (int32_t)item.tag;
    PLWindowEvent ev = { PL_EV_SET_ZOOM, pct, 0, 0, 0 };
    pl_push_event(_owner, ev);
    if (_owner->window && _owner->view) {
        [_owner->window makeFirstResponder:_owner->view];
    }
}

- (NSMenu *)buildZoomMenu {
    int32_t curZoom = _owner ? atomic_load_explicit(&_owner->zoom_percent, memory_order_acquire) : 100;
    if (curZoom < 100) curZoom = 100;
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@"画面缩放"];
    static const int32_t kLevels[4] = { 100, 125, 150, 200 };
    for (int i = 0; i < 4; i++) {
        int32_t lvl = kLevels[i];
        NSString *title = (lvl == 100)
            ? @"100%（默认）  ⌃⌥⇧0"
            : [NSString stringWithFormat:@"%d%%", lvl];
        NSMenuItem *mi = [[NSMenuItem alloc] initWithTitle:title
                                                    action:@selector(onZoomMenuItem:)
                                             keyEquivalent:@""];
        mi.target = self;
        mi.tag = lvl;
        mi.state = (curZoom == lvl) ? NSControlStateValueOn : NSControlStateValueOff;
        [menu addItem:mi];
    }
    [menu addItem:[NSMenuItem separatorItem]];
    NSMenuItem *resetItem = [[NSMenuItem alloc] initWithTitle:@"重置为 100%  ⌃⌥⇧0"
                                                       action:@selector(onZoomMenuItem:)
                                                keyEquivalent:@""];
    resetItem.target = self;
    resetItem.tag = 100;
    resetItem.enabled = (curZoom != 100);
    [menu addItem:resetItem];
    return menu;
}

- (void)onZoomMenu:(id)sender {
    NSButton *btn = (NSButton *)sender;
    NSMenu *menu = [self buildZoomMenu];
    NSPoint pt = NSMakePoint(0, btn.bounds.size.height + 4.0);
    [menu popUpMenuPositioningItem:nil atLocation:pt inView:btn];
    if (_owner && _owner->window && _owner->view) {
        [_owner->window makeFirstResponder:_owner->view];
    }
}

- (void)onShortcutsMenu:(id)sender {
    NSButton *btn = (NSButton *)sender;
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@"快捷键"];
    NSMenuItem *i1 = [[NSMenuItem alloc] initWithTitle:@"Ctrl + Alt + Del" action:@selector(onShortcutCad:) keyEquivalent:@""];
    i1.target = self;
    [menu addItem:i1];
    NSMenuItem *i2 = [[NSMenuItem alloc] initWithTitle:@"Win + D（显示桌面）" action:@selector(onShortcutWinD:) keyEquivalent:@""];
    i2.target = self;
    [menu addItem:i2];
    NSMenuItem *i3 = [[NSMenuItem alloc] initWithTitle:@"Alt + Tab（切换窗口）" action:@selector(onShortcutAltTab:) keyEquivalent:@""];
    i3.target = self;
    [menu addItem:i3];
    NSMenuItem *i4 = [[NSMenuItem alloc] initWithTitle:@"Ctrl + Shift + Esc（任务管理器）" action:@selector(onShortcutTaskMgr:) keyEquivalent:@""];
    i4.target = self;
    [menu addItem:i4];
    NSPoint pt = NSMakePoint(0, btn.bounds.size.height + 4.0);
    [menu popUpMenuPositioningItem:nil atLocation:pt inView:btn];
}
@end

@implementation PLPlayerView
- (BOOL)acceptsFirstResponder { return YES; }
- (BOOL)canBecomeKeyView { return YES; }

- (void)layout {
    [super layout];
    [self layoutVideoLayer];
    if (self.barController) {
        [self.barController layoutInBounds:self.bounds];
    }
    pl_layout_hud(self);
}

- (void)layoutVideoLayer {
    if (!self.videoLayer) return;
    NSRect vr = [self videoContentRect];
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    self.videoLayer.frame = vr;
    [CATransaction commit];
}

- (void)updateTrackingAreas {
    [super updateTrackingAreas];
    for (NSTrackingArea *area in [self.trackingAreas copy]) {
        [self removeTrackingArea:area];
    }
    NSTrackingAreaOptions opts = NSTrackingMouseMoved | NSTrackingMouseEnteredAndExited |
                                 NSTrackingActiveAlways | NSTrackingInVisibleRect;
    NSTrackingArea *area = [[NSTrackingArea alloc] initWithRect:self.bounds
                                                        options:opts
                                                          owner:self
                                                       userInfo:nil];
    [self addTrackingArea:area];
}

- (void)mouseExited:(NSEvent *)event {
    (void)event;
    if (self.barController && !self.barController.pinned) {
        [self.barController setExpanded:NO animated:YES];
    }
}

- (BOOL)performKeyEquivalent:(NSEvent *)event {
    NSEventModifierFlags flags = event.modifierFlags & NSEventModifierFlagDeviceIndependentFlagsMask;
    BOOL hasCtrl = (flags & NSEventModifierFlagControl) != 0;
    BOOL hasCmd = (flags & NSEventModifierFlagCommand) != 0;
    BOOL hasOpt = (flags & NSEventModifierFlagOption) != 0;
    BOOL hasShift = (flags & NSEventModifierFlagShift) != 0;
    // Handle macOS-native Ctrl+Cmd+F fullscreen toggle cleanly without an AppKit beep.
    if (event.keyCode == 0x03 && hasCtrl && hasCmd && !hasOpt && !hasShift) {
        if (!event.isARepeat) {
            [self keyDown:event];
        }
        return YES;
    }
    // Forward Cmd+<key> shortcuts directly to the remote host when the player view is active.
    // Without this, AppKit checks mainMenu or beeps and drops the event before keyDown:.
    if (hasCmd && self.owner && self.window.isKeyWindow &&
        self.window.firstResponder == self) {
        BOOL isLocalAppChord = (!hasCtrl && !hasOpt && !hasShift) &&
            (event.keyCode == 0x0C /* Q */ || event.keyCode == 0x04 /* H */ || event.keyCode == 0x2E /* M */);
        BOOL captureActive = (self.owner->capture_system_keys_mode == 2) ||
            (self.owner->capture_system_keys_mode == 1 && self.owner->fullscreen);
        if (isLocalAppChord && (!captureActive || self.owner->view_only)) {
            // PiuLinkStream has no application menu to handle these equivalents.
            if (!event.isARepeat) {
                switch (event.keyCode) {
                    case 0x0C: [self.window performClose:nil]; break;
                    case 0x04: [NSApp hide:nil]; break;
                    case 0x2E: [self.window miniaturize:nil]; break;
                }
            }
            return YES;
        }
        if (!self.owner->view_only) {
            [self keyDown:event];
            return YES;
        }
    }
    return [super performKeyEquivalent:event];
}

- (void)keyDown:(NSEvent *)event {
    if (self.owner) {
        self.owner->ungrab_chord_tainted = true;
    }
    if (self.hasMarkedText && [self.inputContext handleEvent:event]) {
        return;
    }
    NSEventModifierFlags flags = event.modifierFlags & NSEventModifierFlagDeviceIndependentFlagsMask;
    BOOL hasCtrl = (flags & NSEventModifierFlagControl) != 0;
    BOOL hasCmd = (flags & NSEventModifierFlagCommand) != 0;
    BOOL hasOpt = (flags & NSEventModifierFlagOption) != 0;
    BOOL hasShift = (flags & NSEventModifierFlagShift) != 0;
    BOOL isFullscreenChord = event.keyCode == 0x03 &&
        ((hasCtrl && hasCmd && !hasOpt && !hasShift) ||
         (hasCtrl && hasOpt && hasShift && !hasCmd));
    if (isFullscreenChord && event.isARepeat) {
        return;
    }
    PLWindowEvent ev = {
        PL_EV_KEY,
        (int32_t)event.keyCode,
        1,
        pl_modifiers_from_flags(event.modifierFlags),
        event.isARepeat ? 1 : 0
    };
    pl_push_event(self.owner, ev);
}

- (void)keyUp:(NSEvent *)event {
    PLWindowEvent ev = {
        PL_EV_KEY,
        (int32_t)event.keyCode,
        0,
        pl_modifiers_from_flags(event.modifierFlags),
        0
    };
    pl_push_event(self.owner, ev);
}

#pragma mark - NSTextInputClient (macOS Dictation / Voice IME)

- (void)insertText:(id)string replacementRange:(NSRange)replacementRange {
    (void)replacementRange;
    self.markedTextBuf = nil;
    NSString *str = nil;
    if ([string isKindOfClass:[NSAttributedString class]]) {
        str = [(NSAttributedString *)string string];
    } else if ([string isKindOfClass:[NSString class]]) {
        str = (NSString *)string;
    }
    if (str.length > 0 && self.owner) {
        NSData *utf8 = [str dataUsingEncoding:NSUTF8StringEncoding];
        if (utf8.length > 0) {
            pl_push_text(self.owner, (const char *)utf8.bytes, (int32_t)utf8.length);
        }
    }
}

- (void)setMarkedText:(id)string selectedRange:(NSRange)selectedRange replacementRange:(NSRange)replacementRange {
    (void)selectedRange;
    (void)replacementRange;
    NSString *str = nil;
    if ([string isKindOfClass:[NSAttributedString class]]) {
        str = [(NSAttributedString *)string string];
    } else if ([string isKindOfClass:[NSString class]]) {
        str = (NSString *)string;
    }
    self.markedTextBuf = (str.length > 0) ? [str copy] : nil;
}

- (void)unmarkText {
    self.markedTextBuf = nil;
}

- (NSRange)selectedRange {
    return NSMakeRange(NSNotFound, 0);
}

- (NSRange)markedRange {
    return self.markedTextBuf.length > 0
        ? NSMakeRange(0, self.markedTextBuf.length)
        : NSMakeRange(NSNotFound, 0);
}

- (BOOL)hasMarkedText {
    return self.markedTextBuf.length > 0;
}

- (nullable NSAttributedString *)attributedSubstringForProposedRange:(NSRange)range
                                                         actualRange:(nullable NSRangePointer)actualRange {
    (void)range;
    if (actualRange) {
        *actualRange = NSMakeRange(NSNotFound, 0);
    }
    return nil;
}

- (NSArray<NSAttributedStringKey> *)validAttributesForMarkedText {
    return @[];
}

- (NSRect)firstRectForCharacterRange:(NSRange)range actualRange:(nullable NSRangePointer)actualRange {
    (void)range;
    if (actualRange) {
        *actualRange = NSMakeRange(0, 0);
    }
    if (self.window) {
        NSRect b = self.bounds;
        NSRect local = NSMakeRect(NSMidX(b), NSMinY(b) + 48.0, 1.0, 20.0);
        NSRect winRect = [self convertRect:local toView:nil];
        return [self.window convertRectToScreen:winRect];
    }
    return NSZeroRect;
}

- (NSUInteger)characterIndexForPoint:(NSPoint)point {
    (void)point;
    return NSNotFound;
}

- (void)doCommandBySelector:(SEL)selector {
    (void)selector;
}

static void pl_release_mouse_capture(PLWindowHandle *h, bool openToolbar);

- (void)flagsChanged:(NSEvent *)event {
    if (!self.owner) return;
    NSEventModifierFlags flags = event.modifierFlags;
    uint32_t cur = (uint32_t)(flags & NSEventModifierFlagDeviceIndependentFlagsMask);
    uint32_t prev = self.owner->last_flags;
    self.owner->last_flags = cur;

    // Standard macOS ungrab chord: tap Ctrl+Option (⌃⌥) without pressing other keys
    // to release captured/native mouse and pop open the top control bar.
    if (self.mouseCaptured) {
        BOOL hasCtrl = (flags & NSEventModifierFlagControl) != 0;
        BOOL hasOpt = (flags & NSEventModifierFlagOption) != 0;
        BOOL hasOther = (flags & (NSEventModifierFlagShift | NSEventModifierFlagCommand)) != 0;
        if (hasCtrl && hasOpt && !hasOther) {
            if (!self.owner->ungrab_chord_armed) {
                self.owner->ungrab_chord_armed = true;
                self.owner->ungrab_chord_tainted = false;
            }
        } else if (self.owner->ungrab_chord_armed) {
            if (hasOther) {
                self.owner->ungrab_chord_tainted = true;
            }
            if (!hasCtrl && !hasOpt) {
                bool shouldUngrab = !self.owner->ungrab_chord_tainted;
                self.owner->ungrab_chord_armed = false;
                self.owner->ungrab_chord_tainted = false;
                if (shouldUngrab) {
                    if (self.owner->auto_mouse_captured) {
                        self.owner->auto_capture_escaped = true;
                    }
                    pl_release_mouse_capture(self.owner, true);
                }
            }
        }
    } else {
        self.owner->ungrab_chord_armed = false;
        self.owner->ungrab_chord_tainted = false;
    }

    // Caps Lock (kVK_CapsLock = 57) on macOS emits a single flagsChanged on state flip
    // (never a separate release event), and short taps may switch macOS input source without
    // toggling NSEventModifierFlagCapsLock. Emit a full press+release tap only on actual flips.
    if (event.keyCode == 57) {
        BOOL prevCaps = (prev & NSEventModifierFlagCapsLock) != 0;
        BOOL curCaps = (cur & NSEventModifierFlagCapsLock) != 0;
        if (curCaps != prevCaps) {
            int32_t mods = pl_modifiers_from_flags(flags);
            PLWindowEvent downEv = { PL_EV_KEY, 57, 1, mods, 0 };
            PLWindowEvent upEv = { PL_EV_KEY, 57, 0, mods, 0 };
            pl_push_event(self.owner, downEv);
            pl_push_event(self.owner, upEv);
        }
        return;
    }

    int32_t down = pl_modifier_down_from_event(event.keyCode, flags, cur, prev);
    int modSlot = pl_mod_slot_for_keycode(event.keyCode);
    if (modSlot >= 0) {
        if (down) {
            self.owner->active_mod_mask |= (uint16_t)(1u << modSlot);
        } else {
            self.owner->active_mod_mask &= (uint16_t)~(1u << modSlot);
        }
    }
    if ((flags & NSEventModifierFlagShift) == 0) self.owner->active_mod_mask &= (uint16_t)~0x03u;
    if ((flags & NSEventModifierFlagControl) == 0) self.owner->active_mod_mask &= (uint16_t)~0x0Cu;
    if ((flags & NSEventModifierFlagOption) == 0) self.owner->active_mod_mask &= (uint16_t)~0x30u;
    if ((flags & NSEventModifierFlagCommand) == 0) self.owner->active_mod_mask &= (uint16_t)~0xC0u;
    PLWindowEvent ev = {
        PL_EV_KEY,
        (int32_t)event.keyCode,
        down,
        pl_modifiers_from_flags(flags),
        0
    };
    pl_push_event(self.owner, ev);
}

static NSCursor *pl_cursor_for_shape(int32_t shape) {
    switch (shape) {
        case 1: return [NSCursor IBeamCursor];
        case 2: return [NSCursor pointingHandCursor];
        case 3: return [NSCursor resizeUpDownCursor];
        case 4: return [NSCursor resizeLeftRightCursor];
        case 7: return [NSCursor openHandCursor];
        case 10: return [NSCursor crosshairCursor];
        case 11: return [NSCursor operationNotAllowedCursor];
        default: return [NSCursor arrowCursor];
    }
}

static NSCursor *pl_window_cursor(PLWindowHandle *h) {
    if (!h || !h->view) return NSCursor.arrowCursor;
    if (h->view.styledCursor) return h->view.styledCursor;
    NSCursor *base = pl_cursor_for_shape(h->cursor_shape);
    if (h->local_cursor && h->cursor_scale == 100) return base;
    CGFloat factor = h->cursor_scale / 100.0;
    NSImage *image = h->local_cursor ? [base.image copy] : [[NSImage alloc] initWithSize:NSMakeSize(1, 1)];
    NSPoint hotSpot = NSZeroPoint;
    if (h->local_cursor) {
        image.size = NSMakeSize(MAX(1, base.image.size.width * factor), MAX(1, base.image.size.height * factor));
        hotSpot = NSMakePoint(base.hotSpot.x * factor, base.hotSpot.y * factor);
    } else {
        // Transparent cursor is scoped to this view. Avoid unbalanced global hide/unhide.
        [image lockFocus];
        NSRectFillUsingOperation(NSMakeRect(0, 0, 1, 1), NSCompositingOperationClear);
        [image unlockFocus];
    }
    h->view.styledCursor = [[NSCursor alloc] initWithImage:image hotSpot:hotSpot];
    return h->view.styledCursor;
}

- (NSRect)videoContentRectForWidth:(int32_t)raw_vw height:(int32_t)raw_vh {
    NSRect b = self.bounds;
    double bw = b.size.width > 1.0 ? b.size.width : 1.0;
    double bh = b.size.height > 1.0 ? b.size.height : 1.0;
    double vw = raw_vw > 0 ? (double)raw_vw : bw;
    double vh = raw_vh > 0 ? (double)raw_vh : bh;
    double zoom = pl_window_zoom_scale(self.owner);
    double scale = fmin(bw / vw, bh / vh) * zoom;
    double rw = vw * scale;
    double rh = vh * scale;
    if (rw < 1.0) rw = 1.0;
    if (rh < 1.0) rh = 1.0;
    double rx = (bw - rw) * 0.5;
    double ry = (bh - rh) * 0.5;
    return NSMakeRect(rx, ry, rw, rh);
}

- (NSRect)videoContentRect {
    int32_t raw_vw = 0;
    int32_t raw_vh = 0;
    pl_load_video_dims(self.owner, &raw_vw, &raw_vh);
    return [self videoContentRectForWidth:raw_vw height:raw_vh];
}

- (void)emitMouseMove:(NSEvent *)event {
    if (!self.owner) return;
    if (self.mouseCaptured) {
        self.relAccumX += event.deltaX;
        self.relAccumY += event.deltaY;
        int32_t dx = (int32_t)trunc(self.relAccumX);
        int32_t dy = (int32_t)trunc(self.relAccumY);
        self.relAccumX -= (double)dx;
        self.relAccumY -= (double)dy;
        if (dx != 0 || dy != 0) {
            PLWindowEvent ev = { PL_EV_MOUSE_REL, dx, dy, 0, 0 };
            pl_push_event(self.owner, ev);
        }
    } else {
        NSPoint loc = [self convertPoint:event.locationInWindow fromView:nil];
        if (self.barController) {
            [self.barController updateForMousePoint:loc inBounds:self.bounds];
            if ((self.barController.barView &&
                 NSPointInRect(loc, self.barController.barView.frame)) ||
                (self.barController.showingGuide && self.barController.guideView &&
                 NSPointInRect(loc, self.barController.guideView.frame))) {
                [[NSCursor arrowCursor] set];
                return;
            }
        }
        [pl_window_cursor(self.owner) set];
        int32_t loaded_vw = 0;
        int32_t loaded_vh = 0;
        pl_load_video_dims(self.owner, &loaded_vw, &loaded_vh);
        NSRect vr = [self videoContentRectForWidth:loaded_vw height:loaded_vh];
        double nx = (loc.x - vr.origin.x) / vr.size.width;
        double ny = 1.0 - ((loc.y - vr.origin.y) / vr.size.height);
        if (nx < 0.0) nx = 0.0;
        if (nx > 1.0) nx = 1.0;
        if (ny < 0.0) ny = 0.0;
        if (ny > 1.0) ny = 1.0;
        int32_t ref_w = loaded_vw > 0 ? loaded_vw : (int32_t)vr.size.width;
        int32_t ref_h = loaded_vh > 0 ? loaded_vh : (int32_t)vr.size.height;
        int32_t x = (int32_t)llround(nx * (double)(ref_w - 1));
        int32_t y = (int32_t)llround(ny * (double)(ref_h - 1));
        PLWindowEvent ev = { PL_EV_MOUSE_ABS, x, y, ref_w, ref_h };
        pl_push_event(self.owner, ev);
    }
}

- (void)mouseMoved:(NSEvent *)event { [self emitMouseMove:event]; }
- (void)mouseDragged:(NSEvent *)event { [self emitMouseMove:event]; }
- (void)rightMouseDragged:(NSEvent *)event { [self emitMouseMove:event]; }
- (void)otherMouseDragged:(NSEvent *)event { [self emitMouseMove:event]; }

- (BOOL)isEventInToolbar:(NSEvent *)event {
    if (self.mouseCaptured || !self.barController) return NO;
    NSPoint loc = [self convertPoint:event.locationInWindow fromView:nil];
    if (self.barController.barView && NSPointInRect(loc, self.barController.barView.frame)) {
        return YES;
    }
    return self.barController.showingGuide &&
           self.barController.guideView &&
           NSPointInRect(loc, self.barController.guideView.frame);
}

static void pl_sync_auto_mouse_capture(PLWindowHandle *h);

- (void)mouseDown:(NSEvent *)event {
    if ([self isEventInToolbar:event]) return;
    if (self.owner) {
        self.owner->ungrab_chord_tainted = true;
        if (self.owner->auto_capture_escaped ||
            (!self.owner->mouse_captured && self.owner->cursor_shape == 14)) {
            self.owner->auto_capture_escaped = false;
            pl_sync_auto_mouse_capture(self.owner);
        }
    }
    if (!self.mouseCaptured) {
        [self emitMouseMove:event];
    }
    PLWindowEvent ev = { PL_EV_MOUSE_BUTTON, 1, 1, 0, 0 };
    pl_push_event(self.owner, ev);
}
- (void)mouseUp:(NSEvent *)event {
    if ([self isEventInToolbar:event]) return;
    PLWindowEvent ev = { PL_EV_MOUSE_BUTTON, 1, 0, 0, 0 };
    pl_push_event(self.owner, ev);
}
- (void)rightMouseDown:(NSEvent *)event {
    if ([self isEventInToolbar:event]) return;
    if (self.owner && (self.owner->auto_capture_escaped ||
            (!self.owner->mouse_captured && self.owner->cursor_shape == 14))) {
        self.owner->auto_capture_escaped = false;
        pl_sync_auto_mouse_capture(self.owner);
    }
    if (!self.mouseCaptured) {
        [self emitMouseMove:event];
    }
    PLWindowEvent ev = { PL_EV_MOUSE_BUTTON, 3, 1, 0, 0 };
    pl_push_event(self.owner, ev);
}
- (void)rightMouseUp:(NSEvent *)event {
    if ([self isEventInToolbar:event]) return;
    PLWindowEvent ev = { PL_EV_MOUSE_BUTTON, 3, 0, 0, 0 };
    pl_push_event(self.owner, ev);
}
- (void)otherMouseDown:(NSEvent *)event {
    if ([self isEventInToolbar:event]) return;
    if (!self.mouseCaptured) {
        [self emitMouseMove:event];
    }
    int32_t btn = (event.buttonNumber == 2) ? 2 : (event.buttonNumber == 3 ? 4 : 5);
    PLWindowEvent ev = { PL_EV_MOUSE_BUTTON, btn, 1, 0, 0 };
    pl_push_event(self.owner, ev);
}
- (void)otherMouseUp:(NSEvent *)event {
    if ([self isEventInToolbar:event]) return;
    int32_t btn = (event.buttonNumber == 2) ? 2 : (event.buttonNumber == 3 ? 4 : 5);
    PLWindowEvent ev = { PL_EV_MOUSE_BUTTON, btn, 0, 0, 0 };
    pl_push_event(self.owner, ev);
}

- (void)scrollWheel:(NSEvent *)event {
    if ([self isEventInToolbar:event]) return;
    double mult = event.hasPreciseScrollingDeltas ? 4.0 : 120.0;
    self.scrollAccumY += event.scrollingDeltaY * mult;
    self.scrollAccumX += -event.scrollingDeltaX * mult;
    int32_t dy = (int32_t)trunc(self.scrollAccumY);
    int32_t dx = (int32_t)trunc(self.scrollAccumX);
    self.scrollAccumY -= (double)dy;
    self.scrollAccumX -= (double)dx;
    if (dy != 0 || dx != 0) {
        PLWindowEvent ev = { PL_EV_SCROLL, dx, dy, 0, 0 };
        pl_push_event(self.owner, ev);
    }
}

- (void)dealloc {
    if (_displayedPixelBuffer) {
        CVPixelBufferRelease(_displayedPixelBuffer);
        _displayedPixelBuffer = NULL;
    }
}
@end

PLWindowHandle *pl_window_create(const char *title_utf8, int32_t width, int32_t height, bool fullscreen, bool desktop_mouse, bool keep_awake) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
        NSImage *appIcon = pl_load_app_icon();
        if (appIcon) {
            [NSApp setApplicationIconImage:pl_make_smooth_icon(appIcon, 256.0, 46.0, 24.0)];
        }
        [NSApp finishLaunching];

        PLWindowHandle *h = (PLWindowHandle *)calloc(1, sizeof(PLWindowHandle));
        if (!h) return NULL;
        pthread_mutex_init(&h->lock, NULL);
        h->width = width > 0 ? width : 1280;
        h->height = height > 0 ? height : 720;
        atomic_init(&h->video_dims, pl_pack_video_dims(h->width, h->height));
        atomic_init(&h->zoom_percent, 100);
        h->last_flags = (uint32_t)([NSEvent modifierFlags] & NSEventModifierFlagCapsLock);
        h->cursor_shape = 0;
        h->cursor_scale = 100;
        h->local_cursor = true;
        atomic_init(&h->mic_state, 0);
        atomic_init(&h->mic_available, true);
        h->desktop_mouse_mode = desktop_mouse;
        h->mouse_captured = !desktop_mouse;
        h->auto_mouse_captured = false;
        h->auto_capture_escaped = false;
        h->fullscreen = fullscreen;

        NSRect frame = NSMakeRect(0, 0, h->width, h->height);
        NSWindowStyleMask style = NSWindowStyleMaskTitled | NSWindowStyleMaskClosable |
                                  NSWindowStyleMaskMiniaturizable | NSWindowStyleMaskResizable;
        NSWindow *win = [[NSWindow alloc] initWithContentRect:frame
                                                    styleMask:style
                                                      backing:NSBackingStoreBuffered
                                                        defer:NO];
        // Under ARC, NSWindow defaults to releasedWhenClosed=YES which causes
        // [window close] + strong-ref nil to double-release inside autoreleasePoolPop.
        [win setReleasedWhenClosed:NO];
        NSString *title = title_utf8 ? ([NSString stringWithUTF8String:title_utf8] ?: @"PiuLink") : @"PiuLink";
        [win setTitle:title];
        [win setAcceptsMouseMovedEvents:YES];
        [win setBackgroundColor:[NSColor blackColor]];
        [win center];

        PLPlayerView *view = [[PLPlayerView alloc] initWithFrame:frame];
        view.owner = h;
        view.mouseCaptured = h->mouse_captured;
        [view setWantsLayer:YES];
        view.layer.backgroundColor = CGColorGetConstantColor(kCGColorBlack);
        view.layer.masksToBounds = YES;

        CALayer *videoLayer = [CALayer layer];
        videoLayer.contentsGravity = kCAGravityResize;
        videoLayer.contentsScale = win.backingScaleFactor > 0 ? win.backingScaleFactor : 2.0;
        videoLayer.magnificationFilter = kCAFilterLinear;
        videoLayer.minificationFilter = kCAFilterTrilinear;
        videoLayer.frame = [view videoContentRect];
        [view.layer addSublayer:videoLayer];
        view.videoLayer = videoLayer;

        CALayer *hudContainer = [CALayer layer];
        hudContainer.backgroundColor = [[NSColor colorWithRed:0.06 green:0.07 blue:0.09 alpha:0.74] CGColor];
        hudContainer.borderColor = [[NSColor colorWithWhite:1.0 alpha:0.15] CGColor];
        hudContainer.borderWidth = 1.0;
        hudContainer.cornerRadius = 10.0;
        hudContainer.hidden = YES;

        CATextLayer *hud = [CATextLayer layer];
        NSFont *hudFont = [NSFont monospacedDigitSystemFontOfSize:11.0 weight:NSFontWeightMedium];
        hud.font = (__bridge CFTypeRef)hudFont;
        hud.fontSize = 11.0;
        hud.foregroundColor = [[NSColor colorWithWhite:0.96 alpha:1.0] CGColor];
        hud.wrapped = NO;
        hud.contentsScale = win.backingScaleFactor > 0 ? win.backingScaleFactor : 2.0;
        [hudContainer addSublayer:hud];
        [view.layer addSublayer:hudContainer];
        view.hudContainer = hudContainer;
        view.hudLayer = hud;
        pl_layout_hud(view);

        PLStreamBarController *barCtrl = [[PLStreamBarController alloc] initWithOwner:h icon:appIcon];
        view.barController = barCtrl;
        [view addSubview:barCtrl.barView];
        [view addSubview:barCtrl.guideView];
        [barCtrl layoutInBounds:view.bounds];

        PLWindowDelegate *del = [[PLWindowDelegate alloc] init];
        del.owner = h;
        [[NSNotificationCenter defaultCenter] addObserver:del
                                                 selector:@selector(appDidBecomeActive:)
                                                     name:NSApplicationDidBecomeActiveNotification
                                                   object:nil];
        [[NSNotificationCenter defaultCenter] addObserver:del
                                                 selector:@selector(windowDidResignKey:)
                                                     name:NSApplicationDidResignActiveNotification
                                                   object:nil];
        [win setDelegate:del];
        [win setContentView:view];
        [win makeFirstResponder:view];
        [win makeKeyAndOrderFront:nil];
        [barCtrl layoutInBounds:view.bounds];
        [NSApp activateIgnoringOtherApps:YES];

        if (fullscreen) {
            [win toggleFullScreen:nil];
        }
        if (h->syskey_tap_src) {
            CFRunLoopRemoveSource(CFRunLoopGetMain(), h->syskey_tap_src, kCFRunLoopCommonModes);
            CFRelease(h->syskey_tap_src);
            h->syskey_tap_src = NULL;
        }
        if (h->syskey_tap) {
            CGEventTapEnable(h->syskey_tap, false);
            CFMachPortInvalidate(h->syskey_tap);
            CFRelease(h->syskey_tap);
            h->syskey_tap = NULL;
        }
        if (h->mouse_captured) {
            CGAssociateMouseAndMouseCursorPosition(false);
            [NSCursor hide];
            [barCtrl showCaptureHint:@"已锁定鼠标 · 轻按 ⌃⌥ 释放并打开设置" duration:3.2];
        } else if (!fullscreen) {
            [barCtrl showEntryGuide:NO duration:6.0];
        }
        if (keep_awake) {
            IOReturn rc = IOPMAssertionCreateWithName(
                kIOPMAssertionTypePreventUserIdleDisplaySleep,
                kIOPMAssertionLevelOn,
                CFSTR("PiuLink active streaming session"),
                &h->sleep_assertion);
            h->has_sleep_assertion = (rc == kIOReturnSuccess);
        }

        h->window = win;
        h->view = view;
        h->delegate = del;
        return h;
    }
}

int32_t pl_window_poll_events(PLWindowHandle *h, PLWindowEvent *out_buf, int32_t max_count) {
    if (!h || !out_buf || max_count <= 0) return 0;
    @autoreleasepool {
        NSEvent *ev = nil;
        while ((ev = [NSApp nextEventMatchingMask:NSEventMaskAny
                                        untilDate:[NSDate distantPast]
                                           inMode:NSDefaultRunLoopMode
                                          dequeue:YES]) != nil) {
            // AppKit drops key-up while Command is down. Deliver it once to the
            // focused player only. Reserved keys consumed by our tap never reach this queue.
            if (ev.type == NSEventTypeKeyUp && (ev.modifierFlags & NSEventModifierFlagCommand)
                && h->window.isKeyWindow && h->view && h->window.firstResponder == h->view
                && (!ev.window || ev.window == h->window)) {
                [h->view keyUp:ev];
            } else {
                [NSApp sendEvent:ev];
            }
        }
        [NSApp updateWindows];
        if (h->window && h->view && h->view.barController && !h->mouse_captured) {
            NSPoint screenPt = [NSEvent mouseLocation];
            NSPoint winPt = [h->window convertPointFromScreen:screenPt];
            NSPoint viewPt = [h->view convertPoint:winPt fromView:nil];
            [h->view.barController updateForMousePoint:viewPt inBounds:h->view.bounds];
        }
    }

    int32_t count = 0;
    pthread_mutex_lock(&h->lock);
    while (count < max_count && h->ev_head != h->ev_tail) {
        out_buf[count++] = h->events[h->ev_head];
        h->ev_head = (h->ev_head + 1) % PL_EVENT_CAP;
    }
    pthread_mutex_unlock(&h->lock);
    return count;
}

int32_t pl_window_poll_text(PLWindowHandle *h, char *buf, int32_t cap) {
    if (!h || !buf || cap <= 0) return 0;
    int32_t len = 0;
    pthread_mutex_lock(&h->lock);
    if (h->text_head != h->text_tail) {
        int32_t item_len = h->text_lens[h->text_head];
        len = item_len < cap ? item_len : cap;
        if (len > 0) {
            memcpy(buf, h->text_queue[h->text_head], (size_t)len);
        }
        h->text_head = (h->text_head + 1) % PL_TEXT_QUEUE_CAP;
    }
    pthread_mutex_unlock(&h->lock);
    return len;
}

static pthread_mutex_t g_vt_window_mu = PTHREAD_MUTEX_INITIALIZER;
typedef struct PLVtDecoder PLVtDecoder;
static void pl_vt_detach_window_locked(PLWindowHandle *h);

void pl_window_present_pixelbuffer(PLWindowHandle *h, CVPixelBufferRef pb) {
    if (!h || !h->view || !pb) return;
    // CVID-5: Coalesce pending main-queue presentations so main-thread stalls
    // keep only the newest frame instead of exhausting the CVPixelBuffer pool.
    CVPixelBufferRetain(pb);
    CVPixelBufferRef prev = atomic_exchange_explicit(&h->pending_pb, pb, memory_order_acq_rel);
    if (prev) {
        CVPixelBufferRelease(prev);
    }
    if (atomic_exchange_explicit(&h->present_pending, true, memory_order_acq_rel)) {
        return;
    }
    PLPlayerView *view = h->view;
    _Atomic bool *pending_flag = &h->present_pending;
    _Atomic(CVPixelBufferRef) *pending_slot = &h->pending_pb;
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool {
            // Drain the coalesced slot safely via local pointers captured before destroy
            pthread_mutex_lock(&g_vt_window_mu);
            PLWindowHandle *owner = view.owner;
            if (!owner) {
                pthread_mutex_unlock(&g_vt_window_mu);
                return;
            }
            CVPixelBufferRef latest = atomic_exchange_explicit(pending_slot, NULL, memory_order_acq_rel);
            atomic_store_explicit(pending_flag, false, memory_order_release);
            IOSurfaceRef surface = latest ? CVPixelBufferGetIOSurface(latest) : NULL;
            int32_t pw = 0;
            int32_t ph = 0;
            if (surface) {
                pw = (int32_t)CVPixelBufferGetWidth(latest);
                ph = (int32_t)CVPixelBufferGetHeight(latest);
                if (pw > 0 && ph > 0) {
                    atomic_store_explicit(&owner->video_dims, pl_pack_video_dims(pw, ph), memory_order_release);
                }
            }
            pthread_mutex_unlock(&g_vt_window_mu);
            if (latest) {
                if (surface) {
                    OSType pixFmt = CVPixelBufferGetPixelFormatType(latest);
                    BOOL wantsEdr = (pixFmt != kCVPixelFormatType_32BGRA);
                    [CATransaction begin];
                    [CATransaction setDisableActions:YES];
                    CALayer *targetLayer = view.videoLayer ?: view.layer;
                    if (view.videoLayer) {
                        view.videoLayer.frame = (pw > 0 && ph > 0)
                            ? [view videoContentRectForWidth:pw height:ph]
                            : [view videoContentRect];
                    }
                    if ([targetLayer respondsToSelector:@selector(setWantsExtendedDynamicRangeContent:)]) {
                        [(id)targetLayer setValue:@(wantsEdr) forKey:@"wantsExtendedDynamicRangeContent"];
                    }
                    targetLayer.contents = (__bridge id)surface;
                    [CATransaction commit];
                    CVPixelBufferRef prevDisplayed = view.displayedPixelBuffer;
                    view.displayedPixelBuffer = latest;
                    if (prevDisplayed) {
                        CVPixelBufferRelease(prevDisplayed);
                    }
                } else {
                    CVPixelBufferRelease(latest);
                }
            }
        }
    });
}

void pl_window_set_hud(PLWindowHandle *h, const char *text_utf8) {
    if (!h || !h->view || !h->view.hudLayer || !h->view.hudContainer) return;
    NSString *str = text_utf8 ? [NSString stringWithUTF8String:text_utf8] : nil;
    CALayer *container = h->view.hudContainer;
    CATextLayer *hud = h->view.hudLayer;
    dispatch_async(dispatch_get_main_queue(), ^{
        [CATransaction begin];
        [CATransaction setDisableActions:YES];
        if (str && str.length > 0) {
            hud.string = str;
            container.hidden = NO;
        } else {
            container.hidden = YES;
        }
        [CATransaction commit];
    });
}

static void pl_sync_auto_mouse_capture(PLWindowHandle *h) {
    if (!h || !h->view || !h->window || !h->desktop_mouse_mode) return;
    if (h->cursor_shape == 14) {
        if (!h->mouse_captured && !h->view_only && !h->auto_capture_escaped &&
            [NSApp isActive] && [h->window isKeyWindow]) {
            h->mouse_captured = true;
            h->auto_mouse_captured = true;
            h->ungrab_chord_armed = false;
            h->ungrab_chord_tainted = false;
            h->view.mouseCaptured = YES;
            CGAssociateMouseAndMouseCursorPosition(false);
            [NSCursor hide];
            if (h->view.barController) {
                [h->view.barController syncLabels];
            }
        }
    } else {
        h->auto_capture_escaped = false;
        if (h->auto_mouse_captured && h->mouse_captured) {
            h->auto_mouse_captured = false;
            pl_release_mouse_capture(h, false);
        }
    }
}

void pl_window_set_cursor_style(PLWindowHandle *h, bool visible, int32_t scale) {
    if (!h || !h->view) return;
    h->local_cursor = visible;
    h->cursor_scale = MAX(1, MIN(200, scale));
    h->view.styledCursor = nil;
    if (!h->mouse_captured && h->window.isKeyWindow) [pl_window_cursor(h) set];
}

void pl_window_set_cursor_shape(PLWindowHandle *h, int32_t shape) {
    if (!h || !h->view) return;
    if (h->cursor_shape == shape) return;
    h->cursor_shape = shape;
    h->view.styledCursor = nil;
    pl_sync_auto_mouse_capture(h);
    if (!h->mouse_captured) {
        [pl_window_cursor(h) set];
    }
}

bool pl_window_is_mouse_captured(PLWindowHandle *h) {
    return h ? h->mouse_captured : false;
}

bool pl_window_is_desktop_mouse_mode(PLWindowHandle *h) {
    return h ? h->desktop_mouse_mode : true;
}

bool pl_window_is_focused(PLWindowHandle *h) {
    if (!h || !h->window) return false;
    return h->window.isKeyWindow || h->window.isMainWindow;
}

void pl_window_set_fullscreen(PLWindowHandle *h, bool value) {
    if (!h || !h->window) return;
    if (((h->window.styleMask & NSWindowStyleMaskFullScreen) != 0) != value) {
        [h->window toggleFullScreen:nil];
    }
}

void pl_window_set_compact(PLWindowHandle *h, bool value) {
    if (!h || !h->window || h->compact == value || h->fullscreen) return;
    h->compact = value;
    if (value) {
        h->normal_frame = h->window.frame;
        h->normal_level = h->window.level;
        NSRect area = (h->window.screen ?: NSScreen.mainScreen).visibleFrame;
        CGFloat width = MIN(480, NSWidth(area) * 0.45);
        CGFloat height = width * NSHeight(h->normal_frame) / MAX(1, NSWidth(h->normal_frame));
        NSRect frame = NSMakeRect(NSMaxX(area) - width - 16, NSMinY(area) + 16, width, height);
        h->window.level = NSFloatingWindowLevel;
        [h->window setFrame:[h->window constrainFrameRect:frame toScreen:h->window.screen] display:YES];
    } else {
        h->window.level = h->normal_level;
        [h->window setFrame:h->normal_frame display:YES];
    }
}

void pl_window_toggle_fullscreen(PLWindowHandle *h) {
    if (!h || !h->window) return;
    [h->window toggleFullScreen:nil];
}

static void pl_release_mouse_capture(PLWindowHandle *h, bool openToolbar) {
    if (!h || !h->view || !h->mouse_captured) return;
    h->mouse_captured = false;
    h->auto_mouse_captured = false;
    h->ungrab_chord_armed = false;
    h->ungrab_chord_tainted = false;
    h->view.mouseCaptured = NO;
    CGAssociateMouseAndMouseCursorPosition(true);
    [NSCursor unhide];
    [pl_window_cursor(h) set];
    if (h->view.barController) {
        [h->view.barController syncLabels];
        if (openToolbar) {
            [h->view.barController expandTemporarily:3.5];
        }
    }
}

static bool pl_should_capture_system_keys(PLWindowHandle *h) {
    if (!h || h->view_only || !h->window) return false;
    if (![h->window isKeyWindow]) return false;
    if (h->capture_system_keys_mode == 2) return true;
    if (h->capture_system_keys_mode == 1 && h->fullscreen) return true;
    return false;
}

static int32_t pl_modifiers_from_cg_flags(CGEventFlags flags) {
    int32_t mods = 0;
    if (flags & kCGEventFlagMaskShift) mods |= 0x01;
    if (flags & kCGEventFlagMaskControl) mods |= 0x02;
    if (flags & kCGEventFlagMaskAlternate) mods |= 0x04;
    if (flags & kCGEventFlagMaskCommand) mods |= 0x08;
    return mods;
}

static CGEventRef pl_syskey_tap_cb(
    CGEventTapProxy proxy,
    CGEventType type,
    CGEventRef event,
    void *refcon
) {
    (void)proxy;
    PLWindowHandle *h = (PLWindowHandle *)refcon;
    if (!h) return event;
    if (type == kCGEventTapDisabledByTimeout || type == kCGEventTapDisabledByUserInput) {
        if (h->syskey_tap && pl_should_capture_system_keys(h)) {
            CGEventTapEnable(h->syskey_tap, true);
        }
        return event;
    }
    if (type != kCGEventKeyDown && type != kCGEventKeyUp) return event;
    if (!pl_should_capture_system_keys(h)) return event;

    CGKeyCode keyCode = (CGKeyCode)CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode);
    CGEventFlags flags = CGEventGetFlags(event);
    bool hasCmd = (flags & kCGEventFlagMaskCommand) != 0;
    bool hasCtrl = (flags & kCGEventFlagMaskControl) != 0;
    bool hasOpt = (flags & kCGEventFlagMaskAlternate) != 0;
    bool hasShift = (flags & kCGEventFlagMaskShift) != 0;

    // Preserve local Ctrl+Cmd+F fullscreen toggle and Ctrl+Opt+Shift+* chords for AppKit/Rust.
    if (keyCode == 0x03 && hasCtrl && hasCmd && !hasOpt && !hasShift) {
        return event;
    }
    if (hasCtrl && hasOpt && hasShift && !hasCmd) {
        return event;
    }

    // Intercept OS-reserved chords that WindowServer/Spotlight/Dock would otherwise consume
    // before reaching the application: Cmd+Tab, Cmd+Space, Ctrl+Space, Ctrl+Arrow, Cmd+H/M/Q.
    bool isReservedSystemChord =
        (hasCmd && keyCode == 0x30 /* Tab */) ||
        ((hasCmd || hasCtrl) && keyCode == 0x31 /* Space */) ||
        (hasCtrl && !hasCmd && (keyCode >= 0x7B && keyCode <= 0x7E /* Left/Right/Down/Up */)) ||
        (hasCmd && !hasCtrl && !hasOpt && !hasShift &&
            (keyCode == 0x04 /* H */ || keyCode == 0x2E /* M */ || keyCode == 0x0C /* Q */));
    if (!isReservedSystemChord) {
        return event;
    }

    int32_t down = (type == kCGEventKeyDown) ? 1 : 0;
    int32_t repeat = CGEventGetIntegerValueField(event, kCGKeyboardEventAutorepeat) ? 1 : 0;
    PLWindowEvent ev = {
        PL_EV_KEY,
        (int32_t)keyCode,
        down,
        pl_modifiers_from_cg_flags(flags),
        repeat
    };
    pl_push_event(h, ev);
    return NULL;
}

static void pl_sync_system_keys_tap(PLWindowHandle *h) {
    if (!h) return;
    bool want = pl_should_capture_system_keys(h);
    if (want && !h->syskey_tap) {
        CGEventMask mask = CGEventMaskBit(kCGEventKeyDown) | CGEventMaskBit(kCGEventKeyUp);
        CFMachPortRef tap = CGEventTapCreate(
            kCGSessionEventTap,
            kCGHeadInsertEventTap,
            kCGEventTapOptionDefault,
            mask,
            pl_syskey_tap_cb,
            h
        );
        if (tap) {
            CFRunLoopSourceRef src = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, tap, 0);
            if (src) {
                CFRunLoopAddSource(CFRunLoopGetMain(), src, kCFRunLoopCommonModes);
                h->syskey_tap = tap;
                h->syskey_tap_src = src;
                CGEventTapEnable(tap, true);
            } else {
                CFRelease(tap);
            }
        }
    } else if (h->syskey_tap) {
        CGEventTapEnable(h->syskey_tap, want);
    }
}

void pl_window_set_capture_system_keys(PLWindowHandle *h, int32_t mode) {
    if (!h) return;
    if (mode < 0 || mode > 2) mode = 0;
    h->capture_system_keys_mode = mode;
    dispatch_async(dispatch_get_main_queue(), ^{
        pl_sync_system_keys_tap(h);
    });
}

void pl_window_set_view_only(PLWindowHandle *h, bool view_only) {
    if (!h) return;
    h->view_only = view_only;
    if (view_only) {
        pl_release_mouse_capture(h, false);
    } else {
        pl_sync_auto_mouse_capture(h);
    }
    dispatch_async(dispatch_get_main_queue(), ^{
        pl_sync_system_keys_tap(h);
    });
    if (h->view && h->view.barController) {
        PLStreamBarController *bar = h->view.barController;
        dispatch_async(dispatch_get_main_queue(), ^{
            [bar syncLabels];
        });
    }
}

void pl_window_set_mic_state(PLWindowHandle *h, int32_t state, bool available) {
    if (!h) return;
    atomic_store_explicit(&h->mic_state, state, memory_order_release);
    atomic_store_explicit(&h->mic_available, available, memory_order_release);
    if (h->view && h->view.barController) {
        PLStreamBarController *bar = h->view.barController;
        if ([NSThread isMainThread]) {
            [bar syncLabels];
        } else {
            dispatch_async(dispatch_get_main_queue(), ^{
                [bar syncLabels];
            });
        }
    }
}

void pl_window_set_zoom_percent(PLWindowHandle *h, int32_t percent) {
    if (!h) return;
    if (percent != 100 && percent != 125 && percent != 150 && percent != 200) {
        percent = 100;
    }
    atomic_store_explicit(&h->zoom_percent, percent, memory_order_release);
    if (h->view) {
        PLPlayerView *view = h->view;
        dispatch_block_t apply = ^{
            if (!view.owner) return;
            [view layoutVideoLayer];
            if (view.barController) {
                [view.barController syncLabels];
            }
        };
        if ([NSThread isMainThread]) {
            apply();
        } else {
            dispatch_async(dispatch_get_main_queue(), apply);
        }
    }
}

void pl_window_show_toast(PLWindowHandle *h, const char *text_utf8, double duration_secs) {
    if (!h || !text_utf8 || !h->view || !h->view.barController) return;
    @autoreleasepool {
        NSString *msg = [NSString stringWithUTF8String:text_utf8];
        if (msg) {
            PLStreamBarController *bar = h->view.barController;
            NSTimeInterval dur = duration_secs > 0.2 ? duration_secs : 2.2;
            dispatch_async(dispatch_get_main_queue(), ^{
                [bar showToast:msg duration:dur];
            });
        }
    }
}

void pl_window_set_status(PLWindowHandle *h, const char *text_utf8) {
    if (!h || !h->view || !h->view.barController) return;
    NSString *str = (text_utf8 ? [NSString stringWithUTF8String:text_utf8] : nil) ?: @"";
    PLStreamBarController *bar = h->view.barController;
    dispatch_async(dispatch_get_main_queue(), ^{
        [bar setStatusText:str];
    });
}

void pl_window_set_displays(PLWindowHandle *h, const PLRawDisplayTab *tabs, int32_t count, int32_t pending_index) {
    if (!h || !h->view || !h->view.barController) return;
    @autoreleasepool {
        NSMutableArray<PLDisplayTabModel *> *models =
            [NSMutableArray arrayWithCapacity:(count > 0 ? (NSUInteger)count : 0)];
        if (tabs && count > 0) {
            for (int32_t i = 0; i < count; i++) {
                PLDisplayTabModel *m = [[PLDisplayTabModel alloc] init];
                m.index = tabs[i].index;
                NSString *t = tabs[i].title_utf8 ? [NSString stringWithUTF8String:tabs[i].title_utf8] : nil;
                m.title = (t && t.length > 0) ? t : [NSString stringWithFormat:@"屏幕 %d", tabs[i].index + 1];
                m.isPrimary = tabs[i].is_primary ? YES : NO;
                m.isCurrent = tabs[i].is_current ? YES : NO;
                [models addObject:m];
            }
        }
        NSArray<PLDisplayTabModel *> *snapshot = [models copy];
        PLStreamBarController *bar = h->view.barController;
        if ([NSThread isMainThread]) {
            [bar setDisplayTabs:snapshot pendingIndex:pending_index];
        } else {
            dispatch_async(dispatch_get_main_queue(), ^{
                [bar setDisplayTabs:snapshot pendingIndex:pending_index];
            });
        }
    }
}

void pl_window_toggle_mouse_capture(PLWindowHandle *h) {
    if (!h || !h->view) return;
    if (h->view_only) {
        pl_release_mouse_capture(h, false);
        return;
    }
    h->auto_capture_escaped = false;
    if (h->mouse_captured) {
        h->desktop_mouse_mode = true;
        pl_release_mouse_capture(h, true);
    } else {
        h->desktop_mouse_mode = false;
        h->auto_mouse_captured = false;
        h->mouse_captured = true;
        h->ungrab_chord_armed = false;
        h->ungrab_chord_tainted = false;
        h->view.mouseCaptured = YES;
        CGAssociateMouseAndMouseCursorPosition(false);
        [NSCursor hide];
        if (h->view.barController) {
            [h->view.barController syncLabels];
            [h->view.barController showCaptureHint:@"已锁定鼠标 · 轻按 ⌃⌥ 释放并打开设置" duration:3.2];
        }
    }
}

void pl_window_destroy(PLWindowHandle *h) {
    if (!h) return;
    @autoreleasepool {
        // CVID-1: Detach all live VideoToolbox decoders from this window handle before
        // tearing down or freeing it, eliminating cross-thread UAF in pl_vt_output_cb.
        pthread_mutex_lock(&g_vt_window_mu);
        pl_vt_detach_window_locked(h);
        CVPixelBufferRef leftover = atomic_exchange_explicit(&h->pending_pb, NULL, memory_order_acq_rel);
        atomic_store_explicit(&h->present_pending, false, memory_order_release);
        if (h->view) {
            if (h->view.barController) {
                [h->view.barController invalidateTimers];
                h->view.barController.owner = NULL;
            }
            h->view.owner = NULL;
        }
        pthread_mutex_unlock(&g_vt_window_mu);
        if (h->view) {
            if (h->view.videoLayer) {
                h->view.videoLayer.contents = nil;
            }
            h->view.layer.contents = nil;
            CVPixelBufferRef displayed = h->view.displayedPixelBuffer;
            h->view.displayedPixelBuffer = NULL;
            if (displayed) {
                CVPixelBufferRelease(displayed);
            }
        }
        if (leftover) {
            CVPixelBufferRelease(leftover);
        }
        if (h->syskey_tap_src) {
            CFRunLoopRemoveSource(CFRunLoopGetMain(), h->syskey_tap_src, kCFRunLoopCommonModes);
            CFRelease(h->syskey_tap_src);
            h->syskey_tap_src = NULL;
        }
        if (h->syskey_tap) {
            CGEventTapEnable(h->syskey_tap, false);
            CFMachPortInvalidate(h->syskey_tap);
            CFRelease(h->syskey_tap);
            h->syskey_tap = NULL;
        }
        if (h->mouse_captured) {
            CGAssociateMouseAndMouseCursorPosition(true);
            [NSCursor unhide];
        }
        if (h->has_sleep_assertion) {
            IOPMAssertionRelease(h->sleep_assertion);
            h->has_sleep_assertion = false;
        }
        if (h->delegate) {
            [[NSNotificationCenter defaultCenter] removeObserver:h->delegate];
            h->delegate.owner = NULL;
        }
        if (h->window) {
            [h->window setReleasedWhenClosed:NO];
            [h->window setDelegate:nil];
            [h->window close];
            h->window = nil;
        }
        h->view = nil;
        h->delegate = nil;
        pthread_mutex_destroy(&h->lock);
        free(h);
    }
}

// -----------------------------------------------------------------------------
// GameController Polling
// -----------------------------------------------------------------------------

static int16_t pl_float_to_i16(float v) {
    if (v > 1.0f) v = 1.0f;
    if (v < -1.0f) v = -1.0f;
    return (int16_t)(v * 32767.0f);
}

static uint8_t pl_float_to_u8(float v) {
    if (v < 0.0f) v = 0.0f;
    if (v > 1.0f) v = 1.0f;
    return (uint8_t)(v * 255.0f);
}

int32_t pl_gamepads_poll(PLGamepadState *out_buf, int32_t max_count, bool swap_face_buttons) {
    if (!out_buf || max_count <= 0) return 0;
    @autoreleasepool {
        NSArray<GCController *> *controllers = [GCController controllers];
        int32_t count = 0;
        int16_t active_mask = 0;
        NSUInteger total = controllers.count;
        if (total > (NSUInteger)max_count) total = (NSUInteger)max_count;
        if (total > 4) total = 4;
        for (NSUInteger i = 0; i < total; i++) {
            if (controllers[i].extendedGamepad != nil) {
                active_mask |= (int16_t)(1 << i);
            }
        }
        for (NSUInteger i = 0; i < total; i++) {
            GCExtendedGamepad *gp = controllers[i].extendedGamepad;
            if (!gp) continue;
            int32_t flags = 0;
            if (gp.dpad.up.pressed) flags |= 0x0001;
            if (gp.dpad.down.pressed) flags |= 0x0002;
            if (gp.dpad.left.pressed) flags |= 0x0004;
            if (gp.dpad.right.pressed) flags |= 0x0008;
            if (gp.buttonMenu.pressed) flags |= 0x0010;
            if (gp.buttonOptions.pressed) flags |= 0x0020;
            if (gp.leftThumbstickButton.pressed) flags |= 0x0040;
            if (gp.rightThumbstickButton.pressed) flags |= 0x0080;
            if (gp.leftShoulder.pressed) flags |= 0x0100;
            if (gp.rightShoulder.pressed) flags |= 0x0200;
            if (gp.buttonHome.pressed) flags |= 0x0400;
            bool a = gp.buttonA.pressed;
            bool b = gp.buttonB.pressed;
            bool x = gp.buttonX.pressed;
            bool y = gp.buttonY.pressed;
            if (swap_face_buttons) {
                bool tmp = a; a = b; b = tmp;
                tmp = x; x = y; y = tmp;
            }
            if (a) flags |= 0x1000;
            if (b) flags |= 0x2000;
            if (x) flags |= 0x4000;
            if (y) flags |= 0x8000;

            PLGamepadState st;
            st.slot = (int16_t)i;
            st.active_mask = active_mask;
            st.button_flags = flags;
            st.lt = pl_float_to_u8(gp.leftTrigger.value);
            st.rt = pl_float_to_u8(gp.rightTrigger.value);
            st.lx = pl_float_to_i16(gp.leftThumbstick.xAxis.value);
            st.ly = pl_float_to_i16(gp.leftThumbstick.yAxis.value);
            st.rx = pl_float_to_i16(gp.rightThumbstick.xAxis.value);
            st.ry = pl_float_to_i16(gp.rightThumbstick.yAxis.value);
            out_buf[count++] = st;
        }
        return count;
    }
}

// -----------------------------------------------------------------------------
// GameController + CoreHaptics Rumble (Handles + Adaptive Triggers)
// -----------------------------------------------------------------------------

typedef struct PLHapticChannel {
    __weak GCController *owner;
    CHHapticEngine *engine;
    id<CHHapticPatternPlayer> player;
} PLHapticChannel;

// 4 controller slots x 4 localities: 0=leftHandle, 1=rightHandle, 2=leftTrigger, 3=rightTrigger
static PLHapticChannel g_pl_haptics[4][4];
static pthread_mutex_t g_pl_haptics_lock = PTHREAD_MUTEX_INITIALIZER;

static GCHapticsLocality pl_locality_for_channel(int ch) {
    switch (ch) {
        case 0: return GCHapticsLocalityLeftHandle;
        case 1: return GCHapticsLocalityRightHandle;
        case 2: return GCHapticsLocalityLeftTrigger;
        case 3: return GCHapticsLocalityRightTrigger;
        default: return GCHapticsLocalityDefault;
    }
}

static void pl_haptic_stop_channel(PLHapticChannel *slot_ch) {
    if (slot_ch->player) {
        NSError *err = nil;
        [slot_ch->player stopAtTime:CHHapticTimeImmediate error:&err];
        slot_ch->player = nil;
    }
}

static void pl_haptic_set_channel(GCController *ctrl, int slot, int ch, uint16_t raw_strength, float sharpness) {
    if (slot < 0 || slot >= 4 || ch < 0 || ch >= 4) return;
    PLHapticChannel *slot_ch = &g_pl_haptics[slot][ch];
    if (!ctrl || !ctrl.haptics) {
        pl_haptic_stop_channel(slot_ch);
        slot_ch->engine = nil;
        slot_ch->owner = nil;
        return;
    }
    if (slot_ch->owner != ctrl) {
        pl_haptic_stop_channel(slot_ch);
        if (slot_ch->engine) {
            [slot_ch->engine stopWithCompletionHandler:nil];
        }
        slot_ch->engine = nil;
        slot_ch->owner = ctrl;
    }
    if (raw_strength == 0) {
        pl_haptic_stop_channel(slot_ch);
        return;
    }
    if (!slot_ch->engine) {
        GCHapticsLocality loc = pl_locality_for_channel(ch);
        if (![ctrl.haptics.supportedLocalities containsObject:loc]) {
            loc = GCHapticsLocalityDefault;
        }
        CHHapticEngine *eng = [ctrl.haptics createEngineWithLocality:loc];
        if (!eng) return;
        eng.playsHapticsOnly = YES;
        NSError *start_err = nil;
        if (![eng startAndReturnError:&start_err]) {
            return;
        }
        slot_ch->engine = eng;
    }
    float intensity = (float)raw_strength / 65535.0f;
    if (intensity > 1.0f) intensity = 1.0f;
    if (intensity < 0.05f) intensity = 0.05f;

    CHHapticEventParameter *p_int = [[CHHapticEventParameter alloc]
        initWithParameterID:CHHapticEventParameterIDHapticIntensity
                      value:intensity];
    CHHapticEventParameter *p_sharp = [[CHHapticEventParameter alloc]
        initWithParameterID:CHHapticEventParameterIDHapticSharpness
                      value:sharpness];
    CHHapticEvent *ev = [[CHHapticEvent alloc]
        initWithEventType:CHHapticEventTypeHapticContinuous
               parameters:@[p_int, p_sharp]
             relativeTime:0.0
                 duration:1.5];
    NSError *err = nil;
    CHHapticPattern *pat = [[CHHapticPattern alloc] initWithEvents:@[ev] parameters:@[] error:&err];
    if (!pat || err) return;

    pl_haptic_stop_channel(slot_ch);
    id<CHHapticPatternPlayer> player = [slot_ch->engine createPlayerWithPattern:pat error:&err];
    if (!player || err) {
        // Engine may have been stopped by OS; restart once and retry.
        [slot_ch->engine startAndReturnError:nil];
        err = nil;
        player = [slot_ch->engine createPlayerWithPattern:pat error:&err];
        if (!player || err) return;
    }
    if ([player startAtTime:CHHapticTimeImmediate error:&err]) {
        slot_ch->player = player;
    }
}

void pl_gamepad_rumble(uint16_t slot, uint16_t low_freq, uint16_t high_freq) {
    if (slot >= 4) return;
    @autoreleasepool {
        NSArray<GCController *> *controllers = [GCController controllers];
        GCController *ctrl = (slot < controllers.count) ? controllers[slot] : nil;
        pthread_mutex_lock(&g_pl_haptics_lock);
        pl_haptic_set_channel(ctrl, (int)slot, 0, low_freq, 0.25f);
        pl_haptic_set_channel(ctrl, (int)slot, 1, high_freq, 0.85f);
        pthread_mutex_unlock(&g_pl_haptics_lock);
    }
}

void pl_gamepad_rumble_triggers(uint16_t slot, uint16_t left, uint16_t right) {
    if (slot >= 4) return;
    @autoreleasepool {
        NSArray<GCController *> *controllers = [GCController controllers];
        GCController *ctrl = (slot < controllers.count) ? controllers[slot] : nil;
        pthread_mutex_lock(&g_pl_haptics_lock);
        pl_haptic_set_channel(ctrl, (int)slot, 2, left, 0.55f);
        pl_haptic_set_channel(ctrl, (int)slot, 3, right, 0.55f);
        pthread_mutex_unlock(&g_pl_haptics_lock);
    }
}

// -----------------------------------------------------------------------------
// CoreAudio AudioUnit Pull-Based Low-Latency PCM Playout
// -----------------------------------------------------------------------------

// Internal fallback ring capacity for legacy push callers (power of 2, supports 7.1 60ms frames).
#define PL_AUDIO_FALLBACK_RING_SAMPLES (1u << 17) // 131072 i16 samples
#define PL_AUDIO_FALLBACK_RING_MASK (PL_AUDIO_FALLBACK_RING_SAMPLES - 1u)

typedef void (*PLAudioPullCallback)(void *ctx, int16_t *out_pcm, uint32_t sample_count);

typedef struct PLAudioHandle {
    AudioComponentInstance unit;
    uint32_t sample_rate;
    uint32_t channels;
    PLAudioPullCallback pull_cb;
    void *pull_ctx;
    _Atomic bool reopen_requested;
    bool listener_registered;
    bool started;
    // Fallback SPSC ring when created via legacy pl_audio_create/pl_audio_play_pcm.
    int16_t *fallback_ring;
    _Atomic uint64_t fb_write;
    _Atomic uint64_t fb_read;
} PLAudioHandle;

static OSStatus pl_audio_device_changed(AudioObjectID inObjectID,
                                        UInt32 inNumberAddresses,
                                        const AudioObjectPropertyAddress *inAddresses,
                                        void *inClientData) {
    (void)inObjectID;
    (void)inNumberAddresses;
    (void)inAddresses;
    PLAudioHandle *h = (PLAudioHandle *)inClientData;
    if (h) {
        // Real-time / HAL listener rule: only set an atomic flag, never dispose/stop here.
        atomic_store_explicit(&h->reopen_requested, true, memory_order_release);
    }
    return noErr;
}

static void pl_audio_fallback_pull(void *ctx, int16_t *out_pcm, uint32_t sample_count) {
    PLAudioHandle *h = (PLAudioHandle *)ctx;
    if (!h || !h->fallback_ring || sample_count == 0) {
        if (out_pcm && sample_count > 0) {
            memset(out_pcm, 0, sample_count * sizeof(int16_t));
        }
        return;
    }
    uint64_t w = atomic_load_explicit(&h->fb_write, memory_order_acquire);
    uint64_t r = atomic_load_explicit(&h->fb_read, memory_order_relaxed);
    uint64_t avail = w - r;
    uint32_t to_read = (avail < (uint64_t)sample_count) ? (uint32_t)avail : sample_count;
    for (uint32_t i = 0; i < to_read; i++) {
        out_pcm[i] = h->fallback_ring[(r + i) & PL_AUDIO_FALLBACK_RING_MASK];
    }
    if (to_read < sample_count) {
        memset(out_pcm + to_read, 0, (sample_count - to_read) * sizeof(int16_t));
    }
    atomic_store_explicit(&h->fb_read, r + to_read, memory_order_release);
}

static OSStatus pl_audio_render_callback(void *inRefCon,
                                         AudioUnitRenderActionFlags *ioActionFlags,
                                         const AudioTimeStamp *inTimeStamp,
                                         UInt32 inBusNumber,
                                         UInt32 inNumberFrames,
                                         AudioBufferList *ioData) {
    (void)ioActionFlags;
    (void)inTimeStamp;
    (void)inBusNumber;
    PLAudioHandle *h = (PLAudioHandle *)inRefCon;
    if (!ioData || ioData->mNumberBuffers == 0) {
        return noErr;
    }
    AudioBuffer *buf = &ioData->mBuffers[0];
    if (!buf->mData) {
        return noErr;
    }
    uint32_t channels = h ? h->channels : 2;
    if (channels == 0 || channels > 8) {
        channels = 2;
    }
    size_t max_samples_sz = (size_t)buf->mDataByteSize / sizeof(int16_t);
    size_t req_samples_sz = (size_t)inNumberFrames * (size_t)channels;
    size_t sample_count_sz = (req_samples_sz <= max_samples_sz) ? req_samples_sz : max_samples_sz;
    uint32_t sample_count = (sample_count_sz <= (size_t)UINT32_MAX) ? (uint32_t)sample_count_sz : UINT32_MAX;
    uint32_t max_samples = (max_samples_sz <= (size_t)UINT32_MAX) ? (uint32_t)max_samples_sz : UINT32_MAX;
    if (h && h->pull_cb && sample_count > 0) {
        h->pull_cb(h->pull_ctx, (int16_t *)buf->mData, sample_count);
        if (sample_count < max_samples) {
            memset(((int16_t *)buf->mData) + sample_count, 0, (max_samples - sample_count) * sizeof(int16_t));
        }
    } else {
        memset(buf->mData, 0, buf->mDataByteSize);
    }
    return noErr;
}

static PLAudioHandle *pl_audio_create_internal(uint32_t sample_rate,
                                               uint32_t channels,
                                               PLAudioPullCallback cb,
                                               void *ctx,
                                               int16_t *fallback_ring) {
    if (sample_rate == 0) sample_rate = 48000;
    if (channels == 0 || channels > 8) channels = 2;

    PLAudioHandle *h = (PLAudioHandle *)calloc(1, sizeof(PLAudioHandle));
    if (!h) return NULL;
    h->sample_rate = sample_rate;
    h->channels = channels;
    h->pull_cb = cb;
    h->fallback_ring = fallback_ring;
    h->pull_ctx = fallback_ring ? h : ctx;
    atomic_init(&h->reopen_requested, false);
    atomic_init(&h->fb_write, 0);
    atomic_init(&h->fb_read, 0);

    AudioComponentDescription desc;
    memset(&desc, 0, sizeof(desc));
    desc.componentType = kAudioUnitType_Output;
    desc.componentSubType = kAudioUnitSubType_DefaultOutput;
    desc.componentManufacturer = kAudioUnitManufacturer_Apple;

    AudioComponent comp = AudioComponentFindNext(NULL, &desc);
    if (!comp) {
        free(h);
        return NULL;
    }

    if (AudioComponentInstanceNew(comp, &h->unit) != noErr || !h->unit) {
        free(h);
        return NULL;
    }

    // Query hardware output sample rate so the Rust AudioPlayoutRing can resample accurately.
    AudioStreamBasicDescription hw_fmt;
    memset(&hw_fmt, 0, sizeof(hw_fmt));
    UInt32 hw_size = sizeof(hw_fmt);
    if (AudioUnitGetProperty(h->unit, kAudioUnitProperty_StreamFormat,
                             kAudioUnitScope_Output, 0, &hw_fmt, &hw_size) == noErr &&
        hw_fmt.mSampleRate >= 8000.0 && hw_fmt.mSampleRate <= 768000.0) {
        h->sample_rate = (uint32_t)(hw_fmt.mSampleRate + 0.5);
    }

    AudioStreamBasicDescription fmt;
    memset(&fmt, 0, sizeof(fmt));
    fmt.mSampleRate = (Float64)h->sample_rate;
    fmt.mFormatID = kAudioFormatLinearPCM;
    fmt.mFormatFlags = kLinearPCMFormatFlagIsSignedInteger | kLinearPCMFormatFlagIsPacked;
    fmt.mFramesPerPacket = 1;
    fmt.mChannelsPerFrame = channels;
    fmt.mBitsPerChannel = 16;
    fmt.mBytesPerFrame = channels * 2;
    fmt.mBytesPerPacket = fmt.mBytesPerFrame;

    OSStatus st = AudioUnitSetProperty(h->unit, kAudioUnitProperty_StreamFormat,
                                       kAudioUnitScope_Input, 0, &fmt, sizeof(fmt));
    if (st != noErr) {
        AudioComponentInstanceDispose(h->unit);
        free(h);
        return NULL;
    }

    AURenderCallbackStruct input;
    memset(&input, 0, sizeof(input));
    input.inputProc = pl_audio_render_callback;
    input.inputProcRefCon = h;
    st = AudioUnitSetProperty(h->unit, kAudioUnitProperty_SetRenderCallback,
                              kAudioUnitScope_Input, 0, &input, sizeof(input));
    if (st != noErr) {
        AudioComponentInstanceDispose(h->unit);
        free(h);
        return NULL;
    }

    st = AudioUnitInitialize(h->unit);
    if (st != noErr) {
        AudioComponentInstanceDispose(h->unit);
        free(h);
        return NULL;
    }

    AudioObjectPropertyAddress prop_addr = {
        kAudioHardwarePropertyDefaultOutputDevice,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    };
    if (AudioObjectAddPropertyListener(kAudioObjectSystemObject, &prop_addr,
                                       pl_audio_device_changed, h) == noErr) {
        h->listener_registered = true;
    }

    st = AudioOutputUnitStart(h->unit);
    if (st != noErr) {
        if (h->listener_registered) {
            AudioObjectRemovePropertyListener(kAudioObjectSystemObject, &prop_addr,
                                              pl_audio_device_changed, h);
            h->listener_registered = false;
        }
        AudioUnitUninitialize(h->unit);
        AudioComponentInstanceDispose(h->unit);
        free(h);
        return NULL;
    }
    h->started = true;
    return h;
}

PLAudioHandle *pl_audio_create_pull(uint32_t sample_rate,
                                    uint32_t channels,
                                    PLAudioPullCallback cb,
                                    void *ctx) {
    return pl_audio_create_internal(sample_rate, channels, cb, ctx, NULL);
}

PLAudioHandle *pl_audio_create(uint32_t sample_rate, uint32_t channels) {
    int16_t *ring = (int16_t *)calloc(PL_AUDIO_FALLBACK_RING_SAMPLES, sizeof(int16_t));
    if (!ring) return NULL;
    PLAudioHandle *h = pl_audio_create_internal(sample_rate, channels, pl_audio_fallback_pull, NULL, ring);
    if (!h) {
        free(ring);
        return NULL;
    }
    return h;
}

uint32_t pl_audio_get_sample_rate(PLAudioHandle *h) {
    return h ? h->sample_rate : 0;
}

bool pl_audio_take_reopen_requested(PLAudioHandle *h) {
    if (!h) return false;
    return atomic_exchange_explicit(&h->reopen_requested, false, memory_order_acq_rel);
}

int32_t pl_audio_play_pcm(PLAudioHandle *h, const int16_t *pcm, uint32_t sample_count) {
    if (!h || !h->unit) return -1;
    if (!pcm || sample_count == 0) return 0;
    if (atomic_load_explicit(&h->reopen_requested, memory_order_acquire)) {
        return -2;
    }
    if (!h->fallback_ring) return 0;

    uint64_t w = atomic_load_explicit(&h->fb_write, memory_order_relaxed);
    uint64_t r = atomic_load_explicit(&h->fb_read, memory_order_acquire);
    uint64_t used = w - r;
    if ((uint64_t)sample_count > PL_AUDIO_FALLBACK_RING_SAMPLES) {
        sample_count = PL_AUDIO_FALLBACK_RING_SAMPLES;
    }
    // Keep ring bounded without truncating individual 7.1 60ms frames.
    if (used + sample_count > PL_AUDIO_FALLBACK_RING_SAMPLES) {
        return 0;
    }
    for (uint32_t i = 0; i < sample_count; i++) {
        h->fallback_ring[(w + i) & PL_AUDIO_FALLBACK_RING_MASK] = pcm[i];
    }
    atomic_store_explicit(&h->fb_write, w + sample_count, memory_order_release);
    return 0;
}

void pl_audio_destroy(PLAudioHandle *h) {
    if (!h) return;
    if (h->listener_registered) {
        AudioObjectPropertyAddress prop_addr = {
            kAudioHardwarePropertyDefaultOutputDevice,
            kAudioObjectPropertyScopeGlobal,
            kAudioObjectPropertyElementMain,
        };
        AudioObjectRemovePropertyListener(kAudioObjectSystemObject, &prop_addr,
                                          pl_audio_device_changed, h);
        h->listener_registered = false;
    }
    if (h->unit) {
        if (h->started) {
            AudioOutputUnitStop(h->unit);
            h->started = false;
        }
        AudioUnitUninitialize(h->unit);
        AudioComponentInstanceDispose(h->unit);
        h->unit = NULL;
    }
    if (h->fallback_ring) {
        free(h->fallback_ring);
        h->fallback_ring = NULL;
    }
    free(h);
}

// -----------------------------------------------------------------------------
// VideoToolbox Hardware Video Decoder (H.264 / HEVC / AV1)
// -----------------------------------------------------------------------------

typedef struct PLVtDecoder {
    uintptr_t token;
    int32_t codec;
    int32_t video_format;
    int32_t width;
    int32_t height;
    PLWindowHandle *window;
    PLVtDecoder *next;
    CMVideoFormatDescriptionRef fmt_desc;
    VTDecompressionSessionRef session;
    uint8_t *vps;
    size_t vps_len;
    uint8_t *sps;
    size_t sps_len;
    uint8_t *pps;
    size_t pps_len;
    _Atomic uint64_t decoded_frames;
    _Atomic bool last_decode_ok;
    _Atomic OSStatus last_cb_status;
    _Atomic OSStatus async_error_status;
} PLVtDecoder;

static PLVtDecoder *g_vt_decoders = NULL;
static uintptr_t g_vt_next_token = 1;

static PLVtDecoder *pl_vt_find_by_token_locked(uintptr_t token) {
    if (token == 0) return NULL;
    for (PLVtDecoder *it = g_vt_decoders; it != NULL; it = it->next) {
        if (it->token == token) {
            return it;
        }
    }
    return NULL;
}

static void pl_vt_detach_window_locked(PLWindowHandle *h) {
    for (PLVtDecoder *it = g_vt_decoders; it != NULL; it = it->next) {
        if (it->window == h) {
            it->window = NULL;
        }
    }
}

static void pl_vt_output_cb(
    void *decompressionOutputRefCon,
    void *sourceFrameRefCon,
    OSStatus status,
    VTDecodeInfoFlags infoFlags,
    CVImageBufferRef imageBuffer,
    CMTime presentationTimeStamp,
    CMTime presentationDuration)
{
    (void)sourceFrameRefCon;
    (void)infoFlags;
    (void)presentationTimeStamp;
    (void)presentationDuration;
    @autoreleasepool {
        // Resolve opaque integer token under g_vt_window_mu rather than dereferencing
        // decompressionOutputRefCon as a raw pointer, preventing UAF if VideoToolbox's
        // XPC event handler fires concurrently with or after pl_vt_destroy().
        uintptr_t token = (uintptr_t)decompressionOutputRefCon;
        if (token == 0) return;
        pthread_mutex_lock(&g_vt_window_mu);
        PLVtDecoder *dec = pl_vt_find_by_token_locked(token);
        if (!dec) {
            pthread_mutex_unlock(&g_vt_window_mu);
            return;
        }
        if (status == noErr && imageBuffer != NULL) {
            atomic_fetch_add_explicit(&dec->decoded_frames, 1, memory_order_release);
            atomic_store_explicit(&dec->last_decode_ok, true, memory_order_release);
            atomic_store_explicit(&dec->last_cb_status, noErr, memory_order_release);
            if (dec->window) {
                pl_window_present_pixelbuffer(dec->window, (CVPixelBufferRef)imageBuffer);
            }
        } else {
            atomic_store_explicit(&dec->last_cb_status, status, memory_order_release);
            if (status != noErr) {
                atomic_store_explicit(&dec->async_error_status, status, memory_order_release);
            }
        }
        pthread_mutex_unlock(&g_vt_window_mu);
    }
}

void pl_vt_probe(bool *out_h264, bool *out_hevc, bool *out_av1) {
    if (out_h264) *out_h264 = VTIsHardwareDecodeSupported(kCMVideoCodecType_H264);
    if (out_hevc) *out_hevc = VTIsHardwareDecodeSupported(kCMVideoCodecType_HEVC);
    if (out_av1) *out_av1 = VTIsHardwareDecodeSupported((CMVideoCodecType)0x61763031);
}

PLVtDecoder *pl_vt_create(int32_t codec, int32_t video_format, int32_t width, int32_t height, PLWindowHandle *window) {
    PLVtDecoder *dec = (PLVtDecoder *)calloc(1, sizeof(PLVtDecoder));
    if (!dec) return NULL;
    dec->codec = codec;
    dec->video_format = video_format;
    dec->width = width > 0 ? width : 1280;
    dec->height = height > 0 ? height : 720;
    dec->window = window;
    pthread_mutex_lock(&g_vt_window_mu);
    uintptr_t tok = g_vt_next_token++;
    if (tok == 0) tok = g_vt_next_token++;
    dec->token = tok;
    dec->next = g_vt_decoders;
    g_vt_decoders = dec;
    pthread_mutex_unlock(&g_vt_window_mu);
    return dec;
}

static void pl_vt_reset_session(PLVtDecoder *dec) {
    if (dec->session) {
        VTDecompressionSessionWaitForAsynchronousFrames(dec->session);
        VTDecompressionSessionInvalidate(dec->session);
        CFRelease(dec->session);
        dec->session = NULL;
    }
    if (dec->fmt_desc) {
        CFRelease(dec->fmt_desc);
        dec->fmt_desc = NULL;
    }
    atomic_store_explicit(&dec->async_error_status, noErr, memory_order_release);
    atomic_store_explicit(&dec->last_cb_status, noErr, memory_order_release);
    atomic_store_explicit(&dec->last_decode_ok, false, memory_order_release);
}

static bool pl_vt_ensure_session(PLVtDecoder *dec) {
    if (dec->session && dec->fmt_desc) return true;
    @autoreleasepool {

    CMVideoFormatDescriptionRef desc = NULL;
    OSStatus st = -1;

    if (dec->codec == PL_CODEC_H264) {
        if (!dec->sps || !dec->pps) return false;
        const uint8_t *ps[2] = { dec->sps, dec->pps };
        size_t sizes[2] = { dec->sps_len, dec->pps_len };
        st = CMVideoFormatDescriptionCreateFromH264ParameterSets(
            kCFAllocatorDefault, 2, ps, sizes, 4, &desc);
    } else if (dec->codec == PL_CODEC_HEVC) {
        if (!dec->vps || !dec->sps || !dec->pps) return false;
        const uint8_t *ps[3] = { dec->vps, dec->sps, dec->pps };
        size_t sizes[3] = { dec->vps_len, dec->sps_len, dec->pps_len };
        st = CMVideoFormatDescriptionCreateFromHEVCParameterSets(
            kCFAllocatorDefault, 3, ps, sizes, 4, NULL, &desc);
    } else if (dec->codec == PL_CODEC_AV1) {
        if (!dec->sps || dec->sps_len == 0) return false;
        // Build av1C box with accurate profile / level / tier / bit-depth / chroma flags and Sequence Header OBU in configOBUs.
        // VIDEO_FORMAT_AV1_MAIN10 = 0x2000, HIGH8_444 = 0x4000, HIGH10_444 = 0x8000.
        bool is_10bit = (dec->video_format & (0x2000 | 0x8000)) != 0;
        bool is_444 = (dec->video_format & (0x4000 | 0x8000)) != 0;
        uint8_t seq_profile = is_444 ? 1 : 0;
        uint8_t seq_level_idx_0 = 13; // fallback Level 5.1
        uint8_t seq_tier_0 = 0;
        // Parse seq_profile / seq_level_idx_0 / seq_tier_0 from the actual Sequence Header OBU.
        if (dec->sps_len >= 4) {
            size_t off = 1;
            uint8_t hdr = dec->sps[0];
            bool has_ext = (hdr & 0x04) != 0;
            bool has_size = (hdr & 0x02) != 0;
            if (has_ext && off < dec->sps_len) off++;
            if (has_size) {
                for (int leb = 0; leb < 8 && off < dec->sps_len; leb++) {
                    uint8_t b = dec->sps[off++];
                    if ((b & 0x80) == 0) break;
                }
            }
            if (off + 2 <= dec->sps_len) {
                const uint8_t *p = dec->sps + off;
                size_t bit_len = (dec->sps_len - off) * 8;
                __block size_t bp = 0;
                __block bool bit_err = false;
                uint32_t (^read_bits)(int) = ^uint32_t(int n) {
                    if (bit_err || n < 0 || bp + (size_t)n > bit_len) {
                        bit_err = true;
                        return 0u;
                    }
                    uint32_t v = 0;
                    for (int i = 0; i < n; i++, bp++) {
                        v = (v << 1) | ((p[bp >> 3] >> (7 - (bp & 7))) & 1);
                    }
                    return v;
                };
                uint32_t (^read_uvlc)(void) = ^uint32_t(void) {
                    uint32_t leading_zeros = 0;
                    while (!bit_err) {
                        if (read_bits(1) != 0) break;
                        leading_zeros++;
                        if (leading_zeros >= 32) {
                            // AV1 spec 4.10.3: if leadingZeros >= 32, read 32 bits and return 0xFFFFFFFF
                            (void)read_bits(32);
                            return 0xFFFFFFFFu;
                        }
                    }
                    if (bit_err || leading_zeros == 0) return 0u;
                    uint32_t val = read_bits((int)leading_zeros);
                    return val + (1u << leading_zeros) - 1u;
                };
                uint8_t parsed_profile = (uint8_t)read_bits(3);
                (void)read_bits(1); // still_picture
                uint32_t reduced = read_bits(1);
                if (!bit_err) {
                    seq_profile = parsed_profile;
                    if (reduced) {
                        uint8_t parsed_lvl = (uint8_t)read_bits(5);
                        if (!bit_err) {
                            seq_level_idx_0 = parsed_lvl;
                            seq_tier_0 = 0;
                        }
                    } else {
                        uint32_t timing_present = read_bits(1);
                        if (timing_present) {
                            (void)read_bits(32); // num_units_in_display_tick
                            (void)read_bits(32); // time_scale
                            if (read_bits(1)) {  // equal_picture_interval
                                (void)read_uvlc(); // num_ticks_per_picture_minus_1
                            }
                            if (read_bits(1)) {  // decoder_model_info_present_flag
                                (void)read_bits(5);  // buffer_delay_length_minus_1
                                (void)read_bits(32); // num_units_in_decoding_tick
                                (void)read_bits(5);  // buffer_removal_time_length_minus_1
                                (void)read_bits(5);  // frame_presentation_time_length_minus_1
                            }
                        }
                        (void)read_bits(1);  // initial_display_delay_present_flag
                        (void)read_bits(5);  // operating_points_cnt_minus_1
                        (void)read_bits(12); // operating_point_idc[0]
                        uint8_t parsed_lvl = (uint8_t)read_bits(5);
                        if (!bit_err) {
                            seq_level_idx_0 = parsed_lvl;
                            if (seq_level_idx_0 > 7) {
                                uint8_t parsed_tier = (uint8_t)read_bits(1);
                                if (!bit_err) seq_tier_0 = parsed_tier;
                            } else {
                                seq_tier_0 = 0;
                            }
                        }
                    }
                }
            }
        }
        uint8_t byte1 = (uint8_t)(((seq_profile & 0x07) << 5) | (seq_level_idx_0 & 0x1F));
        uint8_t byte2 = (uint8_t)(((seq_tier_0 & 0x01) << 7) | (is_10bit ? 0x40 : 0x00) | (is_444 ? 0x00 : 0x0C));
        uint8_t av1c_hdr[4] = { 0x81, byte1, byte2, 0x00 };
        NSMutableData *av1c_data = [NSMutableData dataWithBytes:av1c_hdr length:4];
        [av1c_data appendBytes:dec->sps length:dec->sps_len];
        NSDictionary *atoms = @{ @"av1C": av1c_data };
        NSDictionary *ext = @{
            (__bridge NSString *)kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms: atoms,
        };
        st = CMVideoFormatDescriptionCreate(
            kCFAllocatorDefault,
            kCMVideoCodecType_AV1,
            dec->width,
            dec->height,
            (__bridge CFDictionaryRef)ext,
            &desc);
    }

    if (st != noErr || !desc) {
        fprintf(stderr, "PiuLinkStream: CMVideoFormatDescriptionCreate failed (codec=%d st=%d)\n",
                dec->codec, (int)st);
        return false;
    }

    NSDictionary *decoder_spec = @{
        (__bridge NSString *)kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder: @YES,
    };
    // VIDEO_FORMAT_H265_MAIN10 = 0x0200, H265_REXT10_444 = 0x0800, AV1_MAIN10 = 0x2000, AV1_HIGH10_444 = 0x8000.
    bool stream_is_10bit = (dec->video_format & (0x0200 | 0x0800 | 0x2000 | 0x8000)) != 0;
    OSType preferred_pix_fmt = stream_is_10bit
        ? kCVPixelFormatType_64RGBAHalf
        : kCVPixelFormatType_32BGRA;
    NSDictionary *dst_attrs = @{
        (__bridge NSString *)kCVPixelBufferPixelFormatTypeKey: @(preferred_pix_fmt),
        (__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey: @{},
    };

    VTDecompressionOutputCallbackRecord cb;
    cb.decompressionOutputCallback = pl_vt_output_cb;
    cb.decompressionOutputRefCon = (void *)dec->token;

    VTDecompressionSessionRef sess = NULL;
    st = VTDecompressionSessionCreate(
        kCFAllocatorDefault,
        desc,
        (__bridge CFDictionaryRef)decoder_spec,
        (__bridge CFDictionaryRef)dst_attrs,
        &cb,
        &sess);
    if ((st != noErr || !sess) && stream_is_10bit) {
        NSDictionary *fallback_attrs = @{
            (__bridge NSString *)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_32BGRA),
            (__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey: @{},
        };
        st = VTDecompressionSessionCreate(
            kCFAllocatorDefault,
            desc,
            (__bridge CFDictionaryRef)decoder_spec,
            (__bridge CFDictionaryRef)fallback_attrs,
            &cb,
            &sess);
    }
    if (st != noErr || !sess) {
        fprintf(stderr, "PiuLinkStream: VTDecompressionSessionCreate failed (codec=%d st=%d)\n",
                dec->codec, (int)st);
        CFRelease(desc);
        return false;
    }

    VTSessionSetProperty(sess, kVTDecompressionPropertyKey_RealTime, kCFBooleanTrue);
    dec->fmt_desc = desc;
    dec->session = sess;
    return true;
    }
}

static bool pl_replace_buf(uint8_t **dst, size_t *dst_len, const uint8_t *src, size_t len) {
    if (*dst && *dst_len == len && memcmp(*dst, src, len) == 0) {
        return false;
    }
    free(*dst);
    *dst = (uint8_t *)malloc(len);
    if (*dst) {
        memcpy(*dst, src, len);
        *dst_len = len;
    } else {
        *dst_len = 0;
    }
    return true;
}

// Strip Annex-B start code (00 00 01 or 00 00 00 01) if present
static const uint8_t *pl_strip_start_code(const uint8_t *data, size_t len, size_t *out_len) {
    if (len >= 4 && data[0] == 0 && data[1] == 0 && data[2] == 0 && data[3] == 1) {
        *out_len = len - 4;
        return data + 4;
    }
    if (len >= 3 && data[0] == 0 && data[1] == 0 && data[2] == 1) {
        *out_len = len - 3;
        return data + 3;
    }
    *out_len = len;
    return data;
}

void pl_vt_push_param_set(PLVtDecoder *dec, int32_t kind, const uint8_t *data, size_t len) {
    if (!dec || !data || len == 0) return;
    size_t stripped_len = 0;
    const uint8_t *stripped = pl_strip_start_code(data, len, &stripped_len);
    if (stripped_len == 0) return;
    // kind: 1=VPS, 2=SPS, 3=PPS
    if (kind == 1) {
        if (pl_replace_buf(&dec->vps, &dec->vps_len, stripped, stripped_len)) {
            pl_vt_reset_session(dec);
        }
    } else if (kind == 2) {
        if (pl_replace_buf(&dec->sps, &dec->sps_len, stripped, stripped_len)) {
            pl_vt_reset_session(dec);
        }
    } else if (kind == 3) {
        if (pl_replace_buf(&dec->pps, &dec->pps_len, stripped, stripped_len)) {
            pl_vt_reset_session(dec);
        }
    }
}

static size_t pl_find_start_code(const uint8_t *buf, size_t len, size_t start, size_t *sc_len) {
    for (size_t i = start; i + 3 <= len; i++) {
        if (buf[i] == 0 && buf[i + 1] == 0) {
            if (buf[i + 2] == 1) {
                *sc_len = 3;
                return i;
            }
            if (i + 4 <= len && buf[i + 2] == 0 && buf[i + 3] == 1) {
                *sc_len = 4;
                return i;
            }
        }
    }
    *sc_len = 0;
    return len;
}

int32_t pl_vt_decode_picture(PLVtDecoder *dec, const uint8_t *data, size_t len, uint64_t *out_decoded_total) {
    if (!dec || !data || len == 0) return 0;

    uint8_t *avcc_buf = NULL;
    size_t avcc_len = 0;
    bool is_keyframe = false;

    if (dec->codec == PL_CODEC_AV1) {
        // Extract OBU_SEQUENCE_HEADER (type=1) from AV1 bitstream for av1C configOBUs if present.
        size_t p = 0;
        while (p < len) {
            uint8_t hdr = data[p];
            uint8_t obu_type = (hdr >> 3) & 0x0F;
            bool has_ext = (hdr & 0x04) != 0;
            bool has_size = (hdr & 0x02) != 0;
            size_t obu_start = p;
            p += 1 + (has_ext ? 1 : 0);
            if (!has_size || p >= len) break;
            size_t obu_size = 0;
            unsigned shift = 0;
            while (p < len && shift < 56) {
                uint8_t b = data[p++];
                obu_size |= (size_t)(b & 0x7F) << shift;
                if ((b & 0x80) == 0) break;
                shift += 7;
            }
            if (obu_size > len - p) break;
            if (obu_type == 1) {
                is_keyframe = true;
                size_t total_obu = (p + obu_size) - obu_start;
                if (pl_replace_buf(&dec->sps, &dec->sps_len, data + obu_start, total_obu)) {
                    pl_vt_reset_session(dec);
                }
                break;
            }
            p += obu_size;
        }
        avcc_buf = (uint8_t *)malloc(len);
        if (!avcc_buf) return -1;
        memcpy(avcc_buf, data, len);
        avcc_len = len;
    } else {
        // Parse Annex-B NALUs; update parameter sets if in-band, convert slice NALUs to 4-byte length-prefixed
        size_t cap = len + 64;
        avcc_buf = (uint8_t *)malloc(cap);
        if (!avcc_buf) return -1;

        size_t pos = 0;
        size_t sc_len = 0;
        size_t first = pl_find_start_code(data, len, 0, &sc_len);
        if (first < len) {
            pos = first + sc_len;
            while (pos < len) {
                size_t next_sc_len = 0;
                size_t next = pl_find_start_code(data, len, pos, &next_sc_len);
                size_t nalu_len = next - pos;
                if (nalu_len > 0) {
                    const uint8_t *nalu = data + pos;
                    bool skip_nalu = false;
                    if (dec->codec == PL_CODEC_H264) {
                        uint8_t ntype = nalu[0] & 0x1F;
                        if (ntype == 7) { if (pl_replace_buf(&dec->sps, &dec->sps_len, nalu, nalu_len)) pl_vt_reset_session(dec); skip_nalu = true; }
                        else if (ntype == 8) { if (pl_replace_buf(&dec->pps, &dec->pps_len, nalu, nalu_len)) pl_vt_reset_session(dec); skip_nalu = true; }
                        else if (ntype == 6 || ntype == 9 || ntype == 10 || ntype == 11) { skip_nalu = true; }
                        else if (ntype == 5) { is_keyframe = true; }
                    } else if (dec->codec == PL_CODEC_HEVC) {
                        uint8_t ntype = (nalu[0] >> 1) & 0x3F;
                        if (ntype == 32) { if (pl_replace_buf(&dec->vps, &dec->vps_len, nalu, nalu_len)) pl_vt_reset_session(dec); skip_nalu = true; }
                        else if (ntype == 33) { if (pl_replace_buf(&dec->sps, &dec->sps_len, nalu, nalu_len)) pl_vt_reset_session(dec); skip_nalu = true; }
                        else if (ntype == 34) { if (pl_replace_buf(&dec->pps, &dec->pps_len, nalu, nalu_len)) pl_vt_reset_session(dec); skip_nalu = true; }
                        else if (ntype == 35 || ntype == 36 || ntype == 37 || ntype == 38 || ntype == 39 || ntype == 40) { skip_nalu = true; }
                        else if (ntype >= 16 && ntype <= 21) { is_keyframe = true; }
                    }
                    if (!skip_nalu) {
                        if (avcc_len + 4 + nalu_len > cap) {
                            cap = (avcc_len + 4 + nalu_len) * 2;
                            uint8_t *grown = (uint8_t *)realloc(avcc_buf, cap);
                            if (!grown) { free(avcc_buf); return -1; }
                            avcc_buf = grown;
                        }
                        uint32_t be_len = CFSwapInt32HostToBig((uint32_t)nalu_len);
                        memcpy(avcc_buf + avcc_len, &be_len, 4);
                        memcpy(avcc_buf + avcc_len + 4, nalu, nalu_len);
                        avcc_len += 4 + nalu_len;
                    }
                }
                if (next >= len) break;
                pos = next + next_sc_len;
            }
        } else {
            // No start code: treat as single NALU
            if (dec->codec == PL_CODEC_H264 && (data[0] & 0x1F) == 5) {
                is_keyframe = true;
            } else if (dec->codec == PL_CODEC_HEVC) {
                uint8_t ntype = (data[0] >> 1) & 0x3F;
                if (ntype >= 16 && ntype <= 21) is_keyframe = true;
            }
            uint32_t be_len = CFSwapInt32HostToBig((uint32_t)len);
            memcpy(avcc_buf, &be_len, 4);
            memcpy(avcc_buf + 4, data, len);
            avcc_len = 4 + len;
        }
    }

    if (avcc_len == 0) {
        free(avcc_buf);
        if (out_decoded_total) {
            *out_decoded_total = atomic_load_explicit(&dec->decoded_frames, memory_order_acquire);
        }
        return 0;
    }

    OSStatus prev_async_err = atomic_exchange_explicit(&dec->async_error_status, noErr, memory_order_acq_rel);
    if (prev_async_err != noErr) {
        if (prev_async_err == kVTInvalidSessionErr || prev_async_err == kVTVideoDecoderMalfunctionErr) {
            pl_vt_reset_session(dec);
        }
        if (!is_keyframe) {
            free(avcc_buf);
            fprintf(stderr, "PiuLinkStream: VideoToolbox async decode failed (codec=%d st=%d), requesting IDR\n",
                    dec->codec, (int)prev_async_err);
            return (int32_t)prev_async_err;
        }
        fprintf(stderr, "PiuLinkStream: VideoToolbox recovering from async err %d on incoming keyframe (codec=%d)\n",
                (int)prev_async_err, dec->codec);
    }

    if (!pl_vt_ensure_session(dec)) {
        free(avcc_buf);
        return -1;
    }

    CMBlockBufferRef block_buf = NULL;
    OSStatus st = CMBlockBufferCreateWithMemoryBlock(
        kCFAllocatorDefault,
        avcc_buf,
        avcc_len,
        kCFAllocatorMalloc,
        NULL,
        0,
        avcc_len,
        0,
        &block_buf);
    if (st != noErr || !block_buf) {
        free(avcc_buf);
        return -1;
    }

    CMSampleBufferRef sample_buf = NULL;
    const size_t sample_sizes[1] = { avcc_len };
    st = CMSampleBufferCreateReady(
        kCFAllocatorDefault,
        block_buf,
        dec->fmt_desc,
        1,
        0,
        NULL,
        1,
        sample_sizes,
        &sample_buf);
    CFRelease(block_buf);
    if (st != noErr || !sample_buf) {
        return -1;
    }

    atomic_store_explicit(&dec->last_decode_ok, false, memory_order_release);
    atomic_store_explicit(&dec->last_cb_status, noErr, memory_order_release);
    VTDecodeInfoFlags flags_out = 0;
    VTDecodeFrameFlags decode_flags =
        kVTDecodeFrame_EnableAsynchronousDecompression |
        kVTDecodeFrame_1xRealTimePlayback;
    st = VTDecompressionSessionDecodeFrame(dec->session, sample_buf, decode_flags, NULL, &flags_out);
    CFRelease(sample_buf);
    if (st != noErr) {
        fprintf(stderr, "PiuLinkStream: VTDecompressionSessionDecodeFrame failed (codec=%d st=%d)\n",
                dec->codec, (int)st);
        if (st == kVTInvalidSessionErr || st == kVTVideoDecoderMalfunctionErr) {
            pl_vt_reset_session(dec);
        } else {
            atomic_store_explicit(&dec->async_error_status, noErr, memory_order_release);
        }
        return (int32_t)st;
    }
    if (!(flags_out & kVTDecodeInfo_Asynchronous) &&
        !(flags_out & kVTDecodeInfo_FrameDropped) &&
        !atomic_load_explicit(&dec->last_decode_ok, memory_order_acquire)) {
        OSStatus cb_st = atomic_load_explicit(&dec->last_cb_status, memory_order_acquire);
        if (cb_st != noErr) {
            fprintf(stderr, "PiuLinkStream: VTDecompressionSessionDecodeFrame callback failed (codec=%d cb_st=%d flags=0x%x)\n",
                    dec->codec, (int)cb_st, (unsigned)flags_out);
            if (cb_st == kVTInvalidSessionErr || cb_st == kVTVideoDecoderMalfunctionErr) {
                pl_vt_reset_session(dec);
            } else {
                atomic_store_explicit(&dec->async_error_status, noErr, memory_order_release);
            }
            return (int32_t)cb_st;
        }
    }

    if (out_decoded_total) {
        *out_decoded_total = atomic_load_explicit(&dec->decoded_frames, memory_order_acquire);
    }
    return 0;
}

uint64_t pl_vt_decoded_frames(PLVtDecoder *dec) {
    if (!dec) return 0;
    return atomic_load_explicit(&dec->decoded_frames, memory_order_acquire);
}

void pl_vt_flush(PLVtDecoder *dec) {
    if (!dec) return;
    if (dec->session) {
        VTDecompressionSessionWaitForAsynchronousFrames(dec->session);
    }
    atomic_store_explicit(&dec->async_error_status, noErr, memory_order_release);
    atomic_store_explicit(&dec->last_cb_status, noErr, memory_order_release);
}

void pl_vt_destroy(PLVtDecoder *dec) {
    if (!dec) return;
    // Detach and unlink before waiting on async VideoToolbox frames so teardown
    // callbacks cannot stall presenting into a window that is disconnecting.
    pthread_mutex_lock(&g_vt_window_mu);
    PLVtDecoder **pp = &g_vt_decoders;
    while (*pp) {
        if (*pp == dec) {
            *pp = dec->next;
            break;
        }
        pp = &(*pp)->next;
    }
    dec->window = NULL;
    dec->next = NULL;
    pthread_mutex_unlock(&g_vt_window_mu);
    pl_vt_reset_session(dec);
    free(dec->vps);
    free(dec->sps);
    free(dec->pps);
    free(dec);
}
