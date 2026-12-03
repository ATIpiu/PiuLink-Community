#pragma once

#import <Foundation/Foundation.h>
#include <arpa/inet.h>
#include <stdint.h>

// Both ports describe the selected GameStream host. The caller parses the base
// with Utils so an address without an explicit port keeps the standard route.
static inline BOOL PLSharedRustDirectRoute(NSString *address, NSUInteger httpPort, NSUInteger httpsPort) {
    if (!address.length || httpPort <= 5 || httpPort > UINT16_MAX - 21 || httpsPort != httpPort - 5) return NO;

    struct in_addr parsed;
    if (inet_pton(AF_INET, address.UTF8String, &parsed) != 1) return NO;
    uint32_t ip = ntohl(parsed.s_addr);
    return (ip & 0xFF000000) == 0x0A000000 || (ip & 0xFFF00000) == 0xAC100000 ||
        (ip & 0xFFFF0000) == 0xC0A80000;
}

static inline BOOL PLSharedRustVerifiedRoute(BOOL verifiedServerInfo, NSString *address,
    NSUInteger httpPort, NSUInteger httpsPort, NSString *sessionURL) {
    if (!verifiedServerInfo || !PLSharedRustDirectRoute(address, httpPort, httpsPort) || !sessionURL.length) return NO;

    NSURLComponents *route = [NSURLComponents componentsWithString:sessionURL];
    return [route.scheme isEqualToString:@"rtspenc"] && [route.percentEncodedHost isEqualToString:address] &&
        [route.port isEqualToNumber:@(httpPort + 21)] && !route.user && !route.password && !route.query && !route.fragment;
}
