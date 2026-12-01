#include <algorithm>
#include <cstdint>
#include <iostream>
#include <memory>
#include <sstream>
#include <vector>

#define BOOST_LOG(level) if (false) std::cerr
enum { DXGI_FORMAT_UNKNOWN, BGRA, DXGI_FORMAT_R16G16B16A16_FLOAT };
namespace platf {
struct img_t {
    int width{}, height{}, pixel_pitch{}, row_pitch{};
    std::uint8_t *data{};
    ~img_t() { delete[] data; }
};
}
using img_t = platf::img_t;
struct display_ram_t {
    int width{}, height{}, capture_format{};
    struct { int RowPitch{}; } img_info;
#include "pitch.inc"
    std::shared_ptr<img_t> alloc_img();
    int complete_img(img_t*, bool);
    int dummy_img(img_t*);
};
#include "ram.inc"

int main(int argc, char **argv) {
    if (argc == 4 && std::string(argv[1]) == "update") {
        struct { unsigned long AccumulatedFrames; struct { long long QuadPart; } LastPresentTime; }
            frame_info{std::stoul(argv[2]), {std::stoll(argv[3])}};
#include "updated.inc"
        std::cout << frame_update_flag << '\n';
        return 0;
    }
    if (argc != 5) return 2;
    display_ram_t display{std::stoi(argv[1]), std::stoi(argv[2]), std::stoi(argv[3])};
    auto img = display.alloc_img();
    std::cout << img->width << 'x' << img->height;
    std::istringstream ops{argv[4]};
    for (std::string step; std::getline(ops, step, ',');) {
        if (step == "dummy") {
            if (display.dummy_img(img.get())) return 3;
            bool zero = std::all_of(img->data, img->data + img->height * img->row_pitch,
                                    [](auto value) { return value == 0; });
            std::cout << " zero=" << zero << '/' << img->row_pitch;
            continue;
        }
        display.img_info.RowPitch = display.get_pixel_pitch() * img->width + std::stoi(step);
        if (display.complete_img(img.get(), false)) {
            std::cout << " rejected";
            continue;
        }
        std::uint64_t checksum = 0;
        for (int y=0; y<img->height; ++y) {
            for (int x=0; x<img->row_pitch; ++x) {
                const auto value = static_cast<std::uint8_t>(x + 31*y + img->row_pitch);
                img->data[y*img->row_pitch+x] = value;
                if (x<img->width*img->pixel_pitch) checksum = checksum * 31 + value;
            }
        }
        std::cout << ' ' << checksum;
    }
    std::cout << '\n';
}
