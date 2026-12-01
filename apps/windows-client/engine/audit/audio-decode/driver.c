#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define LC_DEBUG
#define LC_ASSERT(condition) assert(condition)
#define LC_ASSERT_VT(condition) do { if (!(condition)) puts("debug-check-failed"); } while (0)
#define Limelog(...) printf(__VA_ARGS__)
#define IS_SUNSHINE() sunshine

#include "PlatformCrypto.h"
#include "platform.inc"

static bool sunshine, AudioEncryptionEnabled;
static unsigned short lastSeq;
static uint32_t avRiKeyId;
static uint8_t opusHeaderByte;
#define INVALID_OPUS_HEADER 0x00
static struct { unsigned char remoteInputAesKey[16]; } StreamConfig;
typedef struct { void *next; } LINKED_BLOCKING_QUEUE_ENTRY;

#include "packets.inc"

static void sample(char *data, int length) {
    if (data == NULL) {
        assert(length == 0);
        puts("plc");
        return;
    }
    printf("sample %d ", length);
    for (int i = 0; i < length; i++)
        printf("%02x", (unsigned int)(unsigned char)data[i]);
    puts("");
}

static struct { void (*decodeAndPlaySample)(char *, int); } AudioCallbacks = {sample};

static uint32_t BE32(uint32_t value) {
    return ((value & 0xff000000u) >> 24) | ((value & 0x00ff0000u) >> 8) |
           ((value & 0x0000ff00u) << 8) | ((value & 0x000000ffu) << 24);
}

#ifdef PORTED
#include "piulink_audio_decode.inc"
#else
static PPLT_CRYPTO_CONTEXT audioDecryptionCtx;
#include "original.inc"
#endif

static void input(PPLT_CRYPTO_CONTEXT fixture, const char *arg) {
    char kind;
    unsigned int sequence, seed;
    int length;
    QUEUED_AUDIO_PACKET packet = {0};
    if (sscanf_s(arg, "%c:%u:%d:%u", &kind, 1u, &sequence, &length, &seed) != 4)
        abort();
    printf("input %c seq=%u size=%d\n", kind, sequence, length);
    if (kind == 'P' || kind == 'N' || kind == 'O' || kind == 'H') {
        packet.header.size = kind == 'P' ? 0 : kind == 'N' ? -1 :
                             kind == 'O' ? MAX_PACKET_SIZE + 1 : sizeof(RTP_PACKET);
    }
    else {
        RTP_PACKET header = {0x80, 97, (uint16_t)sequence, 10, 11};
        unsigned char plaintext[MAX_PACKET_SIZE];
        unsigned char *payload = (unsigned char *)packet.data + sizeof(header);
        assert(length >= 0 && length <= MAX_PACKET_SIZE - sizeof(header));
        memcpy(packet.data, &header, sizeof(header));
        for (int i = 0; i < length; i++)
            plaintext[i] = (unsigned char)(seed + i * 37);
        if (AudioEncryptionEnabled) {
            unsigned char iv[16] = {0};
            uint32_t iv_sequence = BE32(avRiKeyId + sequence);
            memcpy(iv, &iv_sequence, sizeof(iv_sequence));
            assert(ROUND_TO_PKCS7_PADDED_LEN(length + 1) <= MAX_PACKET_SIZE - sizeof(header));
            assert(PltEncryptMessage(fixture, ALGORITHM_AES_CBC, CIPHER_FLAG_RESET_IV | CIPHER_FLAG_FINISH,
                       StreamConfig.remoteInputAesKey, sizeof(StreamConfig.remoteInputAesKey),
                       iv, sizeof(iv), NULL, 0, plaintext, length, payload, &length));
            if (kind == 'T') {
                length--;
            }
            else if (kind == 'B') {
                // In CBC, modifying the previous block flips the last padding byte
                // without relying on randomized ciphertext to produce bad padding.
                assert(length >= 32);
                payload[length - 17] ^= 1;
            }
        }
        else {
            memcpy(payload, plaintext, length);
        }
        packet.header.size = sizeof(header) + length;
    }
    decodeInputData(&packet);
    printf("state seq=%u header=%u\n", (unsigned int)lastSeq, (unsigned int)opusHeaderByte);
}

int main(int argc, char **argv) {
    if (argc < 6) return 2;
    AudioEncryptionEnabled = atoi(argv[1]) != 0;
    sunshine = atoi(argv[2]) != 0;
    lastSeq = (unsigned short)strtoul(argv[3], NULL, 10);
    avRiKeyId = (uint32_t)strtoul(argv[4], NULL, 10);
    for (size_t i = 0; i < sizeof(StreamConfig.remoteInputAesKey); i++)
        StreamConfig.remoteInputAesKey[i] = (unsigned char)(37 + i * 23);
    PPLT_CRYPTO_CONTEXT fixture = PltCreateCryptoContext();
    assert(fixture != NULL);
#ifndef PORTED
    audioDecryptionCtx = PltCreateCryptoContext();
    assert(audioDecryptionCtx != NULL);
#endif
    for (int i = 5; i < argc; i++)
        input(fixture, argv[i]);
#ifndef PORTED
    PltDestroyCryptoContext(audioDecryptionCtx);
#endif
    PltDestroyCryptoContext(fixture);
}
