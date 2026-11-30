#include <algorithm>
#include <cstdint>
#include <iomanip>
#include <iostream>
#include <string>
#include <vector>
#include <d3d11.h>
#include <dxgi1_2.h>

struct ignored_log {
  template<class T>
  ignored_log &operator<<(T &&) { return *this; }
};
#define BOOST_LOG(level) ignored_log{}
namespace util {
  template<class T> struct buffer_t : std::vector<T> {
    buffer_t() = default;
    explicit buffer_t(std::size_t size) : std::vector<T>(size) {}
    T *begin() { return this->data(); }
    T *end() { return begin() + this->size(); }
    const T *begin() const { return this->data(); }
    const T *end() const { return begin() + this->size(); }
  };
}
using texture2d_t = std::nullptr_t;
using shader_res_t = std::nullptr_t;

#include "original-pointer.inc"
#include "original-viewport.inc"

int main(int argc, char **argv) {
  if (argc != 9) return 2;
  DXGI_OUTDUPL_POINTER_SHAPE_INFO info {
    static_cast<UINT>(std::stoul(argv[1])), static_cast<UINT>(std::stoul(argv[2])),
    static_cast<UINT>(std::stoul(argv[3])), static_cast<UINT>(std::stoul(argv[4])), {}
  };
  std::string raw = argv[5];
  util::buffer_t<std::uint8_t> pixels;
  for (std::size_t i = 0; i < raw.size(); i += 2) {
    pixels.push_back(static_cast<std::uint8_t>(std::stoul(raw.substr(i, 2), nullptr, 16)));
  }
  for (auto plane : {make_cursor_alpha_image(pixels, info), make_cursor_xor_image(pixels, info)}) {
    for (std::size_t i = 0; i < plane.size(); i += 4) {
      std::uint32_t pixel = (std::uint32_t(plane[i + 3]) << 24) | (std::uint32_t(plane[i + 2]) << 16)
                         | (std::uint32_t(plane[i + 1]) << 8) | plane[i];
      std::cout << std::setfill('0') << std::setw(8) << std::hex << pixel;
    }
    std::cout << '\n';
  }
  gpu_cursor_t state;
  state.texture_width = 0;
  state.texture_height = 0;
  auto rotation = static_cast<DXGI_MODE_ROTATION>(std::stoi(argv[6]) + 1);
  state.set_pos(std::stoi(argv[7]), std::stoi(argv[8]), 1920, 1080, rotation, true);
  const auto height = info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME ? info.Height / 2 : info.Height;
  state.set_texture(info.Width, height, nullptr);
  const auto v = state.cursor_view;
  std::cout << std::dec << int(v.TopLeftX) << ' ' << int(v.TopLeftY) << ' '
    << int(v.Width) << ' ' << int(v.Height) << '\n';
}
