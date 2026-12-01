#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static struct { unsigned char remoteInputAesKey[16]; } StreamConfig;
static bool encryptedRtspEnabled;
static uint32_t encryptionSequenceNumber;
static const char *failure;
static int parse_calls;
static const char *diagnostic = "";

typedef struct {
    unsigned char data[4096];
    int len;
} RTSP_MESSAGE, *PRTSP_MESSAGE;

#define RTSP_ERROR_SUCCESS 0
#define Limelog(message, ...) (diagnostic = (message))
#define LC_ASSERT(condition) assert(condition)

static char *serializeRtspMessage(PRTSP_MESSAGE request, int *len) {
    if (!strcmp(failure, "serialize")) return NULL;
    char *data = malloc((size_t)request->len + 1);
    assert(data != NULL);
    memcpy(data, request->data, (size_t)request->len);
    *len = request->len;
    return data;
}

static int parseRtspMessage(PRTSP_MESSAGE response, char *data, int len) {
    parse_calls++;
    if (!strcmp(failure, "parse")) return -1;
    assert(len >= 0 && len <= (int)sizeof(response->data));
    memcpy(response->data, data, (size_t)len);
    response->len = len;
    return RTSP_ERROR_SUCCESS;
}

static void *record_allocate(size_t size) {
    if (!strcmp(failure, "allocate")) return NULL;
    void *data = malloc(size);
    assert(data != NULL);
    return data;
}

#ifdef PORTED
#define malloc record_allocate
#include "client_rtsp_record.inc"
#undef malloc
#else
#include "PlatformCrypto.h"
#include "platform.inc"
static PPLT_CRYPTO_CONTEXT encryptionCtx, decryptionCtx;
static uint32_t BE32(uint32_t value) {
    return (value & 0xff000000u) >> 24 | (value & 0x00ff0000u) >> 8 |
           (value & 0x0000ff00u) << 8 | (value & 0x000000ffu) << 24;
}
#define malloc record_allocate
#include "original.inc"
#include "host_fixture.inc"
#undef malloc
#endif

int main(int argc, char **argv) {
    if (argc != 7) return 2;
    const char *operation = argv[1];
    encryptedRtspEnabled = atoi(argv[2]) != 0;
    encryptionSequenceNumber = (uint32_t)strtoull(argv[3], NULL, 10);
    failure = argv[4];
    memset(StreamConfig.remoteInputAesKey, atoi(argv[5]), sizeof(StreamConfig.remoteInputAesKey));
    size_t characters = strlen(argv[6]);
    RTSP_MESSAGE input = {0}, output = {0};
    if (characters % 2 || characters / 2 > sizeof(input.data)) return 2;
    input.len = (int)(characters / 2);
    for (int i = 0; i < input.len; i++) {
        char hex[3] = {argv[6][i * 2], argv[6][i * 2 + 1], '\0'};
        char *end;
        unsigned long byte = strtoul(hex, &end, 16);
        if (*end != '\0') return 2;
        input.data[i] = (unsigned char)byte;
    }

#ifndef PORTED
    encryptionCtx = PltCreateCryptoContext();
    decryptionCtx = PltCreateCryptoContext();
#endif
    unsigned char *owned = NULL;
    const unsigned char *printed = NULL;
    int length = 0;
    if (!strcmp(operation, "seal")) {
        owned = (unsigned char *)sealRtspMessage(&input, &length);
        printed = owned;
    } else if (!strcmp(operation, "open")) {
        if (unsealRtspMessage((char *)input.data, input.len, &output)) {
            printed = output.data;
            length = output.len;
        }
#ifndef PORTED
    } else if (!strcmp(operation, "host-fixture")) {
        owned = (unsigned char *)sealHostFixture(&input, &length);
        printed = owned;
#endif
    } else {
        return 2;
    }
    if (printed != NULL) {
        for (int i = 0; i < length; i++) printf("%02x", printed[i]);
        puts("");
    } else {
        puts("reject");
    }
    if (strcmp(operation, "host-fixture")) {
        printf("sequence=%u calls=%d\n", encryptionSequenceNumber, parse_calls);
        fputs(diagnostic, stdout);
    }
    free(owned);
#ifndef PORTED
    PltDestroyCryptoContext(encryptionCtx);
    PltDestroyCryptoContext(decryptionCtx);
#endif
    return 0;
}
