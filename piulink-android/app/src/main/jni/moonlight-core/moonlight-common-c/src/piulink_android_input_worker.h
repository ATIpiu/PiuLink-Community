#pragma once

// Include after PACKET_HOLDER. Rust never allocates or reinterprets holders.
typedef struct {
    bool (*interrupted)(void);
    uint64_t (*now)(void);
    void (*sleep)(uint32_t);
    void (*flush)(void);
    bool (*pendingControl)(void);
    bool (*queued)(void);
    PPACKET_HOLDER (*wait)(void);
    PPACKET_HOLDER (*peek)(void);
    PPACKET_HOLDER (*poll)(void);
    uint8_t *(*packet)(PPACKET_HOLDER, size_t *);
    void (*release)(PPACKET_HOLDER);
    bool (*send)(PPACKET_HOLDER, bool);
    bool (*relative)(PPACKET_HOLDER, bool *);
    void (*absolute)(PPACKET_HOLDER);
    void (*motion)(uint8_t, uint8_t, float *);
    void (*reliable)(PPACKET_HOLDER, bool);
    bool (*text)(PPACKET_HOLDER, const uint8_t *, size_t, bool);
    void (*invalidText)(uint8_t);
} PlAndroidInputOps;

void pl_android_input_worker(bool modern, const PlAndroidInputOps *);
