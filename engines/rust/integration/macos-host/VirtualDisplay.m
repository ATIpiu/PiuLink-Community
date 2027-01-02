// Local-preview bridge for CoreGraphics' undocumented virtual display API.
// The display exists only while this helper keeps its one native object alive.
#import "VirtualDisplay.h"
#import <Foundation/Foundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <objc/runtime.h>
#include <errno.h>
#include <mach-o/dyld.h>
#include <math.h>
#include <poll.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

@protocol PreviewDescriptor
- (void)setQueue:(dispatch_queue_t)value;
- (void)setName:(NSString *)value;
- (void)setVendorID:(unsigned int)value;
- (void)setProductID:(unsigned int)value;
- (void)setSerialNum:(unsigned int)value;
- (void)setSerialNumber:(unsigned int)value;
- (void)setMaxPixelsWide:(unsigned int)value;
- (void)setMaxPixelsHigh:(unsigned int)value;
- (void)setSizeInMillimeters:(CGSize)value;
- (void)setWhitePoint:(CGPoint)value;
- (void)setRedPrimary:(CGPoint)value;
- (void)setGreenPrimary:(CGPoint)value;
- (void)setBluePrimary:(CGPoint)value;
@end

@protocol PreviewMode
- (instancetype)initWithWidth:(unsigned int)width height:(unsigned int)height refreshRate:(double)refresh;
@end

@protocol PreviewSettings
- (void)setHiDPI:(unsigned int)value;
- (void)setModes:(NSArray *)value;
@end

@protocol PreviewDisplay
- (instancetype)initWithDescriptor:(id<PreviewDescriptor>)descriptor;
- (BOOL)applySettings:(id<PreviewSettings>)settings;
- (CGDirectDisplayID)displayID;
@end

typedef struct {
    __unsafe_unretained Class display;
    __unsafe_unretained Class descriptor;
    __unsafe_unretained Class mode;
    __unsafe_unretained Class settings;
} PreviewClasses;

static BOOL available_methods(Class type, const SEL *methods, size_t count) {
    if (type == Nil) return NO;
    for (size_t i = 0; i < count; ++i) {
        if (class_getInstanceMethod(type, methods[i]) == NULL) return NO;
    }
    return YES;
}

static BOOL load_classes(PreviewClasses *classes) {
    *classes = (PreviewClasses) {
        objc_lookUpClass("CGVirtualDisplay"),
        objc_lookUpClass("CGVirtualDisplayDescriptor"),
        objc_lookUpClass("CGVirtualDisplayMode"),
        objc_lookUpClass("CGVirtualDisplaySettings"),
    };
    const SEL descriptor[] = {
        @selector(init), @selector(setQueue:), @selector(setName:),
        @selector(setVendorID:), @selector(setProductID:), @selector(setSerialNum:),
        @selector(setMaxPixelsWide:), @selector(setMaxPixelsHigh:), @selector(setSizeInMillimeters:),
        @selector(setWhitePoint:), @selector(setRedPrimary:), @selector(setGreenPrimary:), @selector(setBluePrimary:),
    };
    const SEL mode[] = {@selector(initWithWidth:height:refreshRate:)};
    const SEL settings[] = {@selector(init), @selector(setHiDPI:), @selector(setModes:)};
    const SEL display[] = {@selector(initWithDescriptor:), @selector(applySettings:), @selector(displayID)};
    return available_methods(classes->descriptor, descriptor, sizeof(descriptor) / sizeof(*descriptor))
        && available_methods(classes->mode, mode, sizeof(mode) / sizeof(*mode))
        && available_methods(classes->settings, settings, sizeof(settings) / sizeof(*settings))
        && available_methods(classes->display, display, sizeof(display) / sizeof(*display));
}

static BOOL boolean_value(id value, BOOL requested) {
    return value != nil && CFGetTypeID((__bridge CFTypeRef)value) == CFBooleanGetTypeID()
        && CFBooleanGetValue((__bridge CFBooleanRef)value) == requested;
}

static const char *desktop_unavailable_reason(void) {
    NSDictionary *session = CFBridgingRelease(CGSessionCopyCurrentDictionary());
    id on_console = session[(__bridge NSString *)kCGSessionOnConsoleKey];
    id login_done = session[(__bridge NSString *)kCGSessionLoginDoneKey];
    id user = session[(__bridge NSString *)kCGSessionUserIDKey];
    if (!boolean_value(on_console, YES) || !boolean_value(login_done, YES) ||
        ![user isKindOfClass:[NSNumber class]] || [user unsignedLongValue] != geteuid()) {
        return "desktop_unavailable";
    }
    id locked = session[@"CGSSessionScreenIsLocked"];
    if (boolean_value(locked, YES)) return "desktop_locked";
    if (locked != nil && !boolean_value(locked, NO)) return "desktop_unavailable";

    uint32_t active = 0;
    if (CGGetActiveDisplayList(0, NULL, &active) != kCGErrorSuccess) return "desktop_unavailable";
    // Some systems omit the lock marker while unlocked. When there is also
    // no drawable desktop, the process cannot safely assume it is unlocked.
    return locked != nil || active != 0 ? NULL : "desktop_unavailable";
}

static BOOL desktop_available(void) {
    return desktop_unavailable_reason() == NULL;
}

static BOOL parse_decimal(const char *text, unsigned limit, unsigned *output) {
    unsigned value = 0;
    if (*text == '\0') return NO;
    for (const unsigned char *p = (const unsigned char *)text; *p != '\0'; ++p) {
        if (*p < '0' || *p > '9') return NO;
        unsigned digit = *p - '0';
        if (digit > limit || value > (limit - digit) / 10) return NO;
        value = value * 10 + digit;
    }
    *output = value;
    return YES;
}

static BOOL host_pipe_open(void) {
    struct stat status;
    if (fstat(STDIN_FILENO, &status) != 0 || !S_ISFIFO(status.st_mode)) return NO;
    struct pollfd pipe = {.fd = STDIN_FILENO, .events = POLLIN};
    return poll(&pipe, 1, 0) >= 0 && (pipe.revents & (POLLHUP | POLLERR | POLLNVAL)) == 0;
}

typedef struct {
    unsigned width;
    unsigned height;
} Geometry;

enum { kModeCapacity = 24 };

static BOOL parse_geometry(const char *width, const char *height, const char *fps,
                           Geometry *geometry, unsigned *refresh) {
    if (!parse_decimal(width, 7680, &geometry->width) || geometry->width % 2 != 0) return NO;
    if (!parse_decimal(height, 7680, &geometry->height) || geometry->height % 2 != 0) return NO;
    BOOL landscape = geometry->width >= 320 && geometry->width <= 7680
        && geometry->height >= 240 && geometry->height <= 4320;
    BOOL portrait = geometry->width >= 240 && geometry->width <= 4320
        && geometry->height >= 320 && geometry->height <= 7680;
    return (landscape || portrait)
        && parse_decimal(fps, 240, refresh) && *refresh >= 24;
}

static BOOL same_geometry(Geometry first, Geometry second) {
    return first.width == second.width && first.height == second.height;
}

static size_t display_modes(Geometry initial, BOOL multi, Geometry modes[kModeCapacity]) {
    modes[0] = initial;
    if (!multi) return 1;
    static const Geometry choices[] = {
        {1280, 720}, {1600, 900}, {1920, 1080}, {2560, 1440}, {3840, 2160},
        {5120, 2880}, {6016, 3384}, {7680, 4320}, {1440, 900}, {1920, 1200}, {2560, 1600},
        {2400, 1080}, {2800, 1260}, {3200, 1440},
    };
    size_t count = 1;
    for (size_t i = 0; i < sizeof(choices) / sizeof(*choices) && count < kModeCapacity; ++i) {
        if (!same_geometry(initial, choices[i])) {
            modes[count++] = choices[i];
        }
    }
    return count;
}

static size_t display_refresh_rates(unsigned initial_fps, BOOL multi, unsigned rates[5]) {
    rates[0] = initial_fps;
    if (!multi) return 1;
    size_t count = 1;
    static const unsigned standard[] = {60, 90, 120};
    for (size_t i = 0; i < sizeof(standard) / sizeof(*standard); ++i) {
        if (standard[i] != initial_fps) {
            rates[count++] = standard[i];
        }
    }
    return count;
}

static Geometry g_catalog_geometries[kModeCapacity];
static size_t g_catalog_count = 0;
static size_t g_builtin_count = 0;

// Keep the original display presets and use the rest as an LRU for logical sizes.
// The current 2x backing mode lives only in the settings sent to WindowServer.
static void remember_logical_geometry(Geometry target) {
    size_t pos = 0;
    while (pos < g_catalog_count && !same_geometry(g_catalog_geometries[pos], target)) ++pos;
    if (pos < g_builtin_count || g_builtin_count >= kModeCapacity) return;
    if (pos == kModeCapacity) pos = g_builtin_count;
    if (pos < g_catalog_count) {
        for (size_t i = pos + 1; i < g_catalog_count; ++i) {
            g_catalog_geometries[i - 1] = g_catalog_geometries[i];
        }
        --g_catalog_count;
    }
    g_catalog_geometries[g_catalog_count++] = target;
}

static unsigned g_catalog_rates[5];
static size_t g_catalog_rate_count = 0;
static BOOL g_catalog_multi = NO;

static id<PreviewDisplay> create_display(PreviewClasses classes, const Geometry *geometries,
                                        size_t count, unsigned fps, BOOL multi, BOOL hidpi) {
    id<PreviewDescriptor> descriptor = [[classes.descriptor alloc] init];
    if (descriptor == nil) return nil;
    [descriptor setQueue:dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0)];
    [descriptor setName:@"PiuLink Virtual Display"];
    // Stable product identity plus a new serial for each owned display.
    [descriptor setVendorID:0x504c];
    [descriptor setProductID:1];
    unsigned serial = 1 + arc4random_uniform(UINT32_MAX - 1);
    [descriptor setSerialNum:serial];
    if (class_getInstanceMethod(classes.descriptor, @selector(setSerialNumber:)) != NULL) {
        [descriptor setSerialNumber:serial];
    }
    Geometry maximum = geometries[0];
    for (size_t i = 1; i < count; ++i) {
        if (geometries[i].width > maximum.width) maximum.width = geometries[i].width;
        if (geometries[i].height > maximum.height) maximum.height = geometries[i].height;
    }
    // Pre-allocate a symmetric 7680x7680 pixel envelope so landscape 8K
    // (7680x4320), portrait 8K (4320x7680), and 4K+ portrait HiDPI resizes
    // never get truncated by a 4320px vertical ceiling.
    unsigned max_pixels_w = hidpi ? (maximum.width * 2u) : maximum.width;
    unsigned max_pixels_h = hidpi ? (maximum.height * 2u) : maximum.height;
    if (max_pixels_w < 7680u) max_pixels_w = 7680u;
    if (max_pixels_h < 7680u) max_pixels_h = 7680u;
    if (max_pixels_w > 7680u) max_pixels_w = 7680u;
    if (max_pixels_h > 7680u) max_pixels_h = 7680u;
    [descriptor setMaxPixelsWide:max_pixels_w];
    [descriptor setMaxPixelsHigh:max_pixels_h];
    // Use Retina-density physical dimensions (~218 PPI, matching Apple Studio
    // Display) and enable settings.hiDPI=1 at creation so WindowServer always
    // synthesizes 2x HiDPI modes alongside 1x native modes on macOS 15.
    [descriptor setSizeInMillimeters:CGSizeMake(geometries[0].width * 25.4 / 218.0,
                                                 geometries[0].height * 25.4 / 218.0)];
    [descriptor setWhitePoint:CGPointMake(0.3127, 0.3290)];
    [descriptor setRedPrimary:CGPointMake(0.6400, 0.3300)];
    [descriptor setGreenPrimary:CGPointMake(0.3000, 0.6000)];
    [descriptor setBluePrimary:CGPointMake(0.1500, 0.0600)];

    id<PreviewSettings> settings = [[classes.settings alloc] init];
    if (settings == nil) return nil;
    unsigned rates[5];
    size_t rate_count = display_refresh_rates(fps, multi, rates);
    NSMutableArray *modes = [NSMutableArray arrayWithCapacity:count * rate_count];
    for (size_t i = 0; i < count; ++i) {
        for (size_t r = 0; r < rate_count; ++r) {
            id<PreviewMode> mode = [(id<PreviewMode>)[classes.mode alloc] initWithWidth:geometries[i].width
                                                                             height:geometries[i].height refreshRate:rates[r]];
            if (mode == nil) return nil;
            [modes addObject:mode];
        }
    }
    (void)hidpi;
    [settings setHiDPI:1u];
    [settings setModes:modes];
    if (!desktop_available() || !host_pipe_open()) return nil;
    id<PreviewDisplay> display = [(id<PreviewDisplay>)[classes.display alloc] initWithDescriptor:descriptor];
    if (display == nil || ![display applySettings:settings]) return nil;

    // Remember the registered mode catalog so subsequent in-place resizes keep
    // all existing modes while placing the new target mode first.
    g_catalog_count = count < kModeCapacity ? count : kModeCapacity;
    g_builtin_count = g_catalog_count;
    for (size_t i = 0; i < g_catalog_count; ++i) {
        g_catalog_geometries[i] = geometries[i];
    }
    g_catalog_rate_count = rate_count < 5 ? rate_count : 5;
    for (size_t r = 0; r < g_catalog_rate_count; ++r) {
        g_catalog_rates[r] = rates[r];
    }
    g_catalog_multi = multi;
    return display;
}

static volatile uint32_t g_reconfig_generation = 0;

static void display_reconfig_callback(CGDirectDisplayID display,
                                      CGDisplayChangeSummaryFlags flags,
                                      void *user_info) {
    (void)display;
    (void)flags;
    (void)user_info;
    __atomic_add_fetch(&g_reconfig_generation, 1, __ATOMIC_RELAXED);
}

static void wait_with_runloop(uint64_t duration_ns) {
    uint64_t start = clock_gettime_nsec_np(CLOCK_MONOTONIC);
    CFRunLoopRunInMode(kCFRunLoopDefaultMode, (double)duration_ns / 1000000000.0, false);
    uint64_t elapsed = clock_gettime_nsec_np(CLOCK_MONOTONIC) - start;
    if (elapsed < duration_ns) {
        uint64_t remaining = duration_ns - elapsed;
        struct timespec delay = {
            .tv_sec = (time_t)(remaining / 1000000000ULL),
            .tv_nsec = (long)(remaining % 1000000000ULL),
        };
        nanosleep(&delay, NULL);
    }
}

static int fail(const char *message) {
    fprintf(stderr, "PiuLink virtual display: %s\n", message);
    return 1;
}

static BOOL activate_matching_mode(CGDirectDisplayID display, Geometry target, unsigned fps, BOOL hidpi) {
    NSDictionary *options = @{
        (__bridge NSString *)kCGDisplayShowDuplicateLowResolutionModes: @YES
    };
    CFArrayRef modes = CGDisplayCopyAllDisplayModes(display, (__bridge CFDictionaryRef)options);
    if (modes == NULL) {
        modes = CGDisplayCopyAllDisplayModes(display, NULL);
    }
    if (modes == NULL) return NO;
    CGDisplayModeRef best = NULL;
    double best_fps_diff = 1e9;
    size_t want_pw = hidpi ? (size_t)target.width * 2 : (size_t)target.width;
    size_t want_ph = hidpi ? (size_t)target.height * 2 : (size_t)target.height;
    for (CFIndex i = 0; i < CFArrayGetCount(modes); ++i) {
        CGDisplayModeRef m = (CGDisplayModeRef)CFArrayGetValueAtIndex(modes, i);
        if (!CGDisplayModeIsUsableForDesktopGUI(m)) continue;
        size_t w = CGDisplayModeGetWidth(m);
        size_t h = CGDisplayModeGetHeight(m);
        size_t pw = CGDisplayModeGetPixelWidth(m);
        size_t ph = CGDisplayModeGetPixelHeight(m);
        if (w != target.width || h != target.height || pw != want_pw || ph != want_ph) {
            continue;
        }
        double refresh = CGDisplayModeGetRefreshRate(m);
        double diff = (fps == 0 || refresh <= 0.01) ? 0.0 : fabs(refresh - (double)fps);
        if (best == NULL || diff < best_fps_diff) {
            best = m;
            best_fps_diff = diff;
        }
    }
    BOOL ok = NO;
    if (best != NULL) {
        // Use kCGConfigureForSession (not CGDisplaySetDisplayMode, which is
        // app-only and reverts when the --activate-mode observer exits).
        CGDisplayConfigRef cfg = NULL;
        if (CGBeginDisplayConfiguration(&cfg) == kCGErrorSuccess && cfg != NULL) {
            if (CGConfigureDisplayWithDisplayMode(cfg, display, best, NULL) == kCGErrorSuccess) {
                ok = (CGCompleteDisplayConfiguration(cfg, kCGConfigureForSession) == kCGErrorSuccess);
            } else {
                CGCancelDisplayConfiguration(cfg);
            }
        }
    }
    CFRelease(modes);
    return ok;
}

static BOOL display_mode_matches(CGDirectDisplayID display, Geometry target, BOOL hidpi,
                                 size_t *out_w, size_t *out_h,
                                 size_t *out_pw, size_t *out_ph) {
    size_t w = CGDisplayPixelsWide(display);
    size_t h = CGDisplayPixelsHigh(display);
    size_t pw = w;
    size_t ph = h;
    CGDisplayModeRef mode = CGDisplayCopyDisplayMode(display);
    if (mode != NULL) {
        size_t mw = CGDisplayModeGetWidth(mode);
        size_t mh = CGDisplayModeGetHeight(mode);
        size_t mpw = CGDisplayModeGetPixelWidth(mode);
        size_t mph = CGDisplayModeGetPixelHeight(mode);
        if (mw > 0 && mh > 0) {
            w = mw;
            h = mh;
        }
        if (mpw > 0 && mph > 0) {
            pw = mpw;
            ph = mph;
        }
        CGDisplayModeRelease(mode);
    }
    if (out_w != NULL) *out_w = w;
    if (out_h != NULL) *out_h = h;
    if (out_pw != NULL) *out_pw = pw;
    if (out_ph != NULL) *out_ph = ph;
    if (hidpi) {
        return w == target.width && h == target.height &&
               pw == (size_t)target.width * 2 && ph == (size_t)target.height * 2;
    }
    return w == target.width && h == target.height &&
           pw == target.width && ph == target.height;
}

static BOOL activate_mode_from_observer(CGDirectDisplayID display, Geometry target,
                                        unsigned fps, BOOL hidpi,
                                        size_t *out_w, size_t *out_h,
                                        size_t *out_pw, size_t *out_ph) {
    // An independent process avoids any stale in-process Quartz mode cache
    // after CGVirtualDisplay::applySettings: updates WindowServer's mode list.
    uint32_t path_size = 0;
    _NSGetExecutablePath(NULL, &path_size);
    if (path_size == 0 || path_size > 4096) return NO;
    char *raw_path = calloc(path_size, 1);
    if (!raw_path) return NO;
    NSURL *executable = nil;
    if (_NSGetExecutablePath(raw_path, &path_size) == 0) {
        NSString *ns_path = [NSString stringWithUTF8String:raw_path];
        if (ns_path) executable = [NSURL fileURLWithPath:ns_path];
    }
    free(raw_path);
    if (executable == nil) return NO;

    NSPipe *pipe = [NSPipe pipe];
    NSTask *observer = [[NSTask alloc] init];
    observer.executableURL = executable;
    observer.arguments = @[
        @"--activate-mode",
        @(display).stringValue,
        @(target.width).stringValue,
        @(target.height).stringValue,
        @(fps).stringValue,
        hidpi ? @"1" : @"0",
    ];
    observer.standardInput = NSFileHandle.fileHandleWithNullDevice;
    observer.standardOutput = pipe;
    observer.standardError = NSFileHandle.fileHandleWithNullDevice;
    if (![observer launchAndReturnError:NULL]) return NO;
    [pipe.fileHandleForWriting closeFile];

    for (unsigned attempt = 0; attempt < 150; ++attempt) {
        if (!observer.running) break;
        wait_with_runloop(10000000ULL);
    }
    if (observer.running) {
        kill(observer.processIdentifier, SIGKILL);
        [observer waitUntilExit];
        return NO;
    }
    NSData *data = [pipe.fileHandleForReading readDataToEndOfFile];
    if (data.length > 0) {
        NSString *text = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
        if (text != nil) {
            char status[16] = {0};
            unsigned long w = 0, h = 0, pw = 0, ph = 0;
            if (sscanf(text.UTF8String, "%15s %lu %lu %lu %lu", status, &w, &h, &pw, &ph) == 5) {
                if (out_w != NULL) *out_w = (size_t)w;
                if (out_h != NULL) *out_h = (size_t)h;
                if (out_pw != NULL) *out_pw = (size_t)pw;
                if (out_ph != NULL) *out_ph = (size_t)ph;
                size_t want_pw = hidpi ? (size_t)target.width * 2 : (size_t)target.width;
                size_t want_ph = hidpi ? (size_t)target.height * 2 : (size_t)target.height;
                if (observer.terminationStatus == 0 && strcmp(status, "MATCHED") == 0 &&
                    w == target.width && h == target.height &&
                    pw == want_pw && ph == want_ph) {
                    return YES;
                }
            }
        }
    }
    return NO;
}

static BOOL matches_mode(CGDisplayModeRef mode, Geometry geometry, unsigned fps) {
    if (mode == NULL || !CGDisplayModeIsUsableForDesktopGUI(mode)) return NO;
    size_t w = CGDisplayModeGetWidth(mode);
    size_t h = CGDisplayModeGetHeight(mode);
    size_t pw = CGDisplayModeGetPixelWidth(mode);
    size_t ph = CGDisplayModeGetPixelHeight(mode);
    double refresh = CGDisplayModeGetRefreshRate(mode);
    BOOL logical_ok = (w == geometry.width && h == geometry.height)
        && ((pw == geometry.width && ph == geometry.height)
            || (pw == (size_t)geometry.width * 2 && ph == (size_t)geometry.height * 2));
    BOOL backing_ok = (pw == geometry.width && ph == geometry.height)
        && ((w == geometry.width && h == geometry.height)
            || (w * 2 == geometry.width && h * 2 == geometry.height));
    BOOL size_ok = logical_ok || backing_ok;
    // macOS WindowServer often activates the highest registered refresh rate
    // (e.g. 120 Hz) even when the descriptor listed 60 Hz first; treat 0 Hz,
    // requested fps, or any registered refresh rate as valid.
    BOOL refresh_ok = fps == 0 || refresh <= 0.01 || fabs(refresh - (double)fps) <= 1.0;
    return size_ok && refresh_ok;
}

static BOOL mode_id_matches(CFArrayRef modes, int32_t id, Geometry geometry, unsigned fps) {
    BOOL found = NO;
    for (CFIndex i = 0; i < CFArrayGetCount(modes); ++i) {
        CGDisplayModeRef entry = (CGDisplayModeRef)CFArrayGetValueAtIndex(modes, i);
        if (CGDisplayModeGetIODisplayModeID(entry) != id) continue;
        if (!matches_mode(entry, geometry, fps)) return NO;
        found = YES;
    }
    return found;
}

static BOOL verified_catalog(CGDirectDisplayID display, Geometry initial, unsigned fps) {
    (void)fps;
    if (!desktop_available() || CGDisplayIsActive(display) != 1 || CGDisplayIsInMirrorSet(display)) return NO;
    CGDisplayModeRef current = CGDisplayCopyDisplayMode(display);
    if (current == NULL) return NO;
    // WindowServer on Apple Silicon may automatically select 120 Hz when both
    // 60 Hz and 120 Hz are registered; verify the geometry matches rather than
    // rejecting the entire multi-mode virtual display over refresh-rate choice.
    BOOL matches = matches_mode(current, initial, 0);
    int32_t current_id = CGDisplayModeGetIODisplayModeID(current);
    CGDisplayModeRelease(current);
    if (!matches) return NO;

    NSDictionary *options = @{
        (__bridge NSString *)kCGDisplayShowDuplicateLowResolutionModes: @YES
    };
    CFArrayRef observed = CGDisplayCopyAllDisplayModes(display, (__bridge CFDictionaryRef)options);
    if (observed == NULL) {
        observed = CGDisplayCopyAllDisplayModes(display, NULL);
    }
    if (observed == NULL) return NO;
    if (CFArrayGetCount(observed) > 512 || !mode_id_matches(observed, current_id, initial, 0)) {
        CFRelease(observed);
        return NO;
    }
    Geometry choices[kModeCapacity];
    size_t count = display_modes(initial, YES, choices);
    BOOL alternate = NO;
    for (CFIndex i = 0; i < CFArrayGetCount(observed) && !alternate; ++i) {
        CGDisplayModeRef candidate = (CGDisplayModeRef)CFArrayGetValueAtIndex(observed, i);
        int32_t candidate_id = CGDisplayModeGetIODisplayModeID(candidate);
        if (candidate_id == current_id) continue;
        for (size_t j = 1; j < count; ++j) {
            if (matches_mode(candidate, choices[j], 0) && mode_id_matches(observed, candidate_id, choices[j], 0)) {
                alternate = YES;
                break;
            }
        }
    }
    CFRelease(observed);
    return alternate;
}

static BOOL check_from_observer(CGDirectDisplayID display, Geometry initial, unsigned fps) {
    // The creating process can have a stale Quartz mode cache for its new
    // display. An independent process verifies the actual WindowServer modes.
    uint32_t path_size = 0;
    _NSGetExecutablePath(NULL, &path_size);
    if (path_size == 0 || path_size > 4096) return NO;
    char *raw_path = calloc(path_size, 1);
    if (!raw_path) return NO;
    NSURL *executable = nil;
    if (_NSGetExecutablePath(raw_path, &path_size) == 0) {
        NSString *ns_path = [NSString stringWithUTF8String:raw_path];
        if (ns_path) executable = [NSURL fileURLWithPath:ns_path];
    }
    free(raw_path);
    if (executable == nil) return NO;
    NSTask *observer = [[NSTask alloc] init];
    observer.executableURL = executable;
    observer.arguments = @[@"--verify-multi", @(display).stringValue, @(initial.width).stringValue,
                           @(initial.height).stringValue, @(fps).stringValue];
    observer.standardInput = NSFileHandle.fileHandleWithNullDevice;
    observer.standardOutput = NSFileHandle.fileHandleWithNullDevice;
    observer.standardError = NSFileHandle.fileHandleWithNullDevice;
    if (![observer launchAndReturnError:NULL]) return NO;
    for (unsigned attempt = 0; attempt < 100; ++attempt) {
        if (!host_pipe_open() || !desktop_available()) break;
        if (!observer.running) return observer.terminationStatus == 0;
        const struct timespec delay = {.tv_sec = 0, .tv_nsec = 25000000};
        nanosleep(&delay, NULL);
    }
    if (observer.running) kill(observer.processIdentifier, SIGKILL);
    return NO;
}

bool piulink_virtual_display_update_mode(
    void *display_handle,
    uint32_t width,
    uint32_t height,
    double refresh_rate,
    uint32_t hidpi
) {
    if (display_handle == NULL) return false;
    if (width < 240 || width > 7680 || height < 240 || height > 7680 || (width % 2) != 0 || (height % 2) != 0) {
        return false;
    }
    if (!isfinite(refresh_rate) || refresh_rate < 15.0 || refresh_rate > 240.0) {
        return false;
    }
    // CoreGraphics CGVirtualDisplayMode dimensions specify backing pixels; for
    // 2x HiDPI logical WxH, WindowServer requires a (2*W)x(2*H) backing mode
    // inside the 7680x7680 descriptor envelope with settings.hiDPI = 1.
    uint32_t backing_w = hidpi ? (width * 2u) : width;
    uint32_t backing_h = hidpi ? (height * 2u) : height;
    if (backing_w > 7680u || backing_h > 7680u) {
        return false;
    }
    @autoreleasepool {
        PreviewClasses classes;
        if (!load_classes(&classes)) return false;
        id<PreviewDisplay> display = (__bridge id<PreviewDisplay>)display_handle;
        id<PreviewSettings> settings = [[classes.settings alloc] init];
        if (settings == nil) return false;
        id<PreviewMode> primary = [(id<PreviewMode>)[classes.mode alloc]
            initWithWidth:backing_w height:backing_h refreshRate:refresh_rate];
        if (primary == nil) return false;
        NSMutableArray *modes = [NSMutableArray arrayWithObject:primary];
        if (hidpi) {
            // Also register the logical (1x) dimensions alongside the 2x
            // backing dimensions so WindowServer synthesizes WxH@2x (2W x 2H
            // backing pixels) under settings.hiDPI = 1.
            id<PreviewMode> logical_mode = [(id<PreviewMode>)[classes.mode alloc]
                initWithWidth:width height:height refreshRate:refresh_rate];
            if (logical_mode != nil) {
                [modes addObject:logical_mode];
            }
        }
        Geometry logical_target = {.width = width, .height = height};
        Geometry fallback_geometries[kModeCapacity];
        const Geometry *catalog = g_catalog_geometries;
        size_t catalog_count = g_catalog_count;
        unsigned fallback_rates[5];
        const unsigned *rates = g_catalog_rates;
        size_t rate_count = g_catalog_rate_count;
        if (catalog_count == 0) {
            catalog_count = display_modes(logical_target, YES, fallback_geometries);
            catalog = fallback_geometries;
            rate_count = display_refresh_rates((unsigned)llround(refresh_rate), YES, fallback_rates);
            rates = fallback_rates;
        }
        for (size_t i = 0; i < catalog_count; ++i) {
            for (size_t r = 0; r < rate_count; ++r) {
                if ((catalog[i].width == backing_w && catalog[i].height == backing_h &&
                     fabs((double)rates[r] - refresh_rate) <= 0.01) ||
                    (hidpi && catalog[i].width == width && catalog[i].height == height &&
                     fabs((double)rates[r] - refresh_rate) <= 0.01)) {
                    continue;
                }
                id<PreviewMode> extra = [(id<PreviewMode>)[classes.mode alloc]
                    initWithWidth:catalog[i].width height:catalog[i].height refreshRate:(double)rates[r]];
                if (extra != nil) {
                    [modes addObject:extra];
                }
            }
        }
        // Keep hiDPI=1 enabled permanently so WindowServer retains 2x Retina
        // mode synthesis; LoDPI vs HiDPI is selected via kCGConfigureForSession.
        [settings setHiDPI:1u];
        [settings setModes:modes];
        if (![display applySettings:settings]) {
            return false;
        }
        remember_logical_geometry(logical_target);
        unsigned rounded_fps = (unsigned)llround(refresh_rate);
        BOOL rate_known = NO;
        for (size_t r = 0; r < g_catalog_rate_count; ++r) {
            if (g_catalog_rates[r] == rounded_fps) {
                rate_known = YES;
                break;
            }
        }
        if (!rate_known && g_catalog_rate_count < 5) {
            g_catalog_rates[g_catalog_rate_count++] = rounded_fps;
        }
        return true;
    }
}

static void handle_resize_command(id<PreviewDisplay> display, CGDirectDisplayID display_id, const char *line) {
    unsigned width = 0, height = 0, fps = 0, hidpi = 0;
    int parsed = sscanf(line, "RESIZE %u %u %u %u", &width, &height, &fps, &hidpi);
    if (parsed < 3) {
        printf("ERROR invalid_command\n");
        fflush(stdout);
        return;
    }
    if (parsed == 3) {
        hidpi = 0;
    }
    if (width % 2 != 0 || height % 2 != 0 ||
        !((width >= 320 && width <= 7680 && height >= 240 && height <= 4320) ||
          (width >= 240 && width <= 4320 && height >= 320 && height <= 7680)) ||
        fps < 24 || fps > 240) {
        printf("ERROR invalid_display_mode\n");
        fflush(stdout);
        return;
    }
    if (hidpi && (width > 3840 || height > 3840)) {
        printf("ERROR hidpi_unsupported\n");
        fflush(stdout);
        return;
    }
    if (!desktop_available()) {
        printf("ERROR desktop_unavailable\n");
        fflush(stdout);
        return;
    }
    if (!piulink_virtual_display_update_mode((__bridge void *)display, width, height, (double)fps, hidpi)) {
        printf("ERROR apply_settings_failed\n");
        fflush(stdout);
        return;
    }
    // Give WindowServer a brief head start to process applySettings: before
    // querying or activating the updated mode.
    wait_with_runloop(50000000ULL);
    BOOL matched = NO;
    BOOL want_hidpi = (hidpi != 0);
    size_t actual_w = 0, actual_h = 0, actual_pw = 0, actual_ph = 0;
    Geometry target = {.width = width, .height = height};
    for (unsigned attempt = 0; attempt < 100; ++attempt) {
        @autoreleasepool {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.0, false);
            if (CGDisplayIsOnline(display_id) == 1 && CGDisplayIsActive(display_id) == 1) {
                if (display_mode_matches(display_id, target, want_hidpi,
                                         &actual_w, &actual_h, &actual_pw, &actual_ph)) {
                    matched = YES;
                    break;
                }
                if (attempt == 0 || attempt % 4 == 0) {
                    if (activate_matching_mode(display_id, target, fps, want_hidpi) &&
                        display_mode_matches(display_id, target, want_hidpi,
                                             &actual_w, &actual_h, &actual_pw, &actual_ph)) {
                        matched = YES;
                        break;
                    }
                }
                if (attempt % 8 == 4) {
                    if (activate_mode_from_observer(display_id, target, fps, want_hidpi,
                                                    &actual_w, &actual_h, &actual_pw, &actual_ph)) {
                        matched = YES;
                        break;
                    }
                }
            }
            wait_with_runloop(25000000ULL);
        }
    }
    if (!matched) {
        // Query from a fresh process so the reported error geometry is never
        // a stale in-process Quartz cache value, and give activation one last try.
        if (activate_mode_from_observer(display_id, target, fps, want_hidpi,
                                        &actual_w, &actual_h, &actual_pw, &actual_ph)) {
            matched = YES;
        }
    }
    if (!matched) {
        printf("ERROR resize_timeout %zu %zu\n", actual_w, actual_h);
        fflush(stdout);
        return;
    }
    printf("RESIZED %u %u %u %u\n", width, height, fps, want_hidpi ? 1u : 0u);
    fflush(stdout);
}

static int hold_display(id<PreviewDisplay> display_obj, CGDirectDisplayID display, BOOL multi) {
    uint64_t inactive_since = 0;
    char cmd_buf[256];
    size_t cmd_len = 0;
    for (;;) {
        @autoreleasepool {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.0, false);
            struct pollfd pipe = {.fd = STDIN_FILENO, .events = POLLIN};
            int ready = poll(&pipe, 1, 100);
            if (ready < 0 && errno != EINTR) return fail("Host pipe failed.");
            if (ready > 0 && (pipe.revents & (POLLHUP | POLLERR | POLLNVAL)) != 0) return 0;
            if (ready > 0 && (pipe.revents & POLLIN) != 0) {
                char bytes[256];
                ssize_t count = read(STDIN_FILENO, bytes, sizeof(bytes));
                if (count == 0) return 0;
                if (count < 0 && errno != EINTR) return fail("Host pipe failed.");
                for (ssize_t i = 0; i < count; ++i) {
                    char ch = bytes[i];
                    if (ch == '\n' || ch == '\r') {
                        if (cmd_len > 0) {
                            cmd_buf[cmd_len] = '\0';
                            if (strncmp(cmd_buf, "RESIZE ", 7) == 0) {
                                handle_resize_command(display_obj, display, cmd_buf);
                            }
                            cmd_len = 0;
                        }
                    } else if (cmd_len + 1 < sizeof(cmd_buf)) {
                        cmd_buf[cmd_len++] = ch;
                    }
                }
            }
            if (!desktop_available() || (multi && CGDisplayIsInMirrorSet(display))) {
                return fail("The interactive desktop is no longer available.");
            }
            if (CGDisplayIsActive(display) == 1) {
                inactive_since = 0;
            } else {
                uint64_t now = clock_gettime_nsec_np(CLOCK_MONOTONIC);
                if (inactive_since == 0) inactive_since = now;
                // Allow a 2.5s grace window across both single-mode and multi-mode
                // displays so transient WindowServer reconfigurations do not tear
                // down the virtual display mid-stream.
                if (now - inactive_since >= 2500000000ULL) {
                    return fail("The virtual display is no longer active.");
                }
            }
        }
    }
}

static int run(int argc, const char **argv) {
    PreviewClasses classes;
    if (argc == 2 && strcmp(argv[1], "--check") == 0) {
        // The probe invokes no private methods and registers no display.
        const char *reason = desktop_unavailable_reason();
        if (reason == NULL && !load_classes(&classes)) reason = "virtual_display_unsupported";
        if (reason != NULL) printf("{\"available\":false,\"reason\":\"%s\"}\n", reason);
        else puts("{\"available\":true}");
        return 0;
    }
    Geometry initial;
    unsigned fps;
    if (argc == 6 && strcmp(argv[1], "--verify-multi") == 0) {
        unsigned display;
        if (!parse_decimal(argv[2], UINT32_MAX, &display) || display == 0 ||
            !parse_geometry(argv[3], argv[4], argv[5], &initial, &fps)) return 1;
        for (unsigned attempt = 0; attempt < 100 && desktop_available(); ++attempt) {
            if (verified_catalog(display, initial, fps)) return 0;
            const struct timespec delay = {.tv_sec = 0, .tv_nsec = 25000000};
            nanosleep(&delay, NULL);
        }
        return 1;
    }
    if (argc == 7 && strcmp(argv[1], "--activate-mode") == 0) {
        unsigned display = 0, hidpi_val = 0;
        if (!parse_decimal(argv[2], UINT32_MAX, &display) || display == 0 ||
            !parse_geometry(argv[3], argv[4], argv[5], &initial, &fps) ||
            !parse_decimal(argv[6], 1, &hidpi_val)) {
            return 1;
        }
        BOOL want_hidpi = (hidpi_val != 0);
        size_t w = 0, h = 0, pw = 0, ph = 0;
        if (CGDisplayIsOnline(display) == 1 && CGDisplayIsActive(display) == 1) {
            if (display_mode_matches(display, initial, want_hidpi, &w, &h, &pw, &ph)) {
                printf("MATCHED %zu %zu %zu %zu\n", w, h, pw, ph);
                fflush(stdout);
                return 0;
            }
            if (activate_matching_mode(display, initial, fps, want_hidpi)) {
                wait_with_runloop(25000000ULL);
                if (display_mode_matches(display, initial, want_hidpi, &w, &h, &pw, &ph)) {
                    printf("MATCHED %zu %zu %zu %zu\n", w, h, pw, ph);
                    fflush(stdout);
                    return 0;
                }
            } else {
                display_mode_matches(display, initial, want_hidpi, &w, &h, &pw, &ph);
            }
        }
        printf("MISMATCH %zu %zu %zu %zu\n", w, h, pw, ph);
        fflush(stdout);
        return 1;
    }
    BOOL multi = argc == 5 && strcmp(argv[1], "--create-multi") == 0;
    if (argc != 5 || (!multi && strcmp(argv[1], "--create") != 0) ||
        !parse_geometry(argv[2], argv[3], argv[4], &initial, &fps)) {
        return fail("Usage: PiuLinkVirtualDisplay --check | --create WIDTH HEIGHT FPS | --create-multi WIDTH HEIGHT FPS");
    }
    Geometry geometries[kModeCapacity];
    size_t mode_count = display_modes(initial, multi, geometries);
    if (multi && mode_count < 2) return fail("No compatible alternate display mode.");
    if (!host_pipe_open()) return fail("A live Host stdin pipe is required.");
    if (!desktop_available() || !load_classes(&classes)) return fail("Virtual display preview is unavailable.");

    CGDisplayRegisterReconfigurationCallback(display_reconfig_callback, NULL);

    CGDirectDisplayID last_id = 0;
    BOOL last_online = NO;
    BOOL last_active = NO;
    BOOL last_mirror = NO;
    size_t last_w = 0, last_h = 0, last_pw = 0, last_ph = 0;
    const unsigned max_create_attempts = 3;
    for (unsigned create_attempt = 0; create_attempt < max_create_attempts; ++create_attempt) {
        BOOL retry_after_settle = NO;
        @autoreleasepool {
            if (!host_pipe_open()) return 0;
            if (!desktop_available()) return fail("The interactive desktop is no longer available.");

            CGDirectDisplayID before[64];
            uint32_t count = 0;
            if (CGGetOnlineDisplayList(64, before, &count) != kCGErrorSuccess || count >= 64) {
                if (create_attempt + 1 < max_create_attempts) {
                    retry_after_settle = YES;
                } else {
                    return fail("The existing display topology could not be read.");
                }
            } else {
                __attribute__((objc_precise_lifetime))
                id<PreviewDisplay> display = create_display(classes, geometries, mode_count, fps, multi, NO);
                if (display == nil) {
                    if (create_attempt + 1 < max_create_attempts) {
                        retry_after_settle = YES;
                    } else {
                        return fail("The system rejected the virtual display.");
                    }
                } else {
                    CGDirectDisplayID id = [display displayID];
                    last_id = id;
                    BOOL duplicate_id = NO;
                    for (uint32_t i = 0; i < count; ++i) {
                        if (before[i] == id) {
                            duplicate_id = YES;
                            break;
                        }
                    }
                    if (id == 0 || duplicate_id) {
                        display = nil;
                        if (create_attempt + 1 < max_create_attempts) {
                            retry_after_settle = YES;
                        } else {
                            return fail(id == 0 ? "The system did not assign a display ID."
                                                : "The virtual display ID already existed.");
                        }
                    } else {
                        last_online = NO;
                        last_active = NO;
                        last_mirror = NO;
                        last_w = last_h = last_pw = last_ph = 0;
                        const unsigned max_wait_attempts = (create_attempt == 0) ? 60 : 80;
                        for (unsigned attempt = 0; attempt < max_wait_attempts; ++attempt) {
                            @autoreleasepool {
                                if (!host_pipe_open()) return 0;
                                if (!desktop_available()) return fail("The interactive desktop is no longer available.");
                                CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.0, false);
                                last_online = (CGDisplayIsOnline(id) == 1);
                                last_active = (CGDisplayIsActive(id) == 1);
                                last_mirror = (CGDisplayIsInMirrorSet(id) == 1);
                                BOOL geometry_ok = display_mode_matches(id, initial, NO, &last_w, &last_h, &last_pw, &last_ph);
                                // macOS WindowServer may initially activate a synthesized lower-resolution
                                // mode (e.g. 1920x1080) even when 3840x2160 is registered and usable;
                                // explicitly switch the display to the requested mode when online & active.
                                if (last_online && last_active && !geometry_ok) {
                                    if (attempt == 0 || attempt % 4 == 0) {
                                        if (activate_matching_mode(id, initial, fps, NO)) {
                                            geometry_ok = display_mode_matches(id, initial, NO, &last_w, &last_h, &last_pw, &last_ph);
                                        }
                                    }
                                    if (!geometry_ok && attempt % 8 == 4) {
                                        geometry_ok = activate_mode_from_observer(id, initial, fps, NO,
                                                                                  &last_w, &last_h, &last_pw, &last_ph);
                                    }
                                }
                                if (last_online && last_active && geometry_ok) {
                                    if (multi && !check_from_observer(id, initial, fps)) {
                                        return fail("The system could not verify the current and alternate virtual display modes.");
                                    }
                                    if (!host_pipe_open()) return 0;
                                    if (multi && (!desktop_available() || CGDisplayIsOnline(id) != 1 ||
                                                  CGDisplayIsActive(id) != 1 || CGDisplayIsInMirrorSet(id) ||
                                                  !display_mode_matches(id, initial, NO, NULL, NULL, NULL, NULL))) {
                                        return fail("The verified virtual display changed before it was ready.");
                                    }
                                    if (printf("READY %u\n", id) < 0 || fflush(stdout) != 0) {
                                        return fail("The Host closed its status pipe.");
                                    }
                                    return hold_display(display, id, multi);
                                }
                                // Back-to-back creation immediately after teardown can race with
                                // WindowServer's async teardown and leave the new display stuck
                                // offline; tear down and retry after a brief settle window.
                                if (create_attempt + 1 < max_create_attempts &&
                                    attempt >= 40 && !last_online && !last_active) {
                                    break;
                                }
                                wait_with_runloop(25000000ULL);
                            }
                        }
                        display = nil;
                        if (create_attempt + 1 < max_create_attempts) {
                            retry_after_settle = YES;
                        }
                    }
                }
            }
        }
        // The autoreleasepool above has drained so any failed CGVirtualDisplay
        // object is deallocated before waiting for WindowServer to settle.
        if (retry_after_settle) {
            wait_with_runloop(600000000ULL);
        }
    }
    char detail[256];
    snprintf(detail, sizeof(detail),
             "The virtual display %u did not become ready for %ux%u@%u "
             "(online=%d active=%d mirror=%d logical=%zux%zu backing=%zux%zu).",
             last_id, initial.width, initial.height, fps,
             last_online ? 1 : 0, last_active ? 1 : 0, last_mirror ? 1 : 0,
             last_w, last_h, last_pw, last_ph);
    return fail(detail);
}

int main(int argc, const char **argv) {
    signal(SIGPIPE, SIG_IGN);
    @autoreleasepool {
        @try {
            return run(argc, argv);
        } @catch (__unused NSException *exception) {
            if (argc == 2 && strcmp(argv[1], "--check") == 0) {
                puts("{\"available\":false}");
                return 0;
            }
            return fail("The local preview API did not complete.");
        }
    }
}
