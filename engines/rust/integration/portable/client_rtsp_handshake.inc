typedef struct {
    int32_t major, minor, patch, bitrate, channels;
    bool slowOpus, remote;
} PlRtspHandshakeConfiguration;

typedef struct {
    void (*prepare)(void *, bool, int32_t, bool);
    int32_t (*openEnet)(void);
    int32_t (*exchange)(void *, int32_t, const char *);
    void (*cleanup)(void);
} PlRtspHandshakeOperations;

extern int32_t pl_client_rtsp_handshake(void *, const PlRtspHandshakeConfiguration *,
                                        const PlRtspHandshakeOperations *);

enum {
    PL_RTSP_OPTIONS, PL_RTSP_DESCRIBE, PL_RTSP_AUDIO, PL_RTSP_VIDEO,
    PL_RTSP_CONTROL, PL_RTSP_ANNOUNCE, PL_RTSP_PLAY_ALL, PL_RTSP_PLAY_VIDEO,
    PL_RTSP_PLAY_AUDIO,
};

static int32_t rtspExchange(void *context, int32_t step, const char *target) {
    static const char *labels[] = {
        "OPTIONS", "DESCRIBE", "SETUP streamid=audio", "SETUP streamid=video",
        "SETUP streamid=control", "ANNOUNCE", "PLAY", "PLAY streamid=video",
        "PLAY streamid=audio",
    };
    RTSP_MESSAGE response = {0};
    int error = -1;
    int result = 0;
    bool ok;
    switch (step) {
    case PL_RTSP_OPTIONS: ok = requestOptions(&response, &error); break;
    case PL_RTSP_DESCRIBE: ok = requestDescribe(&response, &error); break;
    case PL_RTSP_AUDIO:
    case PL_RTSP_VIDEO:
    case PL_RTSP_CONTROL: ok = setupStream(&response, (char *)target, &error); break;
    case PL_RTSP_ANNOUNCE: ok = sendVideoAnnounce(&response, (char *)target, &error); break;
    case PL_RTSP_PLAY_ALL:
    case PL_RTSP_PLAY_VIDEO:
    case PL_RTSP_PLAY_AUDIO: ok = playStream(&response, (char *)target, &error); break;
    default: return -1;
    }

    if (!ok) {
        Limelog("RTSP %s request failed: %d\n", labels[step], error);
        return error == 0 ? -1 : error;
    }
    if (response.message.response.statusCode != 200) {
        result = response.message.response.statusCode;
        Limelog("RTSP %s%s failed: %d\n", labels[step], step < PL_RTSP_PLAY_ALL ? " request" : "", result);
        // Status zero is not a success, even when a legacy parser accepts it.
        if (result == 0)
            result = -1;
    } else {
        switch (step) {
        case PL_RTSP_DESCRIBE: result = rtspDescribeEffects(context, &response); break;
        case PL_RTSP_AUDIO: result = rtspAudioEffects(&response); break;
        case PL_RTSP_VIDEO: rtspVideoEffects(&response); break;
        case PL_RTSP_CONTROL: rtspControlEffects(&response); break;
        }
    }
    freeMessage(&response);
    return result;
}

int performRtspHandshake(PSERVER_INFORMATION serverInfo) {
    static const PlRtspHandshakeOperations ops = {
        rtspPrepare, rtspOpenEnet, rtspExchange, rtspCleanup,
    };
    LC_ASSERT(RtspPortNumber != 0);
    LC_ASSERT(StreamConfig.streamingRemotely != STREAM_CFG_AUTO);
    const PlRtspHandshakeConfiguration config = {
        AppVersionQuad[0], AppVersionQuad[1], AppVersionQuad[2],
        StreamConfig.bitrate, CHANNEL_COUNT_FROM_AUDIO_CONFIGURATION(StreamConfig.audioConfiguration),
        (AudioCallbacks.capabilities & CAPABILITY_SLOW_OPUS_DECODER) != 0,
        StreamConfig.streamingRemotely == STREAM_CFG_REMOTE,
    };
    return pl_client_rtsp_handshake(serverInfo, &config, &ops);
}
