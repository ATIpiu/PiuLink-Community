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

int main(int argc, char **argv) {
  if (argc != 4) return 2;
  auto live = std::make_shared<video::live_capture_t>("primary");
  active_capture = live;
  live->captured("primary");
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
