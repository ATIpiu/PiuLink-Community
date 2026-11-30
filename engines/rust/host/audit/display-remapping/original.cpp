#include <boost/algorithm/string/trim.hpp>
#include <boost/property_tree/json_parser.hpp>
#include <boost/property_tree/ptree.hpp>
#include <cmath>
#include <iostream>
#include <limits>
#include <optional>
#include <regex>
#include <sstream>
#include <string>
#include <string_view>
#include <vector>

using namespace std::string_literals;
#define BOOST_LOG(level) if (false) std::cerr

struct Resolution {
  unsigned int width, height;
  bool operator==(const Resolution &) const = default;
};
struct Rational {
  unsigned int numerator, denominator;
  bool operator==(const Rational &) const = default;
};
using FloatingPoint = Rational;
struct SingleDisplayConfiguration {
  std::optional<Resolution> m_resolution;
  std::optional<FloatingPoint> m_refresh_rate;
};
namespace rtsp_stream {
struct launch_session_t {
  bool enable_sops;
};
}
namespace config {
struct video_t {
  struct dd_t {
#include "config_types.inc"
    resolution_option_e resolution_option;
    refresh_rate_option_e refresh_rate_option;
    mode_remapping_t mode_remapping;
  } dd;
};
namespace dd {
#include "config_parser.inc"
}
}

#include "mode_parsers.inc"
#include "remapping.inc"

int main(int argc, char **argv) {
  if (argc != 8) return 1;
  const bool auto_res = std::string_view(argv[1]) == "1";
  const bool auto_fps = std::string_view(argv[2]) == "1";
  const bool sops = std::string_view(argv[3]) == "1";
  config::video_t video;
  using dd_t = config::video_t::dd_t;
  video.dd.resolution_option = auto_res ? dd_t::resolution_option_e::automatic : dd_t::resolution_option_e::disabled;
  video.dd.refresh_rate_option = auto_fps ? dd_t::refresh_rate_option_e::automatic : dd_t::refresh_rate_option_e::disabled;
  try {
    video.dd.mode_remapping = config::dd::mode_remapping_from_view(argv[7]);
    SingleDisplayConfiguration selection;
    if (auto_res && sops) selection.m_resolution = Resolution {stou(argv[4]), stou(argv[5])};
    if (auto_fps) selection.m_refresh_rate = Rational {stou(argv[6]), 1};
    if (!remap_display_mode_if_needed(video, {sops}, selection)) {
      std::cout << "error\n";
      return 0;
    }
    if (selection.m_resolution) {
      std::cout << selection.m_resolution->width << 'x' << selection.m_resolution->height;
    } else {
      std::cout << '-';
    }
    std::cout << ' ';
    if (selection.m_refresh_rate) {
      std::cout << selection.m_refresh_rate->numerator << '/' << selection.m_refresh_rate->denominator;
    } else {
      std::cout << '-';
    }
    std::cout << '\n';
  } catch (const std::exception &) {
    std::cout << "error\n";
  }
}
