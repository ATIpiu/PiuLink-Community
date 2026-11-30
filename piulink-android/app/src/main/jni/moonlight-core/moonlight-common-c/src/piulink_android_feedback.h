#ifndef PIULINK_ANDROID_FEEDBACK_H
#define PIULINK_ANDROID_FEEDBACK_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
typedef struct {
    int kind;
    uint16_t controller;
    uint16_t first;
    uint16_t second;
    uint8_t motion_type;
    uint8_t rgb[3];
} PlFeedback;
int pl_feedback_kind(uint16_t packet_type, const uint16_t *types);
bool pl_feedback_can_collapse(int current_kind, uint16_t current_controller,
                              int next_kind, uint16_t next_controller);
bool pl_feedback_parse(int kind, const uint8_t *bytes, size_t length, PlFeedback *out);
#endif
