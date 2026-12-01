#include <array>
#include <cstdint>
#include <cstdlib>
#include <iostream>
#include <set>
#include <string>

#ifdef RUST_POLICY
#include "piulink_client_decoder.h"
#endif
#include "passes.inc"
#define SDL_assert(x) do { if (!(x)) std::abort(); } while (0)
constexpr int AV_CODEC_CAP_HARDWARE = 1;
template <typename T> using QSet = std::set<T>;
struct StreamingPreferences {
    enum { VDS_AUTO, VDS_FORCE_HARDWARE, VDS_FORCE_SOFTWARE };
};
struct Params { int vds; };
using PDECODER_PARAMETERS = Params*;
struct AVCodec { int id; bool decoder, match; int capabilities; };
// The software pass skips the first three candidates. The first eligible software
// candidate fails, so success also exercises the next candidate in the same pass.
std::array<AVCodec,5> codecs{{{0,false,true,0},{1,true,false,0},{2,true,true,1},{3,true,true,0},{4,true,true,0}}};
const AVCodec* av_codec_iterate(void** state) {
    auto index = reinterpret_cast<std::uintptr_t>(*state);
    if (index == codecs.size()) return nullptr;
    *state = reinterpret_cast<void*>(index + 1);
    return &codecs[index];
}
bool av_codec_is_decoder(const AVCodec* c) { return c->decoder; }
bool isDecoderMatchForParams(const AVCodec* c, Params*) { return c->match; }
int getAVCodecCapabilities(const AVCodec* c) { return c->capabilities; }

struct Fixture {
    unsigned successes;
    bool terminal;
    bool attempt(unsigned index, QSet<const AVCodec*>& failed) {
        std::cout << index << ':' << failed.size() << ' ';
        if ((successes >> index) & 1U) return true;
        if (terminal && index == 0) failed.insert(&codecs[2]);
        return false;
    }
    bool tryInitializeHwAccelDecoder(Params*, int pass, QSet<const AVCodec*>& failed) {
        return attempt(pass ? 2 + pass : 0, failed);
    }
    bool tryInitializeNonHwAccelDecoder(Params*, bool zeroCopy, QSet<const AVCodec*>& failed) {
        return attempt(zeroCopy ? 1 : 2, failed);
    }
    bool tryInitializeRendererForUnknownDecoder(const AVCodec* c, Params*, bool hwAllowed) {
        std::cout << "sw" << c->id << ':' << hwAllowed << ' ';
        return c->id == 4 && (successes & 32U);
    }
    bool initialize(Params* params) {
#ifdef RUST_POLICY
#include "candidate.inc"
#else
#include "original.inc"
#endif
        return false;
    }
};
int main(int argc, char** argv) {
    if (argc != 4) return 1;
    Params p{std::stoi(argv[1])};
    Fixture f{static_cast<unsigned>(std::stoul(argv[2])), std::stoi(argv[3]) != 0};
    const bool success = f.initialize(&p);
    std::cout << "result=" << success << '\n';
}
