#include "live_capture.h"
#include <iostream>
#include <memory>
#include <thread>

namespace rtsp_stream {
int session_count() { return 1; }
}
std::mutex display_lease_mutex;
std::weak_ptr<video::live_capture_t> active_capture;
bool display_lease_ready = true;
std::string display_lease_id = "active", display_lease_owner = "paired", display_lease_output;
void persist_display_lease() {}
#include "switch.inc"
#include "mode.inc"

int main(int argc, char **argv) {
  if (argc != 4 && argc != 7) return 2;
  auto live = std::make_shared<video::live_capture_t>("primary");
  active_capture = live;
  live->captured("primary");
  if (argc == 7) {
    int width = 1280, height = 720, rate = 30, hundredths = 0;
    auto &mode = live->resolution;
    auto generation = mode.configure(width, height, rate, hundredths);
    mode.encoded(generation, width, height, rate);
    std::jthread encode([&](std::stop_token stop) {
      while (!stop.stop_requested()) {
        int w = 1280, h = 720, fps = 30, fractional = 0;
        auto version = mode.configure(w, h, fps, fractional);
        mode.encoded(version, w, h, fps);
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
      }
    });
    bool resize = std::string(argv[3]) == "resize";
    int w = std::stoi(argv[4]), h = std::stoi(argv[5]), fps = std::stoi(argv[6]);
    bool invalid =
#include "invalid.inc"
    ;
    bool accepted = !(resize && invalid) && live_video_mode(argv[1], argv[2], w, h, fps, resize);
    mode.current(w, h, fps);
    std::cout << accepted << ' ' << w << ' ' << h << ' ' << fps << '\n';
    return 0;
  }
  std::jthread encoder([&](std::stop_token stop) {
    while (!stop.stop_requested()) {
      if (live->pending) {
        auto target = live->target();
        if (target == "unavailable") live->reject(target);
        else live->captured(target);
      }
      std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }
  });
  std::cout << switch_live_capture(argv[1], argv[2], argv[3]) << '\n';
}
