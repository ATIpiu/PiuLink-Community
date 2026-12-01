#include <winsock2.h>
#include <ws2tcpip.h>
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "constants.inc"

static int AppVersionQuad[4];
static struct {
    int width, height, fps, bitrate, packetSize, streamingRemotely;
    int audioConfiguration, clientRefreshRateX100, colorSpace, colorRange;
    uint32_t encryptionFlags;
} StreamConfig;
static SOCKADDR_STORAGE RemoteAddr;
static uint16_t RtspPortNumber, VideoPortNumber;
static uint32_t EncryptionFeaturesSupported, EncryptionFeaturesRequested, EncryptionFeaturesEnabled;
static int NegotiatedVideoFormat, AudioPacketDuration = -1;
static struct { int capabilities; } AudioCallbacks, VideoCallbacks;
static bool AudioEncryptionEnabled, HighQualitySurroundSupported, HighQualitySurroundEnabled = true;
static bool invalidation, allocationFails;
static const char *address;

#define LC_ASSERT assert
#define Limelog puts

static char *addrToUrlSafeString(const SOCKADDR_STORAGE *remote, char *buffer, int size) {
    assert(remote == &RemoteAddr);
    size_t length = strlen(address) + 1;
    assert(length <= (size_t)size);
    memcpy(buffer, address, length);
    return buffer;
}

static bool PltSafeStrcpy(char *dest, size_t size, const char *src) {
    size_t length = strlen(src) + 1;
    if (length > size)
        return false;
    memcpy(dest, src, length);
    return true;
}

static bool isReferenceFrameInvalidationSupportedByDecoder(void) {
    return invalidation;
}

static void *fixtureAlloc(size_t size) {
    return allocationFails ? NULL : malloc(size);
}

#define malloc fixtureAlloc
#ifdef PORTED
#include "client_sdp_offer.inc"
#else
#include "original.inc"
#endif
#undef malloc

int main(int argc, char **argv) {
    if (argc != 30)
        return 2;
    int i = 1;
    for (int j = 0; j < 4; j++)
        AppVersionQuad[j] = atoi(argv[i++]);
    int clientVersion = atoi(argv[i++]);
    address = argv[i++];
    RemoteAddr.ss_family = address[0] == '[' ? AF_INET6 : AF_INET;
    StreamConfig.width = atoi(argv[i++]);
    StreamConfig.height = atoi(argv[i++]);
    StreamConfig.fps = atoi(argv[i++]);
    StreamConfig.bitrate = atoi(argv[i++]);
    StreamConfig.packetSize = atoi(argv[i++]);
    StreamConfig.streamingRemotely = atoi(argv[i++]);
    StreamConfig.clientRefreshRateX100 = atoi(argv[i++]);
    StreamConfig.colorSpace = atoi(argv[i++]);
    StreamConfig.colorRange = atoi(argv[i++]);
    int channels = atoi(argv[i++]);
    StreamConfig.audioConfiguration = (atoi(argv[i++]) << 16) | (channels << 8) | 0xca;
    RtspPortNumber = (uint16_t)atoi(argv[i++]);
    VideoPortNumber = (uint16_t)atoi(argv[i++]);
    NegotiatedVideoFormat = atoi(argv[i++]);
    VideoCallbacks.capabilities = (int)strtoul(argv[i++], NULL, 10);
    AudioCallbacks.capabilities = atoi(argv[i++]);
    EncryptionFeaturesSupported = strtoul(argv[i++], NULL, 10);
    EncryptionFeaturesRequested = strtoul(argv[i++], NULL, 10);
    EncryptionFeaturesEnabled = strtoul(argv[i++], NULL, 10);
    StreamConfig.encryptionFlags = strtoul(argv[i++], NULL, 10);
    HighQualitySurroundSupported = atoi(argv[i++]) != 0;
    invalidation = atoi(argv[i++]) != 0;
    allocationFails = atoi(argv[i++]) != 0;
    assert(i == argc);

    int length = -1;
    char *offer = getSdpPayloadForStreamConfig(clientVersion, &length);
    printf("length=%d packet=%d features=%u duration=%d audio=%d surround=%d\n",
           length, StreamConfig.packetSize, EncryptionFeaturesEnabled, AudioPacketDuration,
           AudioEncryptionEnabled, HighQualitySurroundEnabled);
    if (offer) {
        assert(length >= 0 && offer[length] == '\0');
        for (int j = 0; j < length; j++)
            printf("%02x", (unsigned char)offer[j]);
        putchar('\n');
        free(offer);
    }
    return 0;
}
