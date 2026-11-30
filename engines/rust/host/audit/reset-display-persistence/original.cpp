#define WIN32_LEAN_AND_MEAN
#include <windows.h>

#include <cassert>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <memory>
#include <mutex>
#include <optional>
#include <vector>

#define DD_LOG(level) if (false) std::clog

namespace display_device {
  struct FileSettingsPersistence {
    std::filesystem::path m_filepath;
    bool clear();
    bool store(const std::vector<std::uint8_t> &) { std::abort(); }
  };
  struct SingleDisplayConfigState {
    bool operator==(const SingleDisplayConfigState &) const = default;
  };
  std::string toJson(SingleDisplayConfigState, int, bool *) { std::abort(); }

  struct PersistentState {
    FileSettingsPersistence *m_settings_persistence_api;
    std::optional<SingleDisplayConfigState> m_cached_state;
    bool persistState(const std::optional<SingleDisplayConfigState> &);
    const std::optional<SingleDisplayConfigState> &getState() const;
  };
  struct AudioContext {
    bool captured;
    bool isCaptured() const { return captured; }
    void release() { captured = false; }
  };
  struct SettingsManager {
    PersistentState *m_persistence_state;
    AudioContext *m_audio_context_api;
    bool resetPersistence();
  };
  struct StopToken {
    bool stopped = false;
    void requestStop() { stopped = true; }
  };
  struct SettingsMachine {
    SettingsManager settings;
    StopToken stop;
    bool execute(auto fn) { return fn(settings, stop); }
  };
  struct {
    std::mutex mutex;
    SettingsMachine *sm_instance;
  } DD_DATA;
#include "display.inc"
}

namespace nlohmann {
  struct json {
    bool status = false;
    bool &operator[](std::string_view key) { assert(key == "status"); return status; }
  };
}
struct Request { bool authenticated, valid_csrf; };
using req_https_t = Request;
struct Response { int code = 200; bool success = false; };
using resp_https_t = std::shared_ptr<Response>;
bool authenticate(const resp_https_t &response, const req_https_t &request) {
  if (!request.authenticated) response->code = 401;
  return request.authenticated;
}
std::string get_client_id(const req_https_t &) { return "synthetic"; }
bool validate_csrf_token(const resp_https_t &response, const req_https_t &request, const std::string &) {
  if (!request.valid_csrf) response->code = 400;
  return request.valid_csrf;
}
void print_req(const req_https_t &) {}
void send_response(const resp_https_t &response, const nlohmann::json &result) { response->success = result.status; }
#include "http.inc"

int main(int argc, char **argv) {
  assert(argc == 5);
  const bool present = std::string_view(argv[1]) == "true";
  const bool locked = std::string_view(argv[2]) == "true";
  const bool authenticated = std::string_view(argv[3]) == "true";
  const bool csrf = std::string_view(argv[4]) == "true";
  auto folder = std::filesystem::current_path() / "original-profile";
  std::filesystem::create_directory(folder);
  auto path = folder / "display_device.state";
  if (present) std::ofstream(path) << "synthetic legacy persistence";
  HANDLE file = INVALID_HANDLE_VALUE;
  if (locked) {
    file = CreateFileW(path.c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
    assert(file != INVALID_HANDLE_VALUE);
  }
  display_device::FileSettingsPersistence storage {path};
  display_device::PersistentState state {&storage, present ? std::optional(display_device::SingleDisplayConfigState {}) : std::nullopt};
  display_device::AudioContext audio {present};
  display_device::SettingsMachine slow {{&state, &audio}, {}};
  display_device::DD_DATA.sm_instance = &slow;

  const auto response = std::make_shared<Response>();
  resetDisplayDevicePersistence(response, {authenticated, csrf});
  const bool remaining = std::filesystem::exists(path);
  assert(slow.stop.stopped == (authenticated && csrf));
  assert(audio.captured == (present && !response->success));
  std::cout << response->code << ' ' << response->success << ' ' << remaining << '\n';

  if (locked) CloseHandle(file);
  if (remaining) std::filesystem::remove(path);
  std::filesystem::remove(folder);
}
