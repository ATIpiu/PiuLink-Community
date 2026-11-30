#include <algorithm>
#include <array>
#include <bit>
#include <cstdint>
#include <iomanip>
#include <iostream>
#include <string>
#include <string_view>

constexpr int DS_EFFECT_PAYLOAD_SIZE = 10;
#include "original_types.h"

namespace util::endian {
  std::uint16_t little(std::uint16_t value) {
    static_assert(std::endian::native == std::endian::little);
    return value;
  }
}

template<class Packet>
void show(const Packet &packet) {
  const auto *bytes = reinterpret_cast<const unsigned char *>(&packet);
  for (std::size_t index = 0; index < sizeof(packet); ++index) {
    std::cout << std::hex << std::setfill('0') << std::setw(2) << unsigned(bytes[index]);
  }
  std::cout << '\n';
}

std::array<std::uint8_t, DS_EFFECT_PAYLOAD_SIZE> decode(const std::string &hex) {
  std::array<std::uint8_t, DS_EFFECT_PAYLOAD_SIZE> result {};
  for (std::size_t index = 0; index < result.size(); ++index) {
    result[index] = static_cast<std::uint8_t>(std::stoul(hex.substr(index * 2, 2), nullptr, 16));
  }
  return result;
}

int main(int argc, char **argv) {
  if (argc == 5 && std::string_view(argv[1]) == "rumble") {
    auto msg = gamepad_feedback_msg_t::make_rumble_triggers(
      std::stoul(argv[2]), std::stoul(argv[3]), std::stoul(argv[4]));
#include "original_rumble.inc"
    show(plaintext);
    return 0;
  }
  if (argc == 8 && std::string_view(argv[1]) == "adaptive") {
    auto msg = gamepad_feedback_msg_t::make_adaptive_triggers(
      std::stoul(argv[2]), std::stoul(argv[3]), std::stoul(argv[4]), std::stoul(argv[5]),
      decode(argv[6]), decode(argv[7]));
#include "original_adaptive.inc"
    show(plaintext);
    return 0;
  }
  return 2;
}
