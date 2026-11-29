#include <algorithm>
#include <array>
#include <cstdint>
#include <iostream>
#include <sstream>
#include <string>
#include <string_view>
using namespace std::string_view_literals;
constexpr int DATA_SHARDS_MAX = 255;
#define BOOST_LOG(level) logs
#ifdef DEVICE_ACCESS
struct PlFrameLayout {
    size_t lengths[4];
    uint32_t blocks, percentage;
};
extern "C" bool pl_frame_layout(size_t, size_t, uint32_t, bool, PlFrameLayout *);
#endif

int main(int argc, char **argv) {
    if (argc < 6) return 2;
    const size_t blocksize = std::stoul(argv[1]);
    const size_t minimum = std::stoul(argv[3]);
    const size_t tail = std::stoul(argv[4]);
    for (int i = 5; i < argc; ++i) {
        std::ostringstream logs;
        const size_t count = std::stoul(argv[i]);
        auto fecPercentage = std::stoul(argv[2]);
        std::string storage((count - 1) * blocksize + tail, 0);
        std::string_view payload(storage);
#include "blocks.inc"
        std::cout << count;
        for (auto iter = fec_blocks_begin; iter != fec_blocks_end; ++iter) {
            auto payload = *iter;
            size_t fecpercentage = fecPercentage;
            size_t minparityshards = minimum;
#include "repair.inc"
            std::cout << ' ' << data_shards << '/' << parity_shards << '/' << fecpercentage;
        }
        std::cout << '\n';
    }
}
