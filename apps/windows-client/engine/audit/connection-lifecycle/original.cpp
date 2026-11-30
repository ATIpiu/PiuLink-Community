#include <cassert>
#include <cstdint>
#include <cstdlib>
#include <iostream>
#include <sstream>

#include "constants.inc"

#define Limelog(...) ((void)0)
#define LC_ASSERT(a) assert(a)
constexpr int AF_UNSPEC = 0, AF_INET = 2, AF_INET6 = 23;

static int stage = STAGE_NONE;
static bool alreadyTerminated, nat64, privateAddress;
static char* RemoteAddrString = nullptr;
static uint16_t RtspPortNumber;
static int failureStage, tryCount, failResolutions, AddrLen;
static struct { int ss_family; } RemoteAddr;
static struct { int packetSize, streamingRemotely; } StreamConfig;
static struct { const char* address; } server{ "127.0.0.1" };

static int start(int step) {
    std::cout << "start " << step << '\n';
    return step == failureStage ? -47 : 0;
}
static void stop(int step) { std::cout << "stop " << step << '\n'; }
static void LiInterruptConnection() { std::cout << "interrupt\n"; }

static int initializePlatform() { return start(1); }
static int resolveHostName(const char*, int, uint16_t port, void*, int*) {
    std::cout << "probe " << port << '\n';
    return ++tryCount <= failResolutions ? -53 - tryCount : 0;
}
static bool isNat64SynthesizedAddress(void*) { return nat64; }
static bool isPrivateNetworkAddress(void*) { return privateAddress; }
static void PltSleepMs(int ms) { std::cout << "sleep " << ms << '\n'; }
static int initializeAudioStream() { return start(3); }
static int performRtspHandshake(void*) { return start(4); }
static int initializeControlStream() { return start(5); }
static void initializeVideoStream() { start(6); }
static void initializeInputStream() { start(7); }
static int startControlStream() { return start(8); }
static int startVideoStream(void*, int) { return start(9); }
static int startAudioStream(void*, int) { return start(10); }
static int startInputStream() { return start(11); }
static int LiSendMouseMoveEvent(short dx, short dy) { std::cout << "mouse " << dx << ' ' << dy << '\n'; return 0; }
static void stopInputStream() { stop(11); }
static void stopAudioStream() { stop(10); }
static void stopVideoStream() { stop(9); }
static void stopControlStream() { stop(8); }
static void destroyInputStream() { stop(7); }
static void destroyVideoStream() { stop(6); }
static void destroyControlStream() { stop(5); }
static void destroyAudioStream() { stop(3); }
static void cleanupPlatform() { stop(1); }

struct {
    void stageStarting(int step) { std::cout << "notify " << step << '\n'; }
    void stageComplete(int step) { std::cout << "ready " << step << ' ' << stage << '\n'; }
    void stageFailed(int step, int error) { std::cout << "failed " << step << ' ' << error << ' ' << stage << '\n'; }
    void connectionStarted() { std::cout << "connected\n"; }
} ListenerCallbacks;

#include "stop.inc"

static int connect() {
    [[maybe_unused]] auto* serverInfo = &server;
    void *renderContext = nullptr, *audioContext = nullptr;
    int err, drFlags = 1, arFlags = 2;
#include "start.inc"
}

int main(int argc, char** argv) {
    if (argc != 2) return 1;
    std::istringstream args(argv[1]);
    int count;
    args >> count;
    for (int i = 0; i < count; ++i) {
        bool ipv4;
        args >> failureStage >> RtspPortNumber >> failResolutions >> StreamConfig.streamingRemotely
             >> nat64 >> privateAddress >> ipv4;
        tryCount = 0;
        StreamConfig.packetSize = 1392;
        RemoteAddr.ss_family = ipv4 ? AF_INET : AF_INET6;
        const int result = connect();
        std::cout << "result " << result << ' ' << stage << ' ' << StreamConfig.streamingRemotely
                  << ' ' << StreamConfig.packetSize << '\n';
        LiStopConnection();
        std::cout << "closed " << stage << '\n';
    }
}
