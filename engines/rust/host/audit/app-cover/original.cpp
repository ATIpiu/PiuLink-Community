#include <algorithm>
#include <array>
#include <cstdint>
#include <filesystem>
#include <format>
#include <fstream>
#include <iostream>
#include <map>
#include <memory>
#include <nlohmann/json.hpp>
#include <boost/algorithm/string/case_conv.hpp>
#include <sstream>
#include <string>

namespace fs = std::filesystem;
using namespace std::string_view_literals;

#define DEFAULT_APP_IMAGE_PATH SUNSHINE_ASSETS_DIR "/box.png"
struct IgnoreLog {
  template <typename T>
  IgnoreLog& operator<<(const T&) { return *this; }
};
#define BOOST_LOG(level) IgnoreLog()

namespace config {
  struct { std::string file_apps = "apps.json"; } stream;
}

namespace file_handler {
  std::string read_file(const char* path) {
    std::ifstream file(path, std::ios::binary);
    return {std::istreambuf_iterator<char>(file), {}};
  }
}

namespace SimpleWeb {
  enum class StatusCode { success_ok = 200 };
  using CaseInsensitiveMultimap = std::multimap<std::string, std::string>;
}

struct Request {
  std::array<std::string, 2> path_match;
};
struct Response {
  int status;
  std::string bytes;
  void write(SimpleWeb::StatusCode value, std::istream& stream, SimpleWeb::CaseInsensitiveMultimap&) {
    status = static_cast<int>(value);
    bytes.assign(std::istreambuf_iterator<char>(stream), {});
  }
};
using req_https_t = std::shared_ptr<Request>;
using resp_https_t = std::shared_ptr<Response>;

bool authenticate(const resp_https_t&, const req_https_t&) { return true; }
void print_req(const req_https_t&) {}
void bad_request(const resp_https_t& response, const req_https_t&, const std::string&) {
  response->status = 400;
}
void not_found(const resp_https_t& response, const req_https_t&, const std::string&) {
  response->status = 404;
}

namespace proc {
#include "validate.inc"
}
#include "index.inc"
#include "cover.inc"

int main(int argc, char** argv) {
  if (argc != 3) return 1;
  config::stream.file_apps = argv[1];
  auto request = std::make_shared<Request>();
  request->path_match[1] = argv[2];
  auto response = std::make_shared<Response>();
  getCover(response, request);
  std::uint64_t checksum = 0xcbf29ce484222325ULL;
  for (unsigned char byte : response->bytes)
    checksum = (checksum ^ byte) * 0x100000001b3ULL;
  std::cout << response->status << " " << response->bytes.size() << " " << checksum << '\n';
}
