#import <Foundation/Foundation.h>
#import "PLStreamEngine.h"

#include "../PiuLinkRust/integration/portable/piulink_portable.h"
#include <arpa/inet.h>
#include <pthread.h>
#include <stdatomic.h>

enum { maxFrames = 24, maxEntries = 8, maxFrameBytes = 8 * 1024 * 1024 };

typedef struct {
    DECODE_UNIT unit;
    LENTRY entries[maxEntries];
    size_t entryCount;
} Frame;

static atomic_bool usingRust;
static bool terminalCallbackSent; // guarded by callbackLock
static atomic_uintptr_t callbackGeneration;
static atomic_uintptr_t teardownGeneration;
static pthread_mutex_t callbackLock = PTHREAD_MUTEX_INITIALIZER;
static pthread_mutex_t frameLock = PTHREAD_MUTEX_INITIALIZER;
static Frame *frames[maxFrames];
static size_t frameCount;
static Frame *assembling;
static bool needsKeyframe;
static bool hasDiscardedFrame;
static int32_t discardedFrameNumber;
static uint32_t oversizeDropCount;
static bool hasFirstFrame;
static uint32_t timelineFrameNumber;
static uint64_t timelinePositionUs;
static uint32_t lastPresentedFrameNumber;
static uint64_t lastPresentationUs;
static unsigned frameRate;
static uint8_t colorSpace;
static CONNECTION_LISTENER_CALLBACKS connectionCallbacks;
static DECODER_RENDERER_CALLBACKS videoCallbacks;
static int (*initializePcm)(int, int);
static void (*submitPcm)(const int16_t *, size_t);
static void (*releasePcm)(void);

static void freeFrame(Frame *frame) {
    if (!frame) return;
    for (size_t i = 0; i < frame->entryCount; i++) free(frame->entries[i].data);
    free(frame);
}

static void resetFrames(void) {
    for (size_t i = 0; i < frameCount; i++) freeFrame(frames[i]);
    frameCount = 0;
    if (assembling) {
        discardedFrameNumber = assembling->unit.frameNumber;
        hasDiscardedFrame = true;
    }
    freeFrame(assembling);
    assembling = NULL;
    needsKeyframe = true;
}

static bool callbackIsActive(void *context) {
    return atomic_load(&usingRust) && (uintptr_t)context == atomic_load(&callbackGeneration);
}

static bool callbackAllowsTeardown(void *context) {
    uintptr_t gen = (uintptr_t)context;
    if (gen == 0) return false;
    if (callbackIsActive(context)) return true;
    uintptr_t td = atomic_load(&teardownGeneration);
    return td != 0 && gen == td;
}

static int submitFragment(void *context, const uint8_t *bytes, size_t size, int32_t type,
    int32_t number, int32_t kind, uint16_t latency, int64_t received, int64_t enqueued) {
    if (!callbackIsActive(context)) return DR_OK;
    if (!bytes || !size || size > maxFrameBytes ||
        (type != BUFFER_TYPE_PICDATA && type != BUFFER_TYPE_SPS && type != BUFFER_TYPE_PPS &&
         type != BUFFER_TYPE_VPS)) return DR_NEED_IDR;

    pthread_mutex_lock(&frameLock);
    if (hasDiscardedFrame) {
        if (number == discardedFrameNumber) goto needKeyframe;
        hasDiscardedFrame = false;
    }
    if (type == BUFFER_TYPE_PICDATA && needsKeyframe && kind != FRAME_TYPE_IDR) {
        freeFrame(assembling);
        assembling = NULL;
        pthread_mutex_unlock(&frameLock);
        return DR_NEED_IDR;
    }
    if (!assembling || assembling->unit.frameNumber != number) {
        freeFrame(assembling);
        assembling = calloc(1, sizeof(*assembling));
        if (!assembling) goto needKeyframe;
        assembling->unit.frameNumber = number;
        assembling->unit.frameType = kind;
        assembling->unit.frameHostProcessingLatency = latency;
        assembling->unit.enqueueTimeUs = LiGetMicroseconds();
        uint64_t elapsed = enqueued > received ? (uint64_t)(enqueued - received) * 1000 : 0;
        assembling->unit.receiveTimeUs = assembling->unit.enqueueTimeUs - MIN(elapsed, assembling->unit.enqueueTimeUs);
        assembling->unit.colorspace = colorSpace;
    }
    if (assembling->entryCount == maxEntries || size > maxFrameBytes - (size_t)assembling->unit.fullLength) {
        oversizeDropCount++;
        if (oversizeDropCount <= 3 || (oversizeDropCount % 30) == 0) {
            NSLog(@"PiuLink video fragment dropped (frame %d, size=%zu, entries=%zu, drops=%u); requesting IDR",
                  number, size, assembling->entryCount, oversizeDropCount);
        }
        goto needKeyframe;
    }
    char *copy = malloc(size);
    if (!copy) goto needKeyframe;
    memcpy(copy, bytes, size);
    LENTRY *entry = &assembling->entries[assembling->entryCount++];
    entry->data = copy;
    entry->length = (int)size;
    entry->bufferType = type;
    assembling->unit.fullLength += (int)size;

    if (type == BUFFER_TYPE_PICDATA) {
        if (frameCount == maxFrames) {
            if (kind != FRAME_TYPE_IDR) {
                freeFrame(assembling);
                assembling = NULL;
                needsKeyframe = true;
                pthread_mutex_unlock(&frameLock);
                return DR_NEED_IDR;
            }
            // Preserve the freshly received IDR keyframe while dropping stale queued frames.
            for (size_t i = 0; i < frameCount; i++) freeFrame(frames[i]);
            frameCount = 0;
        }
        if (!hasFirstFrame) {
            timelineFrameNumber = (uint32_t)number;
            timelinePositionUs = 0;
            hasFirstFrame = true;
        }
        int32_t signedOffset = (int32_t)((uint32_t)number - timelineFrameNumber);
        if (signedOffset < 0) {
            timelineFrameNumber = (uint32_t)number;
            timelinePositionUs = lastPresentationUs;
            signedOffset = 0;
        }
        assembling->unit.presentationTimeUs = timelinePositionUs + (uint64_t)(uint32_t)signedOffset * 1000000 / frameRate;
        lastPresentedFrameNumber = (uint32_t)number;
        lastPresentationUs = assembling->unit.presentationTimeUs;
        assembling->unit.bufferList = assembling->entries;
        for (size_t i = 1; i < assembling->entryCount; i++) {
            assembling->entries[i - 1].next = &assembling->entries[i];
        }
        frames[frameCount++] = assembling;
        assembling = NULL;
        needsKeyframe = false;
        oversizeDropCount = 0;
    }
    pthread_mutex_unlock(&frameLock);
    return DR_OK;

needKeyframe:
    resetFrames();
    pthread_mutex_unlock(&frameLock);
    return DR_NEED_IDR;
}

static void stageStarting(void *context, int32_t stage) {
    pthread_mutex_lock(&callbackLock);
    void (*fn)(int) = callbackIsActive(context) ? connectionCallbacks.stageStarting : NULL;
    pthread_mutex_unlock(&callbackLock);
    if (!fn) return;
    @autoreleasepool { fn(stage); }
}

static void stageComplete(void *context, int32_t stage) {
    pthread_mutex_lock(&callbackLock);
    void (*fn)(int) = callbackIsActive(context) ? connectionCallbacks.stageComplete : NULL;
    pthread_mutex_unlock(&callbackLock);
    if (!fn) return;
    @autoreleasepool { fn(stage); }
}

static void stageFailed(void *context, int32_t stage, int32_t error) {
    pthread_mutex_lock(&callbackLock);
    void (*fn)(int, int) = callbackIsActive(context) && !terminalCallbackSent ? connectionCallbacks.stageFailed : NULL;
    if (fn) terminalCallbackSent = true;
    pthread_mutex_unlock(&callbackLock);
    if (!fn) return;
    @autoreleasepool { fn(stage, error); }
}

static void connectionStarted(void *context) {
    pthread_mutex_lock(&callbackLock);
    bool active = callbackIsActive(context);
    void (*fn)(void) = active ? connectionCallbacks.connectionStarted : NULL;
    pthread_mutex_unlock(&callbackLock);
    if (!active) return;
    @autoreleasepool {
        NSLog(@"PiuLink shared Rust client stream started");
        if (fn) {
            fn();
        }
    }
}

static void connectionTerminated(void *context, int32_t error) {
    pthread_mutex_lock(&callbackLock);
    void (*fn)(int) = callbackIsActive(context) && !terminalCallbackSent ? connectionCallbacks.connectionTerminated : NULL;
    if (fn) terminalCallbackSent = true;
    pthread_mutex_unlock(&callbackLock);
    if (!fn) return;
    @autoreleasepool { fn(error); }
}

static void connectionStatus(void *context, int32_t status) {
    pthread_mutex_lock(&callbackLock);
    void (*fn)(int) = callbackIsActive(context) ? connectionCallbacks.connectionStatusUpdate : NULL;
    pthread_mutex_unlock(&callbackLock);
    if (!fn) return;
    @autoreleasepool { fn(status); }
}

static void rumble(void *context, uint16_t id, uint16_t low, uint16_t high) {
    pthread_mutex_lock(&callbackLock);
    void (*fn)(unsigned short, unsigned short, unsigned short) = callbackIsActive(context) ? connectionCallbacks.rumble : NULL;
    pthread_mutex_unlock(&callbackLock);
    if (!fn) return;
    @autoreleasepool { fn(id, low, high); }
}

static void rumbleTriggers(void *context, uint16_t id, uint16_t left, uint16_t right) {
    pthread_mutex_lock(&callbackLock);
    void (*fn)(uint16_t, uint16_t, uint16_t) = callbackIsActive(context) ? connectionCallbacks.rumbleTriggers : NULL;
    pthread_mutex_unlock(&callbackLock);
    if (!fn) return;
    @autoreleasepool { fn(id, left, right); }
}

static void setMotionEventState(void *context, uint16_t controller, uint8_t motionType, uint16_t rate) {
    pthread_mutex_lock(&callbackLock);
    void (*fn)(uint16_t, uint8_t, uint16_t) = callbackIsActive(context) ? connectionCallbacks.setMotionEventState : NULL;
    pthread_mutex_unlock(&callbackLock);
    if (!fn) return;
    @autoreleasepool { fn(controller, motionType, rate); }
}

static void setControllerLed(void *context, uint16_t controller, uint8_t red, uint8_t green, uint8_t blue) {
    pthread_mutex_lock(&callbackLock);
    void (*fn)(uint16_t, uint8_t, uint8_t, uint8_t) = callbackIsActive(context) ? connectionCallbacks.setControllerLED : NULL;
    pthread_mutex_unlock(&callbackLock);
    if (!fn) return;
    @autoreleasepool { fn(controller, red, green, blue); }
}

static int32_t videoSetup(void *context, int32_t format, int32_t width, int32_t height, int32_t fps) {
    pthread_mutex_lock(&callbackLock);
    int (*fn)(int, int, int, int, void *, int) = callbackIsActive(context) ? videoCallbacks.setup : NULL;
    pthread_mutex_unlock(&callbackLock);
    if (!fn) return -1;
    @autoreleasepool { return fn(format, width, height, fps, NULL, 0); }
}

static void videoStart(void *context) {
    pthread_mutex_lock(&callbackLock);
    void (*fn)(void) = callbackIsActive(context) ? videoCallbacks.start : NULL;
    pthread_mutex_unlock(&callbackLock);
    if (!fn) return;
    @autoreleasepool { fn(); }
}

static void videoStop(void *context) {
    pthread_mutex_lock(&callbackLock);
    void (*fn)(void) = NULL;
    if (callbackAllowsTeardown(context)) {
        fn = videoCallbacks.stop;
        videoCallbacks.stop = NULL;
    }
    pthread_mutex_unlock(&callbackLock);
    if (!fn) return;
    @autoreleasepool { fn(); }
}

static int32_t audioInit(void *context, int32_t audio, int32_t rate, int32_t samples) {
    pthread_mutex_lock(&callbackLock);
    int (*fn)(int, int) = callbackIsActive(context) ? initializePcm : NULL;
    pthread_mutex_unlock(&callbackLock);
    if (!fn) return -1;
    if (audio != AUDIO_CONFIGURATION_STEREO) return -1;
    @autoreleasepool { return fn(rate, samples); }
}

static void audioPlay(void *context, const int16_t *bytes, size_t count) {
    pthread_mutex_lock(&callbackLock);
    void (*fn)(const int16_t *, size_t) = callbackIsActive(context) ? submitPcm : NULL;
    pthread_mutex_unlock(&callbackLock);
    if (!fn) return;
    fn(bytes, count);
}

static void audioCleanup(void *context) {
    pthread_mutex_lock(&callbackLock);
    void (*fn)(void) = NULL;
    if (callbackAllowsTeardown(context)) {
        fn = releasePcm;
        releasePcm = NULL;
    }
    pthread_mutex_unlock(&callbackLock);
    if (!fn) return;
    @autoreleasepool { fn(); }
}

static bool isLoopbackHostAddress(const char *rawAddress) {
    if (!rawAddress || !rawAddress[0]) return false;
    if (strcasecmp(rawAddress, "localhost") == 0) return true;
    char hostBuf[128];
    size_t len = strlen(rawAddress);
    if (len >= sizeof(hostBuf)) return false;
    if (rawAddress[0] == '[' && len >= 2 && rawAddress[len - 1] == ']') {
        memcpy(hostBuf, rawAddress + 1, len - 2);
        hostBuf[len - 2] = '\0';
    } else {
        memcpy(hostBuf, rawAddress, len + 1);
    }
    struct in_addr v4;
    if (inet_pton(AF_INET, hostBuf, &v4) == 1) {
        return (ntohl(v4.s_addr) >> 24) == 127;
    }
    struct in6_addr v6;
    if (inet_pton(AF_INET6, hostBuf, &v6) == 1) {
        static const uint8_t kLoopback6[16] = {0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1};
        if (memcmp(v6.s6_addr, kLoopback6, 16) == 0) return true;
        // IPv4-mapped IPv6 ::ffff:127.0.0.0/8
        static const uint8_t kV4MappedPrefix[12] = {0,0,0,0,0,0,0,0,0,0,0xff,0xff};
        if (memcmp(v6.s6_addr, kV4MappedPrefix, 12) == 0 && v6.s6_addr[12] == 127) {
            return true;
        }
    }
    return false;
}

bool PLRustSessionActive(void) { return atomic_load(&usingRust); }

int PLStartRustSession(PSERVER_INFORMATION server, PSTREAM_CONFIGURATION config,
    PCONNECTION_LISTENER_CALLBACKS listener, PDECODER_RENDERER_CALLBACKS video,
    int (*initPcm)(int, int), void (*playPcm)(const int16_t *, size_t), void (*cleanupPcm)(void),
    NSDictionary *hostPrefs, BOOL *notifyFailure) {
    *notifyFailure = NO;
    pthread_mutex_lock(&frameLock);
    resetFrames();
    hasDiscardedFrame = false;
    hasFirstFrame = false;
    oversizeDropCount = 0;
    frameRate = (unsigned)MAX(1, config->fps);
    colorSpace = (uint8_t)config->colorSpace;
    pthread_mutex_unlock(&frameLock);

    pthread_mutex_lock(&callbackLock);
    terminalCallbackSent = false;
    connectionCallbacks = *listener;
    videoCallbacks = *video;
    initializePcm = initPcm;
    submitPcm = playPcm;
    releasePcm = cleanupPcm;
    pthread_mutex_unlock(&callbackLock);

    PlClientCallbacks callbacks = {
        .context = (void *)(atomic_fetch_add(&callbackGeneration, 1) + 1),
        .stage_starting = stageStarting,
        .stage_complete = stageComplete,
        .stage_failed = stageFailed,
        .connection_started = connectionStarted,
        .connection_terminated = connectionTerminated,
        .connection_status_update = connectionStatus,
        .rumble = rumble,
        .rumble_triggers = rumbleTriggers,
        .set_motion_event_state = listener->setMotionEventState ? setMotionEventState : NULL,
        .set_controller_led = listener->setControllerLED ? setControllerLed : NULL,
        .dr_setup = videoSetup,
        .dr_start = videoStart,
        .dr_stop = videoStop,
        .dr_submit_decode_unit = submitFragment,
        .ar_init = audioInit,
        .ar_cleanup = audioCleanup,
        .ar_play_sample = audioPlay,
    };
    const uint8_t *iv = (const uint8_t *)config->remoteInputAesIv;
    int resolvedPacketSize = config->packetSize;
    if (isLoopbackHostAddress(server->address)) {
        if (resolvedPacketSize <= 0 || resolvedPacketSize > 1024) {
            resolvedPacketSize = 1024;
        }
    }
    PlClientStartConfig params = {
        .address = server->address,
        .app_version = server->serverInfoAppVersion,
        .rtsp_session_url = server->rtspSessionUrl,
        .server_codec_modes = (uint32_t)server->serverCodecModeSupport,
        .width = config->width, .height = config->height, .fps = config->fps,
        .bitrate_kbps = config->bitrate, .packet_size = resolvedPacketSize,
        .streaming_remotely = config->streamingRemotely,
        .audio_configuration = config->audioConfiguration,
        .supported_video_formats = config->supportedVideoFormats,
        .client_refresh_rate_x100 = config->clientRefreshRateX100,
        .ri_key_id = (uint32_t)iv[0] << 24 | (uint32_t)iv[1] << 16 | (uint32_t)iv[2] << 8 | iv[3],
        // Advertise the slice count only. Recovery requests a fresh IDR.
        .video_capabilities = (int32_t)((uint32_t)video->capabilities & 0xFF000000U),
        .color_space = config->colorSpace, .color_range = config->colorRange,
    };
    memcpy(params.ri_aes_key, config->remoteInputAesKey, sizeof(params.ri_aes_key));

    atomic_store(&usingRust, true);
    // The caller has already verified the direct LAN route for this engine.
    NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
    NSInteger bitrateMode = PLBitrateMode(defaults);
    BOOL holdLossQuality = [defaults objectForKey:@"PiuLink.HoldLossQuality"] == nil ||
        [defaults boolForKey:@"PiuLink.HoldLossQuality"];
    if ([hostPrefs[@"autoBitrate"] isKindOfClass:NSNumber.class]) {
        if (![hostPrefs[@"autoBitrate"] boolValue]) {
            bitrateMode = 0;
        } else {
            NSString *mode = hostPrefs[@"autoBitrateMode"];
            bitrateMode = [mode isEqual:@"smooth"] ? 1 : ([mode isEqual:@"quality"] ? 3 : 2);
        }
    }
    if ([hostPrefs[@"holdLossQuality"] isKindOfClass:NSNumber.class]) {
        holdLossQuality = [hostPrefs[@"holdLossQuality"] boolValue];
    }
    // pl_client_engine_start_with_bitrate tuning: -1 fixed, 0 balanced, 1 quality, 2 stability
    int tuning = -1;
    if (bitrateMode == 1) {
        tuning = holdLossQuality ? 0 : 2;
    } else if (bitrateMode == 2) {
        tuning = 0;
    } else if (bitrateMode == 3) {
        tuning = 1;
    }
    int status = pl_client_engine_register_callbacks(&callbacks)
        ? pl_client_engine_start_with_bitrate(&params, tuning) : -1;
    if (status) {
        pthread_mutex_lock(&callbackLock);
        *notifyFailure = !terminalCallbackSent;
        terminalCallbackSent = true;
        pthread_mutex_unlock(&callbackLock);
        PLStopRustSession();
    }
    return status;
}

void PLUpdateRustFrameRate(int fps) {
    if (fps <= 0) return;
    pthread_mutex_lock(&frameLock);
    if (hasFirstFrame && frameRate != (unsigned)fps) {
        timelinePositionUs = lastPresentationUs;
        timelineFrameNumber = lastPresentedFrameNumber;
    }
    frameRate = (unsigned)fps;
    pthread_mutex_unlock(&frameLock);
}

extern int32_t pl_client_engine_send_piulink_control(int32_t op, int32_t value);
extern int32_t pl_client_engine_get_piulink_ack(int32_t op);

void PLSendPiuLinkControl(int op, int value) {
    if (!PLRustSessionActive()) return;
    pl_client_engine_send_piulink_control(op, value);
}

int PLGetPiuLinkControlAck(int op) {
    if (!PLRustSessionActive()) return -1;
    return pl_client_engine_get_piulink_ack(op);
}

void PLStopRustSession(void) {
    uintptr_t stoppingGen = atomic_fetch_add(&callbackGeneration, 1);
    atomic_store(&teardownGeneration, stoppingGen);
    pl_client_engine_stop();
    atomic_store(&teardownGeneration, 0);
    atomic_store(&usingRust, false);
    void (*fallbackVideoStop)(void) = NULL;
    void (*fallbackAudioCleanup)(void) = NULL;
    pthread_mutex_lock(&callbackLock);
    fallbackVideoStop = videoCallbacks.stop;
    fallbackAudioCleanup = releasePcm;
    memset(&connectionCallbacks, 0, sizeof(connectionCallbacks));
    memset(&videoCallbacks, 0, sizeof(videoCallbacks));
    initializePcm = NULL;
    submitPcm = NULL;
    releasePcm = NULL;
    pthread_mutex_unlock(&callbackLock);
    if (stoppingGen != 0 && (fallbackVideoStop || fallbackAudioCleanup)) {
        @autoreleasepool {
            if (fallbackVideoStop) fallbackVideoStop();
            if (fallbackAudioCleanup) fallbackAudioCleanup();
        }
    }
    pthread_mutex_lock(&frameLock);
    resetFrames();
    pthread_mutex_unlock(&frameLock);
}

void PLInterruptRustSession(void) {
    pthread_mutex_lock(&callbackLock);
    terminalCallbackSent = true;
    pthread_mutex_unlock(&callbackLock);
    pl_client_engine_interrupt();
}

bool PLPollRustVideoFrame(VIDEO_FRAME_HANDLE *handle, PDECODE_UNIT *unit) {
    pthread_mutex_lock(&frameLock);
    bool available = frameCount > 0;
    if (available) {
        Frame *frame = frames[0];
        memmove(frames, frames + 1, (--frameCount) * sizeof(*frames));
        *handle = frame;
        *unit = &frame->unit;
    }
    pthread_mutex_unlock(&frameLock);
    return available;
}

void PLCompleteRustVideoFrame(VIDEO_FRAME_HANDLE handle, int status) {
    freeFrame(handle);
    if (status != DR_OK && PLRustSessionActive()) {
        pthread_mutex_lock(&frameLock);
        resetFrames();
        pthread_mutex_unlock(&frameLock);
        pl_client_engine_request_idr();
    }
}

int PLPendingRustVideoFrames(void) {
    pthread_mutex_lock(&frameLock);
    int count = (int)frameCount;
    pthread_mutex_unlock(&frameLock);
    return count;
}

void PLRequestIdrFrame(void) {
    if (!PLRustSessionActive()) {
        LiRequestIdrFrame();
        return;
    }
    pthread_mutex_lock(&frameLock);
    resetFrames();
    pthread_mutex_unlock(&frameLock);
    pl_client_engine_request_idr();
}

bool PLGetEstimatedRttInfo(uint32_t *rtt, uint32_t *variance) {
    if (!PLRustSessionActive()) return LiGetEstimatedRttInfo(rtt, variance);
    int64_t packed = pl_client_engine_estimated_rtt();
    if (packed == -1) return false;
    if (rtt) *rtt = (uint32_t)((uint64_t)packed >> 32);
    if (variance) *variance = (uint32_t)packed;
    return true;
}

int PLSendMouseMoveEvent(short dx, short dy) {
    if (!PLRustSessionActive()) return LiSendMouseMoveEvent(dx, dy);
    pl_client_engine_send_mouse_move(dx, dy);
    return 0;
}

int PLSendMousePositionEvent(short x, short y, short width, short height) {
    if (!PLRustSessionActive()) return LiSendMousePositionEvent(x, y, width, height);
    pl_client_engine_send_mouse_position(x, y, width, height);
    return 0;
}

int PLSendMouseButtonEvent(char action, int button) {
    if (!PLRustSessionActive()) return LiSendMouseButtonEvent(action, button);
    pl_client_engine_send_mouse_button(action, (uint8_t)button);
    return 0;
}

int PLSendKeyboardEvent(short code, char action, char modifiers) {
    return PLSendKeyboardEvent2(code, action, modifiers, 0);
}

int PLSendKeyboardEvent2(short code, char action, char modifiers, char flags) {
    if (!PLRustSessionActive()) return LiSendKeyboardEvent2(code, action, modifiers, flags);
    pl_client_engine_send_keyboard(code, action, modifiers, flags);
    return 0;
}

int PLSendUtf8TextEvent(const char *text, unsigned int length) {
    if (!PLRustSessionActive()) return LiSendUtf8TextEvent(text, length);
    pl_client_engine_send_utf8((const uint8_t *)text, length);
    return 0;
}

int PLSendScrollEvent(signed char clicks) {
    return PLRustSessionActive() ? PLSendHighResScrollEvent((short)clicks * 120) : LiSendScrollEvent(clicks);
}

int PLSendHScrollEvent(signed char clicks) {
    return PLRustSessionActive() ? PLSendHighResHScrollEvent((short)clicks * 120) : LiSendHScrollEvent(clicks);
}

int PLSendHighResScrollEvent(short clicks) {
    if (!PLRustSessionActive()) return LiSendHighResScrollEvent(clicks);
    pl_client_engine_send_scroll(clicks);
    return 0;
}

int PLSendHighResHScrollEvent(short clicks) {
    if (!PLRustSessionActive()) return LiSendHighResHScrollEvent(clicks);
    pl_client_engine_send_hscroll(clicks);
    return 0;
}

int PLSendMultiControllerEvent(short slot, short mask, int buttons, unsigned char lt, unsigned char rt,
    short lx, short ly, short rx, short ry) {
    if (!PLRustSessionActive()) return LiSendMultiControllerEvent(slot, mask, buttons, lt, rt, lx, ly, rx, ry);
    pl_client_engine_send_multi_controller(slot, mask, buttons, lt, rt, lx, ly, rx, ry);
    return 0;
}

uint32_t PLGetHostFeatureFlags(void) {
    return PLRustSessionActive() ? pl_client_engine_host_feature_flags() : LiGetHostFeatureFlags();
}

int PLSendTouchEvent(uint8_t event, uint32_t pointer, float x, float y,
    float pressure, float major, float minor, uint16_t rotation) {
    if (!PLRustSessionActive()) return LiSendTouchEvent(event, pointer, x, y, pressure, major, minor, rotation);
    return pl_client_engine_send_touch(event, pointer, x, y, pressure, major, minor, rotation);
}

int PLSendPenEvent(uint8_t event, uint8_t tool, uint8_t buttons, float x, float y,
    float pressure, float major, float minor, uint16_t rotation, uint8_t tilt) {
    if (!PLRustSessionActive()) return LiSendPenEvent(event, tool, buttons, x, y, pressure, major, minor, rotation, tilt);
    return pl_client_engine_send_pen(event, tool, buttons, x, y, pressure, major, minor, rotation, tilt);
}

int PLSendControllerArrivalEvent(uint8_t slot, uint16_t activeMask, uint8_t controllerType,
    uint32_t buttons, uint16_t capabilities) {
    if (!PLRustSessionActive()) return LiSendControllerArrivalEvent(slot, activeMask, controllerType, buttons, capabilities);
    return pl_client_engine_send_controller_arrival(slot, activeMask, controllerType, buttons, capabilities);
}

int PLSendControllerBatteryEvent(uint8_t slot, uint8_t batteryState, uint8_t batteryPercentage) {
    if (!PLRustSessionActive()) return LiSendControllerBatteryEvent(slot, batteryState, batteryPercentage);
    return pl_client_engine_send_controller_battery(slot, batteryState, batteryPercentage);
}

int PLSendControllerMotionEvent(uint8_t slot, uint8_t motionType, float x, float y, float z) {
    if (!PLRustSessionActive()) return LiSendControllerMotionEvent(slot, motionType, x, y, z);
    return pl_client_engine_send_controller_motion(slot, motionType, x, y, z);
}

int PLSendControllerTouchEvent(uint8_t slot, uint8_t event, uint32_t pointer, float x, float y, float pressure) {
    if (!PLRustSessionActive()) return LiSendControllerTouchEvent(slot, event, pointer, x, y, pressure);
    return pl_client_engine_send_controller_touch(slot, event, pointer, x, y, pressure);
}
