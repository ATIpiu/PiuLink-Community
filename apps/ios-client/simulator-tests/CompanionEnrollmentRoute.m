#import <Foundation/Foundation.h>
#define LOG_I 0
#define Log(level, ...) ((void)0)
#import "PLMobileBridge.m"

static const char *serverReply;
char *pl_mobile_read_pinned_server_info(const char *host, uint16_t port, const char *pin, const uint8_t *cert,
    size_t certLen, const uint8_t *key, size_t keyLen, char **error) {
    if (strcmp(host, "192.0.2.14") != 0 || port != 45686 || strlen(pin) != 64) abort();
    if (serverReply) return strdup(serverReply);
    *error = strdup("simulated pre-enrollment TLS rejection");
    return NULL;
}
void pl_tunnel_free_string(char *output) { free(output); }

// Objective-C retains these instance methods when the linker discards the remaining bridge calls.
int pl_tunnel_alive(const PLMobileSession *session) { abort(); }
void pl_tunnel_stop(PLMobileSession *session) { abort(); }

static void equal(uint16_t actual, uint16_t expected) {
    if (actual != expected) {
        fprintf(stderr, "expected %u, received %u\n", expected, actual);
        abort();
    }
}

int main(void) {
    @autoreleasepool {
        NSString *host = @"192.0.2.14";
        NSString *idValue = @"12345678-1234-1234-1234-123456789abc";
        NSString *pin = [@"" stringByPaddingToLength:64 withString:@"A" startingAtIndex:0];
        NSString *prefix = @"<root status_code=\"200\"><uniqueid>12345678-1234-1234-1234-123456789abc</uniqueid>";
        NSData *(^xml)(NSString *) = ^NSData *(NSString *tags) {
            return [[NSString stringWithFormat:@"%@%@</root>", prefix, tags] dataUsingEncoding:NSUTF8StringEncoding];
        };

        equal(PLExtractCompanionPortHint(xml(@"<PiuLinkCompanionPort>45713</PiuLinkCompanionPort>"), idValue), 45713);
        equal(PLExtractCompanionPortHint(xml(@""), idValue), 0);
        equal(PLExtractCompanionPortHint(xml(@"<PiuLinkCompanionPort>65536</PiuLinkCompanionPort>"), idValue), 0);
        equal(PLExtractCompanionPortHint(xml(@"<PiuLinkCompanionPort>45713</PiuLinkCompanionPort><PiuLinkCompanionPort>45713</PiuLinkCompanionPort>"), idValue), 0);
        equal(PLExtractCompanionPortHint(xml(@"<PiuLinkCompanionPort>45713</PiuLinkCompanionPort>"), @"other-host"), 0);

        NSError *error = nil;
        equal(PLResolveEnrollmentCompanionPort(host, 45686, idValue, pin, nil, nil, 45713, &error), 45713);
        if (error) abort();
        equal(PLResolveCompanionPort(host, 45686, idValue, pin, nil, nil, &error), 0);
        if (!error) abort();

        serverReply = "<root status_code=\"200\"><uniqueid>12345678-1234-1234-1234-123456789abc</uniqueid><PiuLinkCompanionPort>45714</PiuLinkCompanionPort></root>";
        equal(PLResolveEnrollmentCompanionPort(host, 45686, idValue, pin, nil, nil, 45713, NULL), 45714);
        serverReply = "<root status_code=\"200\"><uniqueid>wrong-host</uniqueid><PiuLinkCompanionPort>45714</PiuLinkCompanionPort></root>";
        equal(PLResolveEnrollmentCompanionPort(host, 45686, idValue, pin, nil, nil, 45713, NULL), 0);
        printf("Unpaired same-host fallback, authoritative precedence, and strict hint rejection passed\n");
    }
    return 0;
}
