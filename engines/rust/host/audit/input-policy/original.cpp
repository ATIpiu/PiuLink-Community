#include <array>
#include <cstdint>
#include <cstdlib>
#include <iostream>
#include <memory>
#include <string_view>

namespace config {
  struct {
    bool keyboard;
    bool mouse;
    bool high_resolution_scrolling;
  } input;
}

namespace util::endian {
  int16_t big(int16_t value) {
    auto bits = static_cast<uint16_t>(value);
    return static_cast<int16_t>((bits << 8) | (bits >> 8));
  }
}

struct input_t {
  int accumulated_vscroll_delta = 0;
  int accumulated_hscroll_delta = 0;
};

struct VScroll { int16_t scrollAmt1; };
struct HScroll { int16_t scrollAmount; };
using PNV_SCROLL_PACKET = VScroll *;
using PSS_HSCROLL_PACKET = HScroll *;
constexpr int WHEEL_DELTA = 120;
int platf_input;

namespace platf {
  void scroll(int, int delta) { std::cout << "v" << delta << '\n'; }
  void hscroll(int, int delta) { std::cout << "h" << delta << '\n'; }
}

#include "scroll.inc"
#include "gates.inc"

int main(int argc, char **argv) {
  if (argc < 2) return 1;
  std::string_view flags(argv[1]);
  config::input = {flags[0] == '1', flags[1] == '1', flags[2] == '1'};
  std::array gates{key, unicode, relative, absolute, button, touch, pen};
  for (size_t i = 0; i < gates.size(); ++i) {
    if (gates[i]()) std::cout << "g" << i << '\n';
  }
  auto input = std::make_shared<input_t>();
  for (int i = 2; i < argc; ++i) {
    const char *action = argv[i];
    if (*action == 'r') {
      input = std::make_shared<input_t>();
      continue;
    }
    int16_t amount = util::endian::big(static_cast<int16_t>(std::strtol(action + 1, nullptr, 10)));
    if (*action == 'h') {
      HScroll packet{amount};
      passthrough(input, &packet);
    } else {
      VScroll packet{amount};
      passthrough(input, &packet);
    }
  }
}
