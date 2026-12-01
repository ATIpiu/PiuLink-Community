#pragma once

// The fields mirror AndroidInputState in Rust. The native input mutex protects
// access from both the producer calls and the sender worker.
typedef struct {
    struct {
        int32_t x, y;
        bool pending;
    } relative;
    struct {
        int16_t x, y, width, height;
        bool pending;
    } absolute;
    struct {
        float axes[3];
        bool pending;
    } sensors[16][2];
    float position[2];
    int32_t wheel;
} PlAndroidInputState;

typedef int32_t (*PlAndroidEnqueueInput)(const uint8_t* bytes, size_t length, uint8_t channel);

void pl_android_input_state_reset(PlAndroidInputState*);
int32_t pl_android_input_enqueue_relative(PlAndroidInputState*, int16_t, int16_t, bool, PlAndroidEnqueueInput);
bool pl_android_input_take_relative(PlAndroidInputState*, uint8_t*, bool, bool*);
int32_t pl_android_input_enqueue_position(PlAndroidInputState*, int16_t, int16_t, int16_t, int16_t,
                                         bool relative, PlAndroidEnqueueInput);
void pl_android_input_take_position(PlAndroidInputState*, uint8_t*);
int32_t pl_android_input_enqueue_sensor(PlAndroidInputState*, uint8_t, uint8_t, float, float, float,
                                       bool supported, PlAndroidEnqueueInput);
void pl_android_input_take_sensor(PlAndroidInputState*, uint8_t, uint8_t, float*);
int32_t pl_android_input_enqueue_wheel(PlAndroidInputState*, int16_t, bool modern, bool batched,
                                      PlAndroidEnqueueInput);
