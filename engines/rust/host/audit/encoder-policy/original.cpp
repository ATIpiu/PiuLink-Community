#include <array>
#include <iostream>
#include <string>
#include <string_view>
#include <vector>

using namespace std::literals;

namespace config {
  struct {
    std::string encoder;
  } video;
}

struct encoder_t {
  enum flag_e { PASSED, DYNAMIC_RANGE };
  std::string_view name;
  bool usable;
  std::array<bool, 2> hevc;
  std::array<bool, 2> av1;
};

static bool validate_encoder(const encoder_t &encoder, bool) {
  return encoder.usable;
}

#define KITTY_WHILE_LOOP(init, condition, body) for (init; condition;) body
#define BOOST_LOG(level) if (false) std::cerr

int main(int argc, char **argv) {
  if (argc != 5 || std::string_view(argv[4]).size() != 15) {
    return 1;
  }
  config::video.encoder = argv[1];
  int active_hevc_mode = std::stoi(argv[2]);
  int active_av1_mode = std::stoi(argv[3]);
  std::array<encoder_t, 5> encoders {{
    {"nvenc"}, {"quicksync"}, {"amdvce"}, {"mediafoundation"}, {"software"}
  }};
  std::vector<encoder_t *> encoder_list;
  const char *probe = argv[4];
  for (auto &encoder : encoders) {
    encoder.usable = *probe++ == '1';
    auto mode = *probe++ - '0';
    encoder.hevc = {mode >= 2, mode == 3};
    mode = *probe++ - '0';
    encoder.av1 = {mode >= 2, mode == 3};
  }
#include "windows_order.inc"
  encoder_t *chosen_encoder = nullptr;
  encoder_t *previous_encoder = nullptr;
#include "selection.inc"
  if (chosen_encoder == nullptr) {
    std::cout << "unavailable\n";
    return 0;
  }
  const auto &encoder = *chosen_encoder;
#include "active_modes.inc"
  std::cout << encoder.name << ' ' << active_hevc_mode << ' ' << active_av1_mode << '\n';
}
