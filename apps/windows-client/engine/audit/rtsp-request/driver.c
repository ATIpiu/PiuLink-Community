#include <assert.h>
#include <limits.h>
#include <stdint.h>
#include "Rtsp.h"

#define LC_ASSERT(value) assert(value)
#define strdup _strdup
#include "version.inc"

static int AppVersionQuad[4], currentSeqNumber, rtspClientVersion;
static bool useEnet, hasSessionId;
static char rtspTargetUrl[256], urlAddr[96], *sessionIdString;
#ifndef PORTED
static char *controlStreamId;
#endif
static int requested_payload, sdp_calls, sdp_releases, exchanged, failure;
static char *allocated_sdp;

static char *getSdpPayloadForStreamConfig(int version, int *length) {
    assert(version == rtspClientVersion && sdp_calls == 0);
    sdp_calls++;
    if (failure == 1) return NULL;
    *length = requested_payload;
    size_t size = requested_payload > 0 ? (size_t)requested_payload : 1;
    allocated_sdp = malloc(size);
    assert(allocated_sdp);
    for (size_t index = 0; index < size; index++) allocated_sdp[index] = (char)(index * 17 + 3);
    return allocated_sdp;
}

static void fixtureFree(void *allocation) {
    if (allocated_sdp && allocation == allocated_sdp) {
        allocated_sdp = NULL;
        sdp_releases++;
    }
    free(allocation);
}

#ifdef PORTED
extern uint8_t *pl_rtsp_serialize(const RTSP_MESSAGE *, int32_t *, void *(*)(size_t));
char *serializeRtspMessage(PRTSP_MESSAGE message, int *length) {
    return (char *)pl_rtsp_serialize(message, length, malloc);
}
#else
#define free fixtureFree
#include "parser.inc"
#undef free
#endif

static void emit_bytes(const char *data, size_t length) {
    for (size_t index = 0; index < length; index++) printf("%02x", (uint8_t)data[index]);
    puts("");
}

static bool transactRtspMessage(PRTSP_MESSAGE request, PRTSP_MESSAGE response, bool expects, int *error) {
    (void)response;
    exchanged++;
    assert(request->type == TYPE_REQUEST && request->sequenceNumber == 0);
    assert(*error == -1);
    RTSP_MESSAGE header = *request;
    if (useEnet) {
        header.payload = NULL;
        header.payloadLength = 0;
    }
    int bytes = 0;
    char *message = serializeRtspMessage(&header, &bytes);
    assert(message);
    printf("expects=%d\n", expects);
    emit_bytes(message, bytes);
    if (useEnet && request->payload) emit_bytes(request->payload, request->payloadLength);
    free(message);
    if (failure == 2) {
        *error = -72;
        return false;
    }
    return true;
}

#define free fixtureFree
#ifdef PORTED
#include "client_rtsp_request.inc"
#else
#include "original.inc"
#endif
#undef free

int main(int argc, char **argv) {
    if (argc != 11) return 2;
    int step = atoi(argv[1]);
    for (int index = 0; index < 3; index++) AppVersionQuad[index] = atoi(argv[index + 2]);
    rtspClientVersion = atoi(argv[5]);
    useEnet = atoi(argv[6]) != 0;
    int session = atoi(argv[7]);
    hasSessionId = session != 0;
    sessionIdString = session == 2 ? "123-ABCDEFG 20" : session == 1 ? "123-abcXYZ" : NULL;
    currentSeqNumber = atoi(argv[8]);
    requested_payload = atoi(argv[9]);
    failure = atoi(argv[10]);
    snprintf(urlAddr, sizeof(urlAddr), "%s", "[2001:db8::10]");
    snprintf(rtspTargetUrl, sizeof(rtspTargetUrl), "%s", "rtsp://[2001:db8::10]:48010/");
    bool modern = APP_VERSION_AT_LEAST(7, 1, 431);
    int major = AppVersionQuad[0];
    char *control = modern ? "streamid=control/13/0" : "streamid=control/1/0";
    char *targets[] = {
        NULL, NULL,
        major >= 5 ? "streamid=audio/0/0" : "streamid=audio",
        major >= 5 ? "streamid=video/0/0" : "streamid=video",
        control, modern ? control : "streamid=video", "/", "streamid=video", "streamid=audio",
    };
    RTSP_MESSAGE response = {0};
    int error = 999;
    bool result;
#ifdef PORTED
    result = rtspSendRequest(step, step >= 0 && step < 9 ? targets[step] : NULL, &response, &error);
#else
    controlStreamId = control;
    switch (step) {
    case 0: result = requestOptions(&response, &error); break;
    case 1: result = requestDescribe(&response, &error); break;
    case 2:
    case 3:
    case 4: result = setupStream(&response, targets[step], &error); break;
    case 5: result = sendVideoAnnounce(&response, &error); break;
    case 6:
    case 7:
    case 8: result = playStream(&response, targets[step], &error); break;
    default: return 2;
    }
#endif
    assert(allocated_sdp == NULL);
    printf("ok=%d error=%d seq=%d sdp_calls=%d releases=%d exchange_calls=%d\n",
           result, error, currentSeqNumber, sdp_calls, sdp_releases, exchanged);
    return 0;
}
