#import <Foundation/Foundation.h>
#include <IOKit/hidsystem/IOHIDUserDevice.h>
#include <Security/SecTask.h>
#include <dispatch/dispatch.h>
#include <mach/mach_time.h>
#include <pthread.h>
#include <stdbool.h>

static pthread_mutex_t g_gamepad_mu = PTHREAD_MUTEX_INITIALIZER;
static CFMutableSetRef g_active_gamepads = NULL;

static void pl_gamepad_registry_init_locked(void) {
    if (g_active_gamepads == NULL) {
        g_active_gamepads = CFSetCreateMutable(kCFAllocatorDefault, 0, NULL);
    }
}

bool pl_macos_gamepad_authorized(void) {
    SecTaskRef task = SecTaskCreateFromSelf(kCFAllocatorDefault);
    if (task == NULL) return false;
    CFTypeRef value = SecTaskCopyValueForEntitlement(
        task, CFSTR("com.apple.developer.hid.virtual.device"), NULL);
    bool allowed = value != NULL && CFGetTypeID(value) == CFBooleanGetTypeID()
        && CFBooleanGetValue((CFBooleanRef)value);
    if (value != NULL) CFRelease(value);
    CFRelease(task);
    return allowed;
}

IOHIDUserDeviceRef pl_macos_gamepad_create(
    const uint8_t *descriptor, size_t length, const char *product) {
    if (!descriptor || length == 0 || !pl_macos_gamepad_authorized()) return NULL;
    @autoreleasepool {
        NSData *descData = [NSData dataWithBytes:descriptor length:length];
        if (!descData) return NULL;
        NSString *productName = (product != NULL && product[0] != '\0')
            ? [NSString stringWithUTF8String:product]
            : nil;
        if (!productName) {
            productName = @"PiuLink Virtual Gamepad";
        }
        NSDictionary *properties = @{
            @kIOHIDReportDescriptorKey: descData,
            @kIOHIDProductKey: productName,
            @kIOHIDManufacturerKey: @"PiuLink",
            @kIOHIDTransportKey: @"Virtual",
        };
        dispatch_queue_t queue = dispatch_queue_create("org.piulink.virtual-gamepad", DISPATCH_QUEUE_SERIAL);
        if (queue == NULL) return NULL;
        // Create the kernel device synchronously so a refused registration is
        // reported before returning a handle. No kernel callbacks are needed.
        IOHIDUserDeviceRef device = IOHIDUserDeviceCreateWithProperties(
            kCFAllocatorDefault, (__bridge CFDictionaryRef)properties, 0);
        if (device == NULL) return NULL;
        pthread_mutex_lock(&g_gamepad_mu);
        pl_gamepad_registry_init_locked();
        if (g_active_gamepads != NULL) {
            CFSetAddValue(g_active_gamepads, device);
        }
        pthread_mutex_unlock(&g_gamepad_mu);
        IOHIDUserDeviceSetDispatchQueue(device, queue);
        IOHIDUserDeviceSetCancelHandler(device, ^{
            pthread_mutex_lock(&g_gamepad_mu);
            if (g_active_gamepads != NULL) {
                CFSetRemoveValue(g_active_gamepads, device);
            }
            pthread_mutex_unlock(&g_gamepad_mu);
            CFRelease(device);
        });
        IOHIDUserDeviceActivate(device);
        return device;
    }
}

int32_t pl_macos_gamepad_report(IOHIDUserDeviceRef device, const uint8_t *data, size_t length) {
    if (!device || !data || length == 0) return -1;
    pthread_mutex_lock(&g_gamepad_mu);
    bool active = (g_active_gamepads != NULL) && CFSetContainsValue(g_active_gamepads, device);
    if (active) {
        CFRetain(device);
    }
    pthread_mutex_unlock(&g_gamepad_mu);
    if (!active) return -1;
    int32_t rc = IOHIDUserDeviceHandleReportWithTimeStamp(
        device, mach_absolute_time(), data, (CFIndex)length);
    CFRelease(device);
    return rc;
}

void pl_macos_gamepad_cancel(IOHIDUserDeviceRef device) {
    if (!device) return;
    pthread_mutex_lock(&g_gamepad_mu);
    bool active = (g_active_gamepads != NULL) && CFSetContainsValue(g_active_gamepads, device);
    if (active) {
        CFSetRemoveValue(g_active_gamepads, device);
        CFRetain(device);
    }
    pthread_mutex_unlock(&g_gamepad_mu);
    if (!active) return;
    // The dispatch queue owns final completion release from the cancel handler.
    IOHIDUserDeviceCancel(device);
    CFRelease(device);
}
