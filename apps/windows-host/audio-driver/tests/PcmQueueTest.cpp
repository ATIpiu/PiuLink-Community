#include "../PiuLinkPcmQueue.h"
#include <array>
#include <deque>
#include <random>

static bool test_prefill_and_underrun()
{
    static_assert(PiuLinkPcmQueue::Capacity == 19200, "Expected 100 ms PCM queue capacity");
    static_assert(PiuLinkPcmQueue::PrefillBytes == 2880, "Expected 15 ms prefill watermark");

    PiuLinkPcmQueue queue;
    queue.Clear();

    std::array<unsigned char, PiuLinkPcmQueue::PrefillBytes> input{};
    for (unsigned i = 0; i < input.size(); ++i) input[i] = static_cast<unsigned char>((i * 7 + 3) & 0xFF);

    // Below prefill watermark: Read must return 0 (silence) without consuming buffered bytes.
    queue.Write(input.data(), PiuLinkPcmQueue::PrefillBytes - 1);
    std::array<unsigned char, 512> out{};
    if (queue.Read(out.data(), 512) != 0) return false;

    // Reaching prefill watermark unlocks capture audio in exact FIFO order.
    queue.Write(input.data() + PiuLinkPcmQueue::PrefillBytes - 1, 1);
    std::array<unsigned char, PiuLinkPcmQueue::PrefillBytes> full{};
    if (queue.Read(full.data(), 1000) != 1000) return false;
    for (unsigned i = 0; i < 1000; ++i) {
        if (full[i] != input[i]) return false;
    }

    // Requesting more than remaining triggers underrun: returns remaining bytes and re-enters priming.
    const unsigned remaining = PiuLinkPcmQueue::PrefillBytes - 1000;
    if (queue.Read(full.data() + 1000, remaining + 64) != remaining) return false;
    for (unsigned i = 1000; i < PiuLinkPcmQueue::PrefillBytes; ++i) {
        if (full[i] != input[i]) return false;
    }

    // After underrun, small writes below watermark must not be released until prefill is met again.
    queue.Write(input.data(), 960);
    if (queue.Read(out.data(), 480) != 0) return false;
    queue.Write(input.data() + 960, PiuLinkPcmQueue::PrefillBytes - 960);
    if (queue.Read(out.data(), 480) != 480) return false;
    for (unsigned i = 0; i < 480; ++i) {
        if (out[i] != input[i]) return false;
    }
    return true;
}

int main()
{
    if (!test_prefill_and_underrun()) return 2;

    PiuLinkPcmQueue queue;
    queue.Clear();
    std::deque<unsigned char> expected;
    bool priming = true;
    std::array<unsigned char, PiuLinkPcmQueue::Capacity * 2> data{};
    std::mt19937 random(3481);
    for (unsigned i = 0; i < 5000; ++i) {
        unsigned size = random() % data.size();
        if (i % 29 == 0) {
            queue.Clear();
            expected.clear();
            priming = true;
        }
        if (random() % 2 == 0) {
            for (unsigned j = 0; j < size; ++j) data[j] = static_cast<unsigned char>(random());
            queue.Write(data.data(), size);
            expected.insert(expected.end(), data.begin(), data.begin() + size);
            while (expected.size() > PiuLinkPcmQueue::Capacity) expected.pop_front();
            if (priming && expected.size() >= PiuLinkPcmQueue::PrefillBytes) priming = false;
        } else {
            auto used = queue.Read(data.data(), size);
            if (priming) {
                if (used != 0) return 1;
            } else {
                const unsigned want = size < expected.size() ? size : static_cast<unsigned>(expected.size());
                if (used != want) return 1;
                for (unsigned j = 0; j < used; ++j) {
                    if (data[j] != expected.front()) return 1;
                    expected.pop_front();
                }
                if (used < size) priming = true;
            }
        }
    }
    return 0;
}
