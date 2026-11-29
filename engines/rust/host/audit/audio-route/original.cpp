#include <windows.h>
#include <mmreg.h>
#include <ks.h>
#include <ksmedia.h>
#include <array>
#include <cstdio>
#include <optional>
#include <string>
#include <vector>
#include "formats.inc"

struct VirtualSink { std::string stereo, surround51, surround71; };
struct Sink { std::string host; std::optional<VirtualSink> null; };
namespace config { struct { std::string sink; } audio; }
struct config_t { enum {HOST_AUDIO}; bool flags[1]; };

int main(int argc, char **argv) {
    if (argc != 7) return 1;
    struct { Sink sink; } context;
    auto *ref = &context;
    ref->sink.host = argv[1][0] == '-' ? "" : argv[1];
    config::audio.sink = argv[2][0] == '-' ? "" : argv[2];
    if (argv[3][0] == '1') ref->sink.null = VirtualSink{"virtual","virtual","virtual"};
    config_t config{{argv[4][0] == '1'}};
    struct { int channelCount; } stream{std::stoi(argv[5])};
#include "selection.inc"
    std::printf("sink=%s\n", sink->c_str());
    auto formats = stream.channelCount == 2 ? create_virtual_sink_waveformats<2>() :
        stream.channelCount == 6 ? create_virtual_sink_waveformats<6>() : create_virtual_sink_waveformats<8>();
    for (const auto &fmt : formats) {
        if (fmt.Samples.wValidBitsPerSample != std::stoi(argv[6])) continue;
        auto bytes = reinterpret_cast<const unsigned char *>(&fmt);
        for (unsigned i=0; i<sizeof(fmt); ++i) std::printf("%02x",bytes[i]);
        std::puts("");
    }
}
