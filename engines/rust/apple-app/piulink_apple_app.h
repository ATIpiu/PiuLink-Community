#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct PlAppleApp PlAppleApp;

/// Creates a new pure-Rust macOS/iOS Matte application controller.
PlAppleApp *pl_apple_app_create(int32_t is_ios);

/// Destroys a controller created by `pl_apple_app_create`.
void pl_apple_app_destroy(PlAppleApp *app);

/// Dispatches a macOS MatteWorkspace JSON message (`{"action": "...", ...}`)
/// and returns a newly allocated JSON response string (free with `pl_apple_app_free_string`).
char *pl_apple_app_dispatch_mac_json(PlAppleApp *app, const char *message_json);

/// Bounded-length variant of `pl_apple_app_dispatch_mac_json`.
char *pl_apple_app_dispatch_mac_json_len(PlAppleApp *app, const char *message_json, size_t len);

/// Dispatches an iOS PLMatteWebHome JSON command (`{"command": "...", ...}`)
/// and returns a newly allocated JSON response string (free with `pl_apple_app_free_string`).
char *pl_apple_app_dispatch_ios_json(PlAppleApp *app, const char *command_json);

/// Bounded-length variant of `pl_apple_app_dispatch_ios_json`.
char *pl_apple_app_dispatch_ios_json_len(PlAppleApp *app, const char *command_json, size_t len);

/// Serializes the full current `AppleAppState` to JSON (free with `pl_apple_app_free_string`).
char *pl_apple_app_state_json(const PlAppleApp *app);

/// Polls whether background runtime updates modified state since last check (returns 1 if dirty, 0 otherwise).
int32_t pl_apple_app_poll_dirty(PlAppleApp *app);

/// Frees a string returned by `pl_apple_app_*`.
void pl_apple_app_free_string(char *ptr);

#ifdef __cplusplus
}
#endif
