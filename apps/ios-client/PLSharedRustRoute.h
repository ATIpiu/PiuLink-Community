#pragma once

#import <Foundation/Foundation.h>
#if __has_include("../PiuLinkRust/integration/portable/piulink_portable.h")
#include "../PiuLinkRust/integration/portable/piulink_portable.h"
#else
#include "piulink_portable.h"
#endif
#include <stdint.h>

// The Apple layer supplies addresses and ports from the selected Host record.
// Keep endpoint validation in the shared Rust client.
static inline BOOL PLSharedRustDirectRoute(NSString *address, NSUInteger httpPort, NSUInteger httpsPort) {
    return httpPort <= UINT16_MAX && httpsPort <= UINT16_MAX &&
        pl_client_engine_direct_lan_route(address.UTF8String, (uint16_t)httpPort, (uint16_t)httpsPort);
}

static inline BOOL PLSharedRustVerifiedRoute(BOOL verifiedServerInfo, NSString *address,
    NSUInteger httpPort, NSUInteger httpsPort, NSString *sessionURL) {
    return verifiedServerInfo && httpPort <= UINT16_MAX && httpsPort <= UINT16_MAX &&
        pl_client_engine_verified_lan_route(address.UTF8String, (uint16_t)httpPort, (uint16_t)httpsPort,
            sessionURL.UTF8String);
}

// Pure-Rust Apple client helpers backed by piulink-apple-app & apple_client_core in libpiulink_stream_core.a.
static inline BOOL PLSharedRustHostPortValid(NSUInteger port) {
    return port <= UINT16_MAX && pl_apple_host_port_valid((uint16_t)port) != 0;
}

static inline NSString *PLSharedRustDispatchIosCommand(PlAppleApp *app, NSString *payloadJSON) {
    if (!app || !payloadJSON.length) return nil;
    char *raw = pl_apple_app_dispatch_ios_json(app, payloadJSON.UTF8String);
    if (!raw) return nil;
    NSString *result = [NSString stringWithUTF8String:raw];
    pl_apple_app_free_string(raw);
    return result;
}
