// Local-preview bridge for CoreGraphics' undocumented virtual display API.
// The display exists only while this helper keeps its one native object alive.
#import <Foundation/Foundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <objc/runtime.h>
#include <errno.h>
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

static BOOL desktop_available(void) {
    NSDictionary *session = CFBridgingRelease(CGSessionCopyCurrentDictionary());
    id on_console = session[(__bridge NSString *)kCGSessionOnConsoleKey];
    id login_done = session[(__bridge NSString *)kCGSessionLoginDoneKey];
    id user = session[(__bridge NSString *)kCGSessionUserIDKey];
    if (!boolean_value(on_console, YES) || !boolean_value(login_done, YES) ||
        ![user isKindOfClass:[NSNumber class]] || [user unsignedLongValue] != geteuid()) {
        return NO;
    }
    id locked = session[@"CGSSessionScreenIsLocked"];
    if (locked != nil && !boolean_value(locked, NO)) return NO;

    uint32_t active = 0;
    if (CGGetActiveDisplayList(0, NULL, &active) != kCGErrorSuccess) return NO;
    // Some systems omit the lock marker while unlocked. When there is also
    // no drawable desktop, the process cannot safely assume it is unlocked.
    return locked != nil || active != 0;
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

static id<PreviewDisplay> create_display(PreviewClasses classes, unsigned width, unsigned height, unsigned fps) {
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
    [descriptor setMaxPixelsWide:width];
    [descriptor setMaxPixelsHigh:height];
    [descriptor setSizeInMillimeters:CGSizeMake(width * 25.4 / 110.0, height * 25.4 / 110.0)];
    [descriptor setWhitePoint:CGPointMake(0.3127, 0.3290)];
    [descriptor setRedPrimary:CGPointMake(0.6400, 0.3300)];
    [descriptor setGreenPrimary:CGPointMake(0.3000, 0.6000)];
    [descriptor setBluePrimary:CGPointMake(0.1500, 0.0600)];

    id<PreviewSettings> settings = [[classes.settings alloc] init];
    id<PreviewMode> mode = [(id<PreviewMode>)[classes.mode alloc] initWithWidth:width height:height refreshRate:fps];
    if (settings == nil || mode == nil) return nil;
    [settings setHiDPI:0];
    [settings setModes:@[mode]];
    if (!desktop_available() || !host_pipe_open()) return nil;
    id<PreviewDisplay> display = [(id<PreviewDisplay>)[classes.display alloc] initWithDescriptor:descriptor];
    if (display == nil || ![display applySettings:settings]) return nil;
    return display;
}

static int fail(const char *message) {
    fprintf(stderr, "PiuLink virtual display: %s\n", message);
    return 1;
}

static int hold_display(CGDirectDisplayID display) {
    for (;;) {
        @autoreleasepool {
            struct pollfd pipe = {.fd = STDIN_FILENO, .events = POLLIN};
            int ready = poll(&pipe, 1, 100);
            if (ready < 0 && errno != EINTR) return fail("Host pipe failed.");
            if (ready > 0 && (pipe.revents & (POLLHUP | POLLERR | POLLNVAL)) != 0) return 0;
            if (ready > 0 && (pipe.revents & POLLIN) != 0) {
                char bytes[256];
                ssize_t count = read(STDIN_FILENO, bytes, sizeof(bytes));
                if (count == 0) return 0;
                if (count < 0 && errno != EINTR) return fail("Host pipe failed.");
            }
            if (!desktop_available() || !CGDisplayIsActive(display)) {
                return fail("The interactive desktop is no longer available.");
            }
        }
    }
}

static int run(int argc, const char **argv) {
    PreviewClasses classes;
    if (argc == 2 && strcmp(argv[1], "--check") == 0) {
        // The probe invokes no private methods and registers no display.
        BOOL available = desktop_available() && load_classes(&classes);
        printf("{\"available\":%s}\n", available ? "true" : "false");
        return 0;
    }
    unsigned width, height, fps;
    if (argc != 5 || strcmp(argv[1], "--create") != 0 ||
        !parse_decimal(argv[2], 3840, &width) || width < 320 || width % 2 != 0 ||
        !parse_decimal(argv[3], 2160, &height) || height < 240 || height % 2 != 0 ||
        !parse_decimal(argv[4], 120, &fps) || fps < 24) {
        return fail("Usage: PiuLinkVirtualDisplay --check | --create WIDTH HEIGHT FPS");
    }
    if (!host_pipe_open()) return fail("A live Host stdin pipe is required.");
    if (!desktop_available() || !load_classes(&classes)) return fail("Virtual display preview is unavailable.");

    CGDirectDisplayID before[64];
    uint32_t count = 0;
    if (CGGetOnlineDisplayList(64, before, &count) != kCGErrorSuccess || count >= 64) {
        return fail("The existing display topology could not be read.");
    }
    __attribute__((objc_precise_lifetime))
    id<PreviewDisplay> display = create_display(classes, width, height, fps);
    if (display == nil) return fail("The system rejected the virtual display.");
    CGDirectDisplayID id = [display displayID];
    if (id == 0) return fail("The system did not assign a display ID.");
    for (uint32_t i = 0; i < count; ++i) {
        if (before[i] == id) return fail("The virtual display ID already existed.");
    }
    for (unsigned attempt = 0; attempt < 100; ++attempt) {
        @autoreleasepool {
            if (!host_pipe_open()) return 0;
            if (!desktop_available()) return fail("The interactive desktop is no longer available.");
            if (CGDisplayIsActive(id) && CGDisplayPixelsWide(id) == width && CGDisplayPixelsHigh(id) == height) {
                if (printf("READY %u\n", id) < 0 || fflush(stdout) != 0) {
                    return fail("The Host closed its status pipe.");
                }
                return hold_display(id);
            }
            struct timespec delay = {.tv_sec = 0, .tv_nsec = 25000000};
            nanosleep(&delay, NULL);
        }
    }
    return fail("The virtual display did not become active.");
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
