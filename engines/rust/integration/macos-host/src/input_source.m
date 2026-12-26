#import <Carbon/Carbon.h>
#import <Foundation/Foundation.h>
#import <dispatch/dispatch.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <unistd.h>

@interface PLMainBoolBox : NSObject {
@public
    atomic_bool value;
}
@end

@implementation PLMainBoolBox
@end

static NSString *g_last_non_ascii_source_id = nil;
static atomic_bool g_main_runloop_active = false;
static CFRunLoopSourceRef g_keepalive_source = NULL;

void pl_macos_set_main_runloop_active(bool active) {
    if (![NSThread isMainThread]) {
        return;
    }
    if (active && !g_keepalive_source) {
        CFRunLoopSourceContext ctx = {0};
        g_keepalive_source = CFRunLoopSourceCreate(kCFAllocatorDefault, 0, &ctx);
        if (g_keepalive_source) {
            CFRunLoopAddSource(CFRunLoopGetMain(), g_keepalive_source, kCFRunLoopDefaultMode);
        }
    }
    atomic_store_explicit(&g_main_runloop_active, active, memory_order_release);
}

bool pl_macos_pump_main_runloop_ms(uint32_t millis) {
    if (![NSThread isMainThread]) {
        return false;
    }
    @autoreleasepool {
        CFRunLoopRunResult result = CFRunLoopRunInMode(
            kCFRunLoopDefaultMode,
            (CFTimeInterval)millis / 1000.0,
            true
        );
        if (result == kCFRunLoopRunFinished && millis > 0) {
            usleep((useconds_t)millis * 1000u);
        }
    }
    return true;
}

static bool pl_run_on_main_thread(bool (^block)(void)) {
    if ([NSThread isMainThread]) {
        @autoreleasepool {
            return block();
        }
    }
    if (!atomic_load_explicit(&g_main_runloop_active, memory_order_acquire)) {
        return false;
    }
    PLMainBoolBox *box = [PLMainBoolBox new];
    atomic_init(&box->value, false);
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool {
            bool res = block();
            atomic_store_explicit(&box->value, res, memory_order_release);
            dispatch_semaphore_signal(sem);
        }
    });
    long timed_out = dispatch_semaphore_wait(
        sem,
        dispatch_time(DISPATCH_TIME_NOW, (int64_t)250 * NSEC_PER_MSEC)
    );
    if (timed_out != 0) {
        return false;
    }
    return atomic_load_explicit(&box->value, memory_order_acquire);
}

static bool pl_source_is_ascii(TISInputSourceRef source) {
    if (!source) return true;
    CFBooleanRef flag = (CFBooleanRef)TISGetInputSourceProperty(source, kTISPropertyInputSourceIsASCIICapable);
    return flag == kCFBooleanTrue;
}

static NSString *pl_source_id(TISInputSourceRef source) {
    if (!source) return nil;
    CFStringRef raw = (CFStringRef)TISGetInputSourceProperty(source, kTISPropertyInputSourceID);
    return raw ? (__bridge NSString *)raw : nil;
}

static NSArray *pl_enabled_keyboard_sources(void) {
    NSDictionary *filter = @{
        (__bridge NSString *)kTISPropertyInputSourceCategory: (__bridge NSString *)kTISCategoryKeyboardInputSource,
        (__bridge NSString *)kTISPropertyInputSourceIsSelectCapable: @YES,
        (__bridge NSString *)kTISPropertyInputSourceIsEnabled: @YES,
    };
    CFArrayRef raw = TISCreateInputSourceList((__bridge CFDictionaryRef)filter, false);
    return raw ? CFBridgingRelease(raw) : @[];
}

static bool pl_roman_switch_preference_enabled(void) {
    CFPropertyListRef value = CFPreferencesCopyAppValue(CFSTR("TISRomanSwitchState"), kCFPreferencesAnyApplication);
    if (!value) {
        // macOS enables Caps Lock roman/input-source switching by default when non-ASCII
        // input sources are configured and the user has not explicitly disabled it.
        return true;
    }
    bool enabled = true;
    if (CFGetTypeID(value) == CFBooleanGetTypeID()) {
        enabled = CFBooleanGetValue((CFBooleanRef)value);
    } else if (CFGetTypeID(value) == CFNumberGetTypeID()) {
        int num = 0;
        if (CFNumberGetValue((CFNumberRef)value, kCFNumberIntType, &num)) {
            enabled = (num != 0);
        }
    }
    CFRelease(value);
    return enabled;
}

bool pl_macos_caps_lock_roman_switch_enabled(void) {
    if (!pl_roman_switch_preference_enabled()) {
        return false;
    }
    return pl_run_on_main_thread(^bool {
        NSArray *sources = pl_enabled_keyboard_sources();
        bool has_ascii = false;
        bool has_non_ascii = false;
        for (id item in sources) {
            TISInputSourceRef source = (__bridge TISInputSourceRef)item;
            if (pl_source_is_ascii(source)) {
                has_ascii = true;
            } else {
                has_non_ascii = true;
            }
            if (has_ascii && has_non_ascii) {
                return true;
            }
        }
        return false;
    });
}

bool pl_macos_toggle_input_source(void) {
    return pl_run_on_main_thread(^bool {
        TISInputSourceRef current = TISCopyCurrentKeyboardInputSource();
        if (!current) {
            return false;
        }
        bool current_is_ascii = pl_source_is_ascii(current);
        NSString *current_id = [pl_source_id(current) copy];
        CFRelease(current);

        NSArray *sources = pl_enabled_keyboard_sources();
        if (sources.count < 2) {
            return false;
        }

        TISInputSourceRef target = NULL;
        TISInputSourceRef owned_target = NULL;
        if (!current_is_ascii) {
            @synchronized([NSString class]) {
                if (current_id.length > 0) {
                    g_last_non_ascii_source_id = current_id;
                }
            }
            owned_target = TISCopyCurrentASCIICapableKeyboardInputSource();
            if (owned_target) {
                target = owned_target;
            } else {
                for (id item in sources) {
                    TISInputSourceRef candidate = (__bridge TISInputSourceRef)item;
                    if (pl_source_is_ascii(candidate)) {
                        target = candidate;
                        break;
                    }
                }
            }
        } else {
            NSString *preferred = nil;
            @synchronized([NSString class]) {
                preferred = g_last_non_ascii_source_id;
            }
            TISInputSourceRef fallback = NULL;
            for (id item in sources) {
                TISInputSourceRef candidate = (__bridge TISInputSourceRef)item;
                if (pl_source_is_ascii(candidate)) {
                    continue;
                }
                if (!fallback) {
                    fallback = candidate;
                }
                if (preferred && [pl_source_id(candidate) isEqualToString:preferred]) {
                    target = candidate;
                    break;
                }
            }
            if (!target) {
                target = fallback;
            }
        }

        bool ok = false;
        if (target) {
            ok = (TISSelectInputSource(target) == noErr);
        }
        if (owned_target) {
            CFRelease(owned_target);
        }
        return ok;
    });
}
