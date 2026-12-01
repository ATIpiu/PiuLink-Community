#include <QMap>
#include <QString>
#include <cstdio>
#include <cstdlib>
#include "protocol.inc"
#ifdef RUST_CAPS
#include "piulink_client_decoder.h"
#endif

struct Codec { const char* name; };
struct Context { Codec* codec; int thread_type = 17, thread_count = 0; };
struct Renderer {
    int capabilities;
    int calls = 0;
    int getDecoderCapabilities() { ++calls; return capabilities; }
};
static int cpuCount, cpuCalls;
static int SDL_GetCPUCount() { ++cpuCalls; return cpuCount; }
#define SDL_LogWarn(...) ((void)0)
#define SDL_LogInfo(...) ((void)0)
constexpr int FF_THREAD_SLICE = 2;

struct FFmpegVideoDecoder {
    bool hardware;
    Renderer* m_BackendRenderer;
    void* m_HwDecodeCfg;
    Context* m_VideoDecoderCtx;
    bool isHardwareAccelerated() const { return hardware; }
    int getDecoderCapabilities();
    void setThreads() {
#include "threads.inc"
    }
};
#include "caps.inc"

int main(int argc, char** argv) {
    if (argc != 6) return 2;
    const int type = std::atoi(argv[1]); // software, FFmpeg HWAccel, named hardware
    const int base = std::atoi(argv[2]);
    cpuCount = std::atoi(argv[3]);
    Codec codec{argv[4]};
    if (QString::fromLatin1(argv[5]) == "unset") qunsetenv("DECODER_CAPS");
    else qputenv("DECODER_CAPS", argv[5]);
    Context context{&codec};
    Renderer renderer{base};
    FFmpegVideoDecoder decoder{type != 0, &renderer, type == 1 ? &context : nullptr, &context};
    const int caps = decoder.getDecoderCapabilities();
    decoder.setThreads();
    std::printf("%d %d %d %d %d\n", caps, context.thread_type, context.thread_count, renderer.calls, cpuCalls);
}
