#include <cmath>
#include <cstdint>
#include <iostream>
#include <numbers>
#include <string>
#include <string_view>

using namespace std::literals;
using UINT32 = uint32_t;
using INT32 = int32_t;
#ifndef M_PI
constexpr double M_PI = std::numbers::pi;
#endif

constexpr uint8_t LI_TOUCH_EVENT_HOVER = 0, LI_TOUCH_EVENT_DOWN = 1, LI_TOUCH_EVENT_UP = 2,
  LI_TOUCH_EVENT_MOVE = 3, LI_TOUCH_EVENT_CANCEL = 4, LI_TOUCH_EVENT_BUTTON_ONLY = 5,
  LI_TOUCH_EVENT_HOVER_LEAVE = 6, LI_TOUCH_EVENT_CANCEL_ALL = 7;
constexpr uint8_t LI_TILT_UNKNOWN = 255;
constexpr uint16_t LI_ROT_UNKNOWN = 65535;
constexpr unsigned POINTER_FLAG_NONE = 0, POINTER_FLAG_INRANGE = 2, POINTER_FLAG_INCONTACT = 4,
  POINTER_FLAG_CANCELED = 0x8000, POINTER_FLAG_DOWN = 0x10000,
  POINTER_FLAG_UPDATE = 0x20000, POINTER_FLAG_UP = 0x40000;
constexpr unsigned PEN_MASK_TILT_X = 4, PEN_MASK_TILT_Y = 8;

struct point_t { int x, y; };
struct touch_port_t { int offset_x, offset_y, width, height; };
struct POINTER_INFO { unsigned pointerFlags; point_t ptPixelLocation; };
#define BOOST_LOG(level) if (false) std::cerr
#include "pointer.inc"

namespace retry_test {
using HSYNTHETICPOINTERDEVICE = int;
struct POINTER_TYPE_INFO {};
std::string_view inject_results, desktop_ids;
unsigned calls = 0, syncs = 0;
char _lastKnownInputDesktop = 'a';
char syncThreadDesktop() { return desktop_ids.at(syncs++); }
struct input_raw_t {
  bool fnInjectSyntheticPointerInput(HSYNTHETICPOINTERDEVICE, const POINTER_TYPE_INFO*, UINT32) {
    return inject_results.at(calls++) == '1';
  }
};
#include "retry.inc"
}

int main(int argc, char **argv) {
  if (argc < 3) return 1;
  if (std::string_view(argv[1]) == "retry" && argc == 4) {
    using namespace retry_test;
    inject_results = argv[2];
    desktop_ids = argv[3];
    input_raw_t input;
    bool ok = inject_synthetic_pointer_input(&input, 1, nullptr, 1);
    std::cout << ok << ' ' << calls << ' ' << syncs << '\n';
    return 0;
  }
  if (std::string_view(argv[1]) == "tilt") {
    struct { unsigned penMask; int tiltX, tiltY; } penInfo {};
    const struct { unsigned tilt, rotation; } pen {
      static_cast<unsigned>(std::stoul(argv[2])), static_cast<unsigned>(std::stoul(argv[3]))
    };
#include "tilt.inc"
    std::cout << penInfo.tiltX << ' ' << penInfo.tiltY << '\n';
    return 0;
  }
  const touch_port_t view {340, 16, 1280, 960};
  POINTER_INFO info {};
  unsigned index = 0;
  for (char token : std::string_view(argv[2])) {
    const float x = (32 + index) / 64.f;
    const float y = (48 - index) / 64.f;
    ++index;
    populate_common_pointer_info(info, view, token - '0', x, y);
    std::cout << info.pointerFlags << ' ' << info.ptPixelLocation.x << ' ' << info.ptPixelLocation.y << '\n';
    info.pointerFlags &= POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT;
  }
}
