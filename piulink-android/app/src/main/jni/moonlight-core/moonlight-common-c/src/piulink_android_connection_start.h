#pragma once

typedef struct {
    const char* version;
    const char* url;
    int32_t* packetSize;
    int32_t* height;
    int32_t* videoCapabilities;
    int32_t width;
    int32_t audioConfiguration;
    int32_t supportedVideoFormats;
    int32_t decoderCapabilities;
    int32_t serverCodecModes;
    bool hasSubmit;
} PlAndroidConnectionRequest;

typedef struct {
    bool (*prepare)(void*, const int32_t*, uint16_t);
    void (*log)(void*, uint8_t, int32_t, int32_t);
    int32_t (*stage)(void*, uint8_t);
    void (*notify)(uint8_t, uint8_t, int32_t);
    void (*stop)(void);
    int32_t (*mouseMove)(int16_t, int16_t);
    void (*sleep)(int32_t);
    void (*connected)(void);
} PlAndroidConnectionOps;

enum {
    PL_ANDROID_PULL_WITH_SUBMIT,
    PL_ANDROID_PULL_WITH_DIRECT,
    PL_ANDROID_MISSING_SERVER_CODEC,
    PL_ANDROID_MISSING_VERSION,
    PL_ANDROID_ADDRESS_ALLOCATION_FAILED,
    PL_ANDROID_INVALID_AUDIO,
    PL_ANDROID_INVALID_PACKET_SIZE,
    PL_ANDROID_ODD_HEIGHT,
    PL_ANDROID_LARGE_AVC,
    PL_ANDROID_ABOVE_8K,
    PL_ANDROID_GFE_AVC_4K,
};

int32_t pl_android_connection_start(void*, const PlAndroidConnectionRequest*, const PlAndroidConnectionOps*);
int32_t pl_android_connection_packet_cap(int32_t* route, bool (*privateRoute)(void));
