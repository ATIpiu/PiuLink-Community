#include "announce.h"
#include <array>
#include <fstream>
#include <iostream>
#include <iterator>
#include <string>
#include <string_view>
using namespace std::literals;

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    std::ifstream file(argv[1], std::ios::binary);
    if (!file) return 3;
    std::string s{std::istreambuf_iterator<char>(file), {}};
    PlOffer offer{};
    if (!pl_announce(s.data(), s.size(), &offer)) {
        std::cout << "invalid\n";
        return 0;
    }
    auto quality = offer.quality != 0;
    std::string_view content{argv[2]};
    if (offer.channels == 2 && content != "absent") quality = ORIGINAL_STEREO_QUALITY;
    const auto video = offer.configured ? pl_announced_bitrate(offer.configured, 20, quality, offer.channels) : offer.bitrate;
    const std::array<int, 6> audio{ORIGINAL_AUDIO_RATES};
    const size_t pair = offer.channels == 2 ? 0 : offer.channels == 6 ? 2 : 4;
    std::cout << video << ' ' << audio[pair + quality] << ' ' << offer.refresh << ' ' << offer.fec_min << '\n';
}
