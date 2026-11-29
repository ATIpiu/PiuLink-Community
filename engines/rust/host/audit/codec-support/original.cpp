#include <cstdint>
#include <iostream>
#include <sstream>
#include <string>
#include <string_view>
using namespace std::string_view_literals;
#include "flags.inc"

namespace video {
    int active_hevc_mode, active_av1_mode;
    bool last_encoder_probe_supported_yuv444_for_codec[3];
    bool last_encoder_probe_supported_ref_frames_invalidation;
}
struct {
    void put(const char *, const char *value) { std::cout << value << ' '; }
    void put(const char *, uint32_t value) { std::cout << value << '\n'; }
} tree;

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    video::active_hevc_mode = std::stoi(argv[1]);
    video::active_av1_mode = std::stoi(argv[2]);
    for (unsigned mask = 0; mask < 16; ++mask) {
        for (unsigned i = 0; i < 3; ++i) video::last_encoder_probe_supported_yuv444_for_codec[i] = mask & (1 << i);
        video::last_encoder_probe_supported_ref_frames_invalidation = mask & 8;
        std::ostringstream ss;
#include "max_luma.inc"
#include "codec_mode.inc"
#include "describe.inc"
        std::cout << ss.str() << "--\n";
    }
}
