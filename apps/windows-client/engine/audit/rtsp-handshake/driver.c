#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _MSC_VER
#define strdup _strdup
#define strtok_r strtok_s
#endif
#define LC_ASSERT(value) assert(value)
#define Limelog(...) ((void)0)
#define RTSP_CONNECT_TIMEOUT_SEC 10
#define URLSAFESTRING_LEN 96
#include "constants.inc"

typedef struct {
    struct { struct { int statusCode; } response; } message;
    char *payload;
    int payloadLength;
    void *options;
} RTSP_MESSAGE, *PRTSP_MESSAGE;
typedef struct {
    char *rtspSessionUrl;
    int serverCodecModeSupport;
} SERVER_INFORMATION, *PSERVER_INFORMATION;
struct sockaddr { int family; };
typedef struct { int type; } ENetEvent;
typedef struct { int unused; } ENetAddress, ENetHost, ENetPeer;
#define ENET_EVENT_TYPE_CONNECT 1
typedef void *PPLT_CRYPTO_CONTEXT;
static PPLT_CRYPTO_CONTEXT PltCreateCryptoContext(void) { return NULL; }
static void PltDestroyCryptoContext(PPLT_CRYPTO_CONTEXT ctx) { (void)ctx; }

static struct {
    int bitrate, streamingRemotely, audioConfiguration, supportedVideoFormats, width, height;
} StreamConfig;
static struct { int capabilities; } AudioCallbacks;
static int AppVersionQuad[4];
static unsigned short RtspPortNumber = 48010, AudioPortNumber, VideoPortNumber, ControlPortNumber;
static unsigned int SunshineFeatureFlags, EncryptionFeaturesSupported, EncryptionFeaturesRequested;
static unsigned int EncryptionFeaturesEnabled, ControlConnectData;
static bool AudioEncryptionEnabled, ReferenceFrameInvalidationSupported;
static struct { char payload[16]; } AudioPingPayload, VideoPingPayload;
static struct { int ss_family; } RemoteAddr = {23};
static int AddrLen = 28;
static int currentSeqNumber, rtspClientVersion, NegotiatedVideoFormat;
static char *sessionIdString;
static char urlAddr[URLSAFESTRING_LEN], rtspTargetUrl[256];
static bool useEnet, hasSessionId, encryptedRtspEnabled;
static ENetHost *client, fake_client;
static ENetPeer *peer, fake_peer;
#ifndef PORTED
static char* controlStreamId;
static PPLT_CRYPTO_CONTEXT encryptionCtx, decryptionCtx;
#endif

static int fail, fail_step, description_flags;
static int responses, frees, audio_notified;
static char description[512], session[] = "abc-123;timeout=90", invalid_session[] = ";;";
static char **metadata;

static void enet_address_set_address(ENetAddress *address, struct sockaddr *remote, int size) { assert(size == AddrLen); }
static void enet_address_set_port(ENetAddress *address, int port) { assert(port == RtspPortNumber); }
static ENetHost *enet_host_create(int family, void *address, int peers, int channels, int a, int b) {
    puts("enet-create");
    return fail == 7 ? NULL : &fake_client;
}
static ENetPeer *enet_host_connect(ENetHost *host, ENetAddress *address, int count, int data) {
    puts("enet-connect");
    return fail == 8 ? NULL : &fake_peer;
}
static int serviceEnetHost(ENetHost *host, ENetEvent *event, int timeout) {
    assert(timeout == 10000);
    puts("enet-wait");
    event->type = ENET_EVENT_TYPE_CONNECT;
    return fail == 9 ? 0 : 1;
}
static void enet_host_flush(ENetHost *host) { puts("enet-flush"); }
static void enet_host_destroy(ENetHost *host) { puts("enet-destroy"); }
static void enet_peer_reset(ENetPeer *peer) { puts("enet-reset"); }
static void enet_peer_disconnect_now(ENetPeer *peer, int data) { puts("enet-disconnect"); }

static bool PltSafeStrcpy(char *target, size_t size, const char *src) {
    size_t length = strlen(src);
    if (length >= size) return false;
    memcpy(target, src, length + 1);
    return true;
}
static void addrToUrlSafeString(void *addr, char *target, size_t size) {
    assert(PltSafeStrcpy(target, size, "[2001:db8::123]"));
    puts("remote-address");
}
#include "url.inc"

static bool exchange_mock(int step, const char *target, PRTSP_MESSAGE response, int *error) {
    printf("request %d %s session=%s\n", step, target, hasSessionId ? sessionIdString : "-");
    if ((fail == 1 || fail == 13) && fail_step == step) {
        *error = fail == 1 ? -80 - step : 0;
        return false;
    }
    responses++;
    response->message.response.statusCode = fail_step == step && (fail == 2 || fail == 12)
        ? (fail == 2 ? 460 + step : 0) : 200;
    response->options = (void*)(uintptr_t)(step + 1);
    response->payload = fail == 11 && step == 1 ? NULL : description;
    response->payloadLength = response->payload ? (int)strlen(description) : 0;
    return true;
}
#ifdef PORTED
static bool rtspSendRequest(int32_t step, const char *target, PRTSP_MESSAGE response, int *error) {
    return exchange_mock(step, target ? target : rtspTargetUrl, response, error);
}
#else
static bool requestOptions(PRTSP_MESSAGE response, int *error) { return exchange_mock(0, rtspTargetUrl, response, error); }
static bool requestDescribe(PRTSP_MESSAGE response, int *error) { return exchange_mock(1, rtspTargetUrl, response, error); }
static bool setupStream(PRTSP_MESSAGE response, char *target, int *error) {
    int id = !strncmp(target, "streamid=audio", 14) ? 2 : !strncmp(target, "streamid=video", 14) ? 3 : 4;
    return exchange_mock(id, target, response, error);
}
static bool playStream(PRTSP_MESSAGE response, char *target, int *error) {
    int id = !strcmp(target, "/") ? 6 : !strcmp(target, "streamid=video") ? 7 : 8;
    return exchange_mock(id, target, response, error);
}
static bool sendVideoAnnounce(PRTSP_MESSAGE response, int *error) {
    char *target = APP_VERSION_AT_LEAST(7, 1, 431) ? controlStreamId : "streamid=video";
    return exchange_mock(5, target, response, error);
}
#endif
static void freeMessage(PRTSP_MESSAGE response) { frees++; }

static int parseOpusConfigurations(PRTSP_MESSAGE response) { return fail == 3 ? -4 : 0; }
static char *fixture_option(int index, char *fallback) {
    if (!metadata) return fallback;
    return strcmp(metadata[index], "-") ? metadata[index] : NULL;
}
static char *getOptionContent(void *options, const char *name) {
    if (!strcmp(name, "Transport")) {
        static char transport[64];
        int step = (int)(uintptr_t)options - 1;
        if (fail == 5 && (fail_step == step || fail_step == -1)) return NULL;
        snprintf(transport, sizeof(transport), "unicast;server_port=%d-%d", 55000 + step, 55001 + step);
        return fixture_option(1, transport);
    }
    if (!strcmp(name, "Session")) return fail == 4 ? NULL : fail == 10 ? invalid_session : fixture_option(2, session);
    if (!strcmp(name, "X-SS-Connect-Data")) return fail == 6 ? NULL : fixture_option(4, "0xaabbccdd");
    return fail == 6 ? "short" : fixture_option(3, "0123456789abcdef");
}
static void notifyAudioPortNegotiationComplete(void) { audio_notified++; puts("audio-ready"); }

#ifndef PORTED
#include "metadata.inc"
#endif
#include "handshake.inc"

int main(int argc, char **argv) {
    if (argc != 15 && argc != 20) return 2;
    if (argc == 20) metadata = &argv[15];
    for (int index = 0; index < 3; index++) AppVersionQuad[index] = atoi(argv[index + 1]);
    StreamConfig.bitrate = atoi(argv[4]);
    StreamConfig.audioConfiguration = atoi(argv[5]) << 8;
    StreamConfig.streamingRemotely = atoi(argv[6]) ? STREAM_CFG_REMOTE : STREAM_CFG_LOCAL;
    AudioCallbacks.capabilities = atoi(argv[7]) ? CAPABILITY_SLOW_OPUS_DECODER : 0;
    SERVER_INFORMATION server = {
        strcmp(argv[8], "-") ? argv[8] : NULL, (int)strtoul(argv[10], NULL, 0),
    };
    StreamConfig.supportedVideoFormats = (int)strtoul(argv[9], NULL, 0);
    description_flags = atoi(argv[11]);
    snprintf(description, sizeof(description), "v=0\r\n%s%s%s%s",
             description_flags & 1 ? "AV1/90000\r\n" : "",
             description_flags & 2 ? "sprop-parameter-sets=AAAAAU\r\n" : "",
             description_flags & 4 ? "x-nv-video[0].refPicInvalidation\r\n" : "",
             description_flags & 8 ?
             "a=x-ss-general.encryptionSupported:0x27\r\n"
             "a=x-ss-general.encryptionRequested:043\r\n" : "");
    if (description_flags & 8 && (!metadata || strcmp(metadata[0], "-"))) {
        size_t length = strlen(description);
        snprintf(description + length, sizeof(description) - length, "a=x-ss-general.featureFlags:%s\r\n",
                 metadata ? metadata[0] : "71");
    }
    fail = atoi(argv[12]);
    fail_step = atoi(argv[13]);
    int result = performRtspHandshake(&server);
    printf("result=%d enet=%d encrypted=%d version=%d sequence=%d address=%s target=%s\n",
           result, useEnet, encryptedRtspEnabled, rtspClientVersion, currentSeqNumber, urlAddr, rtspTargetUrl);
    printf("codec=%d rfi=%d flags=%u/%u/%u/%u audio_crypto=%d ports=%u/%u/%u connect=%u\n",
           NegotiatedVideoFormat, ReferenceFrameInvalidationSupported, SunshineFeatureFlags,
           EncryptionFeaturesSupported, EncryptionFeaturesRequested, EncryptionFeaturesEnabled,
           AudioEncryptionEnabled, AudioPortNumber, VideoPortNumber, ControlPortNumber, ControlConnectData);
    printf("audio-notified=%d ping=%.16s/%.16s cleanup=%d/%d/%d\n", audio_notified,
           AudioPingPayload.payload, VideoPingPayload.payload,
           sessionIdString == NULL, peer == NULL, client == NULL);
    if (atoi(argv[14])) printf("responses=%d releases=%d\n", responses, frees);
    return 0;
}
