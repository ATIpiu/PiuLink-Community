#include <cassert>
#include <cstdint>
#include <deque>
#include <iostream>
#include <sstream>
#include <string>

#include "threshold.inc"

constexpr int FRAME_TYPE_IDR = 1;
constexpr int DR_NEED_IDR = -1;
constexpr uint32_t SDL_GetTicks() { return 1; }

struct DECODE_UNIT {
    int frameNumber;
    int frameType;
    uint64_t enqueueTimeMs;
    uint32_t presentationTimeMs;
};

struct QSize {
    int width, height;
    bool operator==(const QSize&) const = default;
};

struct Queue : std::deque<DECODE_UNIT> {
    void enqueue(DECODE_UNIT unit) { push_back(unit); }
    DECODE_UNIT dequeue() {
        auto unit = front();
        pop_front();
        return unit;
    }
};

struct Decoder {
    int m_FramesIn = 0, m_FramesOut = 0, m_LastFrameNumber = 0;
    int m_ConsecutiveFailedDecodes = 0;
    QSize m_DecoderSize{1280, 720};
    Queue m_FrameInfoQueue;
    struct {
        uint32_t measurementStartTimestamp, networkDroppedFrames, totalFrames;
    } m_ActiveWndVideoStats{};

    int observe(DECODE_UNIT* du) {
#include "observe.inc"
        return 0;
    }

    void submit(DECODE_UNIT* du) {
#include "submit.inc"
    }

    void clear() {
#include "clear.inc"
    }

    bool needsResize(int width, int height, bool hardware) {
        auto isHardwareAccelerated = [hardware] { return hardware; };
#include "resize.inc"
        return true;
    }

    bool pending() const {
        return
#include "pending.inc"
            ;
    }

    bool failure() {
        return
#include "failure.inc"
            ;
    }

    DECODE_UNIT decode() {
        assert(pending());
#include "frame_out.inc"
#include "decode_success.inc"
#include "dequeue.inc"
        return du;
    }
};

int main(int argc, char** argv) {
    assert(argc == 2);
    std::istringstream input(argv[1]);
    Decoder decoder;
    for (char op; input >> op;) {
        if (op == 'a' || op == 'i') {
            DECODE_UNIT unit{};
            int success;
            input >> unit.frameNumber >> unit.enqueueTimeMs >> unit.presentationTimeMs >> success;
            unit.frameType = op == 'i' ? FRAME_TYPE_IDR : 0;
            decoder.m_ActiveWndVideoStats = {};
            const bool accepted = decoder.observe(&unit) != DR_NEED_IDR;
            if (accepted && success) decoder.submit(&unit);
            std::cout << "input " << accepted << ' '
                      << decoder.m_ActiveWndVideoStats.measurementStartTimestamp << ' '
                      << decoder.m_ActiveWndVideoStats.networkDroppedFrames << '\n';
        } else if (op == 'd') {
            auto unit = decoder.decode();
            std::cout << "decoded " << unit.enqueueTimeMs << ' ' << unit.presentationTimeMs << '\n';
        } else if (op == 'p') {
            std::cout << "pending " << decoder.pending() << ' '
                      << (decoder.m_FrameInfoQueue.empty() ? -1 : decoder.m_FrameInfoQueue.front().frameNumber) << '\n';
        } else if (op == 'f') {
            std::cout << "reset " << decoder.failure() << '\n';
        } else if (op == 'c') {
            decoder.clear();
        } else if (op == 's') {
            input >> decoder.m_DecoderSize.width >> decoder.m_DecoderSize.height;
        } else if (op == 'r') {
            int width, height;
            bool hardware;
            input >> width >> height >> hardware;
            std::cout << "resize " << decoder.needsResize(width, height, hardware) << '\n';
        } else {
            return 1;
        }
    }
}
