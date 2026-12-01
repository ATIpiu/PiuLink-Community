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
#include <variant>
#include <vector>

using namespace std::string_literals;
using namespace std::string_view_literals;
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
enum class HdrState { Enabled, Disabled };
struct failed_to_parse_tag_t {};
struct configuration_disabled_tag_t {};
struct SingleDisplayConfiguration {
  enum class DevicePreparation { VerifyOnly, EnsureActive, EnsurePrimary, EnsureOnlyDisplay };
  std::string m_device_id;
  DevicePreparation m_device_prep;
  std::optional<HdrState> m_hdr_state;
  std::optional<Resolution> m_resolution;
  std::optional<FloatingPoint> m_refresh_rate;
};
namespace rtsp_stream {
struct launch_session_t {
  bool enable_sops;
  bool enable_hdr;
  int width, height, fps;
};
}
namespace config {
struct video_t {
  std::string output_name;
  struct dd_t {
#include "config_types.inc"
    config_option_e configuration_option;
    resolution_option_e resolution_option;
    refresh_rate_option_e refresh_rate_option;
    hdr_option_e hdr_option;
    std::string manual_resolution;
    std::string manual_refresh_rate;
    mode_remapping_t mode_remapping;
  } dd;
};
namespace dd {
#include "config_parser.inc"
}
}

#include "mode_parsers.inc"
#include "mode_options.inc"
#include "remapping.inc"
#include "parse_configuration.inc"

int main(int argc, char **argv) {
  if (argc != 13) return 1;
  config::video_t video;
  video.dd.configuration_option = config::dd::config_option_from_view(argv[1]);
  video.dd.resolution_option = config::dd::resolution_option_from_view(argv[2]);
  video.dd.refresh_rate_option = config::dd::refresh_rate_option_from_view(argv[3]);
  video.dd.hdr_option = config::dd::hdr_option_from_view(argv[4]);
  video.dd.manual_resolution = argv[10];
  video.dd.manual_refresh_rate = argv[11];
  try {
    video.dd.mode_remapping = config::dd::mode_remapping_from_view(argv[12]);
    const rtsp_stream::launch_session_t session {
      std::string_view(argv[5]) == "1", std::string_view(argv[6]) == "1",
      std::stoi(argv[7]), std::stoi(argv[8]), std::stoi(argv[9])
    };
    const auto result = parse_configuration(video, session);
    if (std::holds_alternative<configuration_disabled_tag_t>(result)) {
      std::cout << "disabled\n";
      return 0;
    }
    if (!std::holds_alternative<SingleDisplayConfiguration>(result)) {
      std::cout << "error\n";
      return 0;
    }
    const auto &selection = std::get<SingleDisplayConfiguration>(result);
    std::cout << static_cast<int>(selection.m_device_prep) << ' ';
    std::cout << (selection.m_hdr_state ? (*selection.m_hdr_state == HdrState::Enabled ? '1' : '0') : '-') << ' ';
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
