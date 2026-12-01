#include <filesystem>
#include <format>
#include <iostream>
#include <string>
#include <system_error>
#include <nlohmann/json.hpp>
using nlohmann::json;
struct request_t {};
struct response_t { mutable json body; };
using resp_https_t = response_t;
using req_https_t = request_t;
bool authenticate(const response_t&, const request_t&) { return true; }
std::string get_client_id(const request_t&) { return "fixture"; }
bool validate_csrf_token(const response_t&, const request_t&, const std::string&) { return true; }
void print_req(const request_t&) {}
void send_response(const response_t& response, const json& body) { response.body = body; }
std::filesystem::path fixture_appdata;
namespace platf {
std::filesystem::path appdata() { return fixture_appdata; }
struct child_t { int code{}; bool wait_fails{};
  void wait(std::error_code& ec) { if (wait_fails) ec = std::make_error_code(std::errc::io_error); }
  int exit_code() const { return code; }
};
inline int mock_fault = 0;
inline int requested_exit = 0;
child_t run_command(bool, bool, const std::string&, const std::filesystem::path&, int,
                    void*, std::error_code& ec, void*) {
  if (mock_fault == 1) ec = std::make_error_code(std::errc::permission_denied);
  return {requested_exit, mock_fault == 2};
}
}
namespace boost {
namespace filesystem { using path = std::filesystem::path; }
namespace process { namespace v1 { using environment = int; } }
namespace this_process { inline int environment() { return 0; } }
}
#include "handler.inc"
int main(int argc, char** argv) {
  if (argc != 3) return 2;
  fixture_appdata = std::filesystem::path(argv[1]) / "data";
  const std::string mode = argv[2];
  platf::mock_fault = mode == "launch" ? 1 : mode == "wait" ? 2 : 0;
  platf::requested_exit = mode == "3010" ? 3010 : mode == "nonzero" ? 1603 : 0;
  response_t response; request_t request;
  installViGEmBus(response, request);
  for (const auto& [mode_name, prefix] : std::initializer_list<std::pair<std::string, std::string>>{
         {"launch", "Failed to start installer: "}, {"wait", "Installer failed: "}}) {
    if (mode == mode_name && response.body.contains("error") && response.body["error"].is_string()) {
      auto detail = response.body["error"].get<std::string>();
      if (detail.starts_with(prefix)) response.body["error"] = prefix + "<OS_ERROR>";
    }
  }
  std::cout << response.body.dump() << "\n";
}
