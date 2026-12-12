#pragma once

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
    uint8_t key;
    uint8_t modifiers;
    uint8_t flags;
    int32_t send;
} PlAppleMappedKey;

typedef struct {
    uint8_t destination[256];
    uint8_t held[256];
    uint8_t owners[256];
    int32_t active;
} PlAppleKeyMapping;

typedef struct {
    uint32_t timeline_frame_number;
    uint32_t last_presented_frame_number;
    uint64_t timeline_position_us;
    uint64_t last_presentation_us;
    uint32_t frame_rate;
    uint8_t has_first_frame;
} PlAppleVideoTimeline;

void pl_apple_key_mapping_reset(PlAppleKeyMapping *map);
void pl_apple_key_mapping_set(PlAppleKeyMapping *map, uint8_t source, uint8_t target);
void pl_apple_key_mapping_clear_keys(PlAppleKeyMapping *map);
PlAppleMappedKey pl_apple_key_mapping_event(PlAppleKeyMapping *map, uint8_t source, int32_t down,
                                            uint8_t modifiers, uint8_t flags);

void pl_apple_video_timeline_reset(PlAppleVideoTimeline *state, uint32_t fps);
void pl_apple_video_timeline_update_fps(PlAppleVideoTimeline *state, uint32_t fps);
uint64_t pl_apple_video_timeline_submit(PlAppleVideoTimeline *state, uint32_t frame_number);

int32_t pl_apple_host_port_valid(uint16_t port);
double pl_apple_sanitize_telemetry_double(double value);
int32_t pl_apple_mac_action_supported(const char *action);
int32_t pl_apple_ios_command_supported(const char *command);

#ifdef __cplusplus
}
#endif
