#pragma once
#include <stdbool.h>
#include <stdint.h>

#define PL_REPLAY_MAX_JUMP UINT32_C(1048576)

// One receive window per control channel direction and session, on its receive thread.
// SECURITY CONTRACT: MUST ONLY be called AFTER AEAD tag verification succeeds.
// Calling before authentication would allow an unauthenticated attacker to advance
// `window->newest` and cause denial-of-service.
typedef struct { uint64_t seen; uint32_t newest; } PlReplayWindow;
static inline bool pl_accept_authenticated(PlReplayWindow *window, uint32_t seq) {
    // Sequence numbers start at zero on some hosts. The seen bit marks initialization.
    if (!window) return false;
    if (!window->seen) {
        if (seq > PL_REPLAY_MAX_JUMP) return false;
        window->seen = 1;
        window->newest = seq;
        return true;
    }
    if (seq > window->newest) {
        uint32_t advance = seq - window->newest;
        if (advance > PL_REPLAY_MAX_JUMP) return false;
        window->seen = (advance >= 64 ? 0 : window->seen << advance) | 1;
        window->newest = seq;
        return true;
    }
    uint32_t behind = window->newest - seq;
    if (behind >= 64 || (window->seen & (UINT64_C(1) << behind))) return false;
    window->seen |= UINT64_C(1) << behind;
    return true;
}
