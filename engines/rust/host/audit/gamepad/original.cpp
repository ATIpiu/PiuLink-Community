#include <windows.h>
#include <ViGEm/Common.h>
#include "Limelight.h"
#include "Input.h"
#include <algorithm>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <iostream>
#include <limits>
#include <string_view>
using namespace std::literals;

struct gamepad_context_t {
  struct { XUSB_REPORT x360{}; DS4_REPORT_EX ds4{}; } report;
};
namespace config {
  struct input_t { std::string_view gamepad; bool ds4_back_as_touchpad_click; } input;
}

#include "sunshine_reports.h"

int main(int argc, char **argv) {
  if (argc != 7 || std::strlen(argv[1]) != 68) return 2;
  NV_MULTI_CONTROLLER_PACKET packet{};
  auto *bytes = reinterpret_cast<unsigned char *>(&packet);
  for (unsigned i = 0; i < sizeof(packet); ++i) {
    char hex[3]{argv[1][2*i], argv[1][2*i+1], 0};
    bytes[i] = static_cast<unsigned char>(std::strtoul(hex, nullptr, 16));
  }
  gamepad_state_t state{
    static_cast<uint16_t>(packet.buttonFlags) |
      (static_cast<uint32_t>(static_cast<uint16_t>(packet.buttonFlags2)) << 16),
    packet.leftTrigger, packet.rightTrigger,
    packet.leftStickX, packet.leftStickY, packet.rightStickX, packet.rightStickY
  };
  gamepad_context_t gamepad{};
  config::input = {std::atoi(argv[2]) ? "ds4" : "auto", true};
  x360_update_state(gamepad, state);
  ds4_update_state(gamepad, state);
  const int kind = std::atoi(argv[3]);
  ds4_update_motion(gamepad, kind, std::strtof(argv[4], nullptr),
                    std::strtof(argv[5], nullptr), std::strtof(argv[6], nullptr));
  const auto &x = gamepad.report.x360;
  const auto &d = gamepad.report.ds4.Report;
  std::cout << x.wButtons << " " << +x.bLeftTrigger << " " << +x.bRightTrigger
            << " " << x.sThumbLX << " " << x.sThumbLY << " " << x.sThumbRX << " " << x.sThumbRY
            << "\n" << d.wButtons << " " << +d.bSpecial << " " << +d.bTriggerL << " " << +d.bTriggerR
            << " " << +d.bThumbLX << " " << +d.bThumbLY << " " << +d.bThumbRX << " " << +d.bThumbRY
            << "\n" << (kind == 1 ? d.wAccelX : d.wGyroX)
            << " " << (kind == 1 ? d.wAccelY : d.wGyroY) << " " << (kind == 1 ? d.wAccelZ : d.wGyroZ) << "\n";
}
