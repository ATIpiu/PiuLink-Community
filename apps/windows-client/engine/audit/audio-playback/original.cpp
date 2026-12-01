#include <cstdint>
#include <iostream>
#include <sstream>
#include <string>

struct Audio {
    int m_AudioSampleCount = 0;
    uint32_t m_DropAudioEndTime = 0;
    bool m_AudioMuted = false;
};

static uint32_t tick;
static bool dropEnded;

#define SDL_TICKS_PASSED(a, b) (static_cast<int32_t>((b) - (a)) <= 0)
#define SDL_LogInfo(...) (dropEnded = true)
#define SDL_LogError(...) ((void)0)
#define SDL_GetError() ""

static uint32_t SDL_GetTicks() { return tick; }

static bool begin(Audio* s_ActiveSession) {
#include "sample.inc"
    return true;
}

struct SdlAudioRenderer {
    int m_FrameSize, backlog, stoppedAfter, drainAfter, m_AudioDevice = 1;
    void* m_AudioBuffer = nullptr;
    uint32_t queued;
    unsigned statusQueries = 0, pendingQueries = 0, sizeQueries = 0, elapsed = 0, written = 0;
    static constexpr int SDL_AUDIO_STOPPED = 1;

    int LiGetPendingAudioDuration() { ++pendingQueries; return backlog; }
    int SDL_GetAudioDeviceStatus(int) {
        ++statusQueries;
        return stoppedAfter >= 0 && elapsed >= static_cast<unsigned>(stoppedAfter);
    }
    uint32_t SDL_GetQueuedAudioSize(int) {
        ++sizeQueries;
        return drainAfter >= 0 && elapsed >= static_cast<unsigned>(drainAfter) ? 0 : queued;
    }
    void SDL_Delay(unsigned duration) { elapsed += duration; }
    int SDL_QueueAudio(int, void*, unsigned bytes) { written = bytes; return 0; }
    bool submitAudio(int bytesWritten);
};

#include "submit.inc"

int main(int argc, char** argv) {
    if (argc != 2) return 1;
    std::istringstream trace(argv[1]);
    Audio audio;
    Audio* s_ActiveSession = &audio;
    for (char op; trace >> op;) {
        if (op == 'b') {
            unsigned count;
            uint32_t step;
            trace >> tick >> step >> count >> audio.m_AudioMuted;
            for (unsigned i = 0; i < count; ++i) {
                const bool priority = audio.m_AudioSampleCount == 0;
                dropEnded = false;
                const bool play = begin(s_ActiveSession);
                const bool retry = play &&
#include "retry.inc"
                    ;
                std::cout << "sample " << priority << ' ' << play << ' ' << dropEnded << ' ' << retry << '\n';
                tick += step;
            }
        } else if (op == 'r') {
            uint32_t audioReinitStartTime, audioReinitStopTime;
            trace >> audioReinitStartTime >> audioReinitStopTime;
#include "reinitialize.inc"
        } else if (op == 'q') {
            SdlAudioRenderer device{};
            int bytes;
            trace >> device.m_FrameSize >> bytes >> device.backlog >> device.queued >> device.stoppedAfter >> device.drainAfter;
            const bool ok = device.submitAudio(bytes);
            std::cout << "queue " << ok << ' ' << device.pendingQueries << ' ' << device.statusQueries
                      << ' ' << device.sizeQueries << ' ' << device.elapsed << ' ' << device.written << '\n';
        } else {
            return 1;
        }
    }
}
