#define NOMINMAX
#include <algorithm>
#include <cmath>
#include <cstdint>
#include <iostream>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <windows.h>
using namespace std::literals;
#define BOOST_LOG(level)                                                       \
  if (false)                                                                   \
  std::cerr

namespace platf {
#include "base_port.inc"
struct display_t {
  int offset_x, offset_y, width, height, env_width, env_height;
  int logical_width{}, logical_height{}, env_logical_width{},
      env_logical_height{};
};
using input_t = int;
constexpr touch_port_t target_touch_port{0, 0, 65535, 65535};
INPUT sent{};
void send_input(INPUT packet) { sent = packet; }
#include "windows_abs.inc"
} // namespace platf
namespace input {
#include "input_port.inc"
struct event {
  bool peek() const { return false; }
  const touch_port_t *pop() const { return nullptr; }
};
struct input_t {
  std::shared_ptr<event> touch_port_event = std::make_shared<event>();
  touch_port_t touch_port{};
  int mouse_left_button_timeout{};
};
#include "translate.inc"
constexpr int DISABLE_LEFT_BUTTON_DELAY = -1, ENABLE_LEFT_BUTTON_DELAY = 0;
platf::input_t platf_input{};
namespace config {
struct {
  bool mouse = true;
} input;
} // namespace config
struct packet {
  int16_t x, y, unused, width, height;
};
using PNV_ABS_MOUSE_MOVE_PACKET = packet *;
namespace util::endian {
int16_t big(int16_t x) {
  return static_cast<int16_t>(_byteswap_ushort(static_cast<uint16_t>(x)));
}
} // namespace util::endian
#include "passthrough.inc"
} // namespace input
struct config_t {
  int width, height;
};
#include "make_port.inc"

int main(int argc, char **argv) {
  if (argc != 14)
    return 2;
  int v[13]{};
  for (int i = 0; i < 13; ++i)
    v[i] = std::stoi(argv[i + 1]);
  const auto [ox, oy, dw, dh, vw, vh, sw, sh, x, y, cw, ch, protected_edge] = v;
  platf::display_t display{ox, oy, dw, dh, vw, vh};
  auto input = std::make_shared<input::input_t>();
  if (sw && sh)
    input->touch_port = make_port(&display, {sw, sh});
  using input::util::endian::big;
  input::packet packet{big(x), big(y), 0, big(cw), big(ch)};
  input::passthrough(input, &packet);
  if (!platf::sent.mi.dwFlags) {
    std::cout << "ignored\n";
    return 0;
  }
  if (!(platf::sent.mi.dwFlags & MOUSEEVENTF_VIRTUALDESK))
    return 4;
  auto constrain = [protected_edge](long n, int offset, int extent, int size) {
    if (!protected_edge)
      return n;
    auto first = [size](int pixel) {
      return long(std::ceil(65536.0 * pixel / size));
    };
    return std::clamp(n, first(offset), first(offset + extent) - 1);
  };
  std::cout << constrain(platf::sent.mi.dx, ox, dw, vw) << ' '
            << constrain(platf::sent.mi.dy, oy, dh, vh) << '\n';
}
