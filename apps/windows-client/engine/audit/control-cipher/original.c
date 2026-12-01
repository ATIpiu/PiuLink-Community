#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "PlatformCrypto.h"

#define LC_ASSERT(condition) ((void)0)
#define Limelog(...) ((void)0)
#define LE16(value) (value)
#define LE32(value) (value)
#define SS_ENC_CONTROL_V2 1
#include "platform.inc"
#include "headers.inc"

static unsigned EncryptionFeaturesEnabled;
static PPLT_CRYPTO_CONTEXT encryptionCtx, decryptionCtx;
static struct { unsigned char remoteInputAesKey[16]; } StreamConfig;
#include "control.inc"
#include "host_seal.inc"

static void print_bytes(const unsigned char* data, size_t length) {
    for (size_t i = 0; i < length; i++) printf("%02x", data[i]);
    puts("");
}

int main(int argc, char** argv) {
    if (argc != 6) return 2;
    const char* mode = argv[1];
    EncryptionFeaturesEnabled = (unsigned)atoi(argv[2]);
    const uint32_t seq = (uint32_t)strtoull(argv[3], NULL, 10);
    const uint16_t kind = (uint16_t)atoi(argv[4]);
    size_t length = strlen(argv[5]) / 2;
    unsigned char input[4096] = {0}, output[4096] = {0};
    for (size_t i = 0; i < length; i++) {
        unsigned byte;
        if (sscanf(argv[5] + i * 2, "%2x", &byte) != 1) return 2;
        input[i] = (unsigned char)byte;
    }
    memset(StreamConfig.remoteInputAesKey, 0x65, sizeof(StreamConfig.remoteInputAesKey));
    encryptionCtx = PltCreateCryptoContext();
    decryptionCtx = PltCreateCryptoContext();

    if (strcmp(mode, "seal") == 0 || strcmp(mode, "fixture-host") == 0) {
        PNVCTL_ENCRYPTED_PACKET_HEADER outer = (PNVCTL_ENCRYPTED_PACKET_HEADER)output;
        PNVCTL_ENET_PACKET_HEADER_V2 inner = (PNVCTL_ENET_PACKET_HEADER_V2)input;
        memmove(inner + 1, input, length);
        outer->encryptedHeaderType = 1;
        outer->length = (unsigned short)(24 + length);
        outer->seq = seq;
        inner->type = kind;
        inner->payloadLength = (unsigned short)length;
        bool ok = strcmp(mode, "seal") == 0 ? encryptControlMessage(outer, inner) : encryptHostFixture(outer, inner);
        if (ok) print_bytes(output, length + 28);
        else puts("reject");
    } else if (strcmp(mode, "open") == 0) {
        PNVCTL_ENET_PACKET_HEADER_V1 clear;
        int clear_length;
        if (decryptControlMessageToV1((PNVCTL_ENCRYPTED_PACKET_HEADER)input, (int)length, &clear, &clear_length)) {
            print_bytes((const unsigned char*)clear, clear_length);
            free(clear);
        } else {
            puts("reject");
        }
    } else if (strcmp(mode, "fixture-audio") == 0 || strcmp(mode, "audio") == 0) {
        const uint32_t iv_seq = __builtin_bswap32(seq + (uint32_t)kind);
        unsigned char iv[16] = {0};
        memcpy(iv, &iv_seq, sizeof(iv_seq));
        int used;
        unsigned char* key = StreamConfig.remoteInputAesKey;
        bool encrypt = strcmp(mode, "fixture-audio") == 0;
        bool ok = encrypt
            ? PltEncryptMessage(encryptionCtx, ALGORITHM_AES_CBC, CIPHER_FLAG_FINISH, key, 16, iv, 16,
                                NULL, 0, input, (int)length, output, &used)
            : PltDecryptMessage(decryptionCtx, ALGORITHM_AES_CBC, CIPHER_FLAG_RESET_IV | CIPHER_FLAG_FINISH,
                                key, 16, iv, 16, NULL, 0, input, (int)length, output, &used);
        if (ok) print_bytes(output, used);
        else puts("reject");
    }
    PltDestroyCryptoContext(encryptionCtx);
    PltDestroyCryptoContext(decryptionCtx);
    return 0;
}
