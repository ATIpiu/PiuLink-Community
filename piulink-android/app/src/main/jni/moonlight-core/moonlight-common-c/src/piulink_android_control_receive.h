#pragma once

typedef struct {
    uint16_t feedbackTypes[5];
    uint16_t termination;
    bool modern;
    bool encrypted;
    bool sunshine;
} PlAndroidControlReceiveConfig;

typedef struct {
    void* packet;
    uint8_t* data;
    size_t length;
    int32_t kind;
    uint32_t waitMs;
    bool disconnectPending;
    bool hasIntercept;
} PlAndroidControlEvent;

typedef struct {
    bool (*interrupted)(void);
    void (*lock)(void);
    void (*unlock)(void);
    int32_t (*service)(uint32_t, PlAndroidControlEvent*);
    void (*waitReadable)(uint32_t);
    void (*removeIntercept)(void);
    int32_t (*socketError)(void);
    uint8_t* (*open)(uint8_t*, int32_t, int32_t*);
    void (*releasePacket)(void*, bool);
    void (*releasePayload)(void*);
    void (*log)(uint8_t, uint32_t);
    void (*ack)(uint32_t, int32_t);
    void (*hdr)(bool, const uint16_t*);
    void (*queueAsync)(uint8_t*, int32_t, int32_t);
    void (*disconnectNow)(void);
    void (*terminated)(int32_t);
} PlAndroidControlReceiveOps;

enum {
    PL_ANDROID_CONTROL_RUNT,
    PL_ANDROID_CONTROL_ENCRYPTED_RUNT,
    PL_ANDROID_CONTROL_UNENCRYPTED,
    PL_ANDROID_CONTROL_DECRYPT_FAILED,
    PL_ANDROID_CONTROL_EXTENDED_TERMINATION,
    PL_ANDROID_CONTROL_SHORT_TERMINATION,
    PL_ANDROID_CONTROL_RUNT_TERMINATION,
    PL_ANDROID_CONTROL_TIMEOUT,
    PL_ANDROID_CONTROL_FAILED,
    PL_ANDROID_CONTROL_DISCONNECTED,
};

void pl_android_control_receive(const PlAndroidControlReceiveConfig*, const PlAndroidControlReceiveOps*);
