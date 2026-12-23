#ifndef PIULINK_VIRTUAL_DISPLAY_H
#define PIULINK_VIRTUAL_DISPLAY_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/// Updates an active `CGVirtualDisplay` instance's resolution, refresh rate,
/// and HiDPI mode in-place via `applySettings:` without tearing down the
/// virtual display.
///
/// `display_handle` must be a non-null `CGVirtualDisplay*` bridged as `void*`.
/// Returns `true` when `applySettings:` succeeds.
bool piulink_virtual_display_update_mode(
    void *display_handle,
    uint32_t width,
    uint32_t height,
    double refresh_rate,
    uint32_t hidpi
);

#ifdef __cplusplus
}
#endif

#endif // PIULINK_VIRTUAL_DISPLAY_H
