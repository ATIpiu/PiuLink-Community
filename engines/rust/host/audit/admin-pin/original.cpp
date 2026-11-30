#include <algorithm>
#include <chrono>
#include <cctype>
#include <format>
#include <fstream>
#include <iostream>
#include <map>
#include <memory>
#include <mutex>
#include <nlohmann/json.hpp>
#include <sstream>
#include <string>

using namespace std::string_view_literals;
using json = nlohmann::json;
namespace pt {
  struct ptree {
    template<class T> void put(const char *, const T &) {}
  };
  void write_xml(std::ostream &stream, const ptree &) { stream << "<held/>"; }
}

namespace SimpleWeb {
  enum class StatusCode { client_error_bad_request = 400 };
  using CaseInsensitiveMultimap = std::multimap<std::string, std::string>;
  void to_json(json &value, StatusCode code) { value = static_cast<int>(code); }
}

struct Held {
  bool resumed = false;
  void write(const std::string &) { resumed = true; }
};
struct Response {
  json result;
  void write(SimpleWeb::StatusCode code, const std::string &body,
             const SimpleWeb::CaseInsensitiveMultimap &headers) {
    if (!result.is_null()) return;
    const auto parsed = json::parse(body);
    result = {{"code", static_cast<int>(code)}, {"status", parsed.at("status")},
              {"deny_frames", headers.count("X-Frame-Options") == 1}};
  }
  void write(const std::string &body, const SimpleWeb::CaseInsensitiveMultimap &headers) {
    write(static_cast<SimpleWeb::StatusCode>(200), body, headers);
  }
};
struct Request {
  std::stringstream content;
};

using resp_https_t = std::shared_ptr<Response>;
using req_https_t = std::shared_ptr<Request>;
bool check_content_type(const resp_https_t &, const req_https_t &, const char *) { return true; }
bool authenticate(const resp_https_t &, const req_https_t &) { return true; }
std::string get_client_id(const req_https_t &) { return "qa"; }
bool validate_csrf_token(const resp_https_t &, const req_https_t &, const std::string &) { return true; }
void print_req(const req_https_t &) {}
std::ostringstream silent_log;
#define BOOST_LOG(...) silent_log

namespace nvhttp {
  enum class PAIR_PHASE { NONE, CHALLENGE };
  struct Async {
    std::shared_ptr<Held> http, https;
    Async() = default;
    Async(std::shared_ptr<Held> input): http(std::move(input)) {}
    bool has_left() const { return bool(http); }
    bool has_right() const { return bool(https); }
    std::shared_ptr<Held> left() const { return http; }
    std::shared_ptr<Held> right() const { return https; }
  };
  struct Session {
    PAIR_PHASE last_phase = PAIR_PHASE::NONE;
    struct {std::string name;} client;
    struct {Async response;} async_insert_pin;
  };
  bool device_access_required = false;
  bool expired = false;
  std::mutex pairing_mutex;
  std::map<int, Session> map_id_sess;
  std::chrono::steady_clock::time_point pairing_deadline = std::chrono::steady_clock::now() + std::chrono::seconds(120);
  void expire_pairing() { if (expired) map_id_sess.clear(); }
  void getservercert(Session &sess, pt::ptree &, const std::string &) { sess.last_phase = PAIR_PHASE::CHALLENGE; }
  #include "pin.inc"
}

#include "save.inc"

int main(int argc, char **argv) {
  if (argc != 3) return 2;
  const std::string mode = argv[1];
  auto holder = std::make_shared<Held>();
  nvhttp::device_access_required = mode == "gated";
  nvhttp::expired = mode == "expired";
  if (mode != "idle") {
    auto &sess = nvhttp::map_id_sess[0];
    if (mode == "http" || mode == "gated" || mode == "expired") sess.async_insert_pin.response.http = holder;
    if (mode == "https") sess.async_insert_pin.response.https = holder;
    if (mode == "repeat") sess.last_phase = nvhttp::PAIR_PHASE::CHALLENGE;
  }
  auto response = std::make_shared<Response>();
  auto request = std::make_shared<Request>();
  request->content << std::ifstream(argv[2], std::ios::binary).rdbuf();
  savePin(response, request);
  response->result["resumed"] = holder->resumed;
  response->result["name"] = holder->resumed ? nvhttp::map_id_sess[0].client.name : "";
  std::cout << response->result.dump() << '\n';
}
