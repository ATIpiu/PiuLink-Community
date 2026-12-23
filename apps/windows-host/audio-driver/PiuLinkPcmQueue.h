#pragma once
#include <string.h>

// Access is serialized by the adapter's nonpaged spin lock. All sizes are bytes.
class PiuLinkPcmQueue
{
public:
    static constexpr unsigned Capacity = 19200;    // 100 ms at 48 kHz, stereo, 16-bit PCM.
    static constexpr unsigned PrefillBytes = 2880; // 15 ms jitter watermark after reset/underrun.

    void Clear()
    {
        head = count = 0;
        priming = true;
    }

    void Write(const unsigned char* data, unsigned bytes)
    {
        if (bytes > Capacity) {
            const unsigned skip = (bytes - Capacity + 3u) & ~3u;
            data += skip;
            bytes -= skip;
        }
        const unsigned tail = (head + count) % Capacity;
        const unsigned first = bytes < Capacity - tail ? bytes : Capacity - tail;
        memcpy(storage + tail, data, first);
        memcpy(storage, data + first, bytes - first);
        count += bytes;
        if (count > Capacity) {
            const unsigned drop = (count - Capacity + 3u) & ~3u;
            const unsigned advance = drop < count ? drop : count;
            head = (head + advance) % Capacity;
            count -= advance;
        }
        if (priming && count >= PrefillBytes) {
            priming = false;
        }
    }

    unsigned Read(unsigned char* data, unsigned bytes)
    {
        if (priming) {
            return 0;
        }
        const unsigned available = bytes < count ? bytes : count;
        const unsigned first = available < Capacity - head ? available : Capacity - head;
        memcpy(data, storage + head, first);
        memcpy(data + first, storage, available - first);
        head = (head + available) % Capacity;
        count -= available;
        if (available < bytes) {
            priming = true;
        }
        return available;
    }

private:
    unsigned char storage[Capacity];
    unsigned head = 0, count = 0;
    bool priming = true;
};
