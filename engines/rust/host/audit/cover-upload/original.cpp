#include <curl/curl.h>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <memory>
#include <sstream>
#include <string_view>
#include <nlohmann/json.hpp>
#include "crypto.hpp"
#include "utility.hpp"

namespace fs = std::filesystem;
using namespace std::string_view_literals;

struct Response {
  void write(const std::string &body, const SimpleWeb::CaseInsensitiveMultimap &headers) const {
    write(SimpleWeb::StatusCode::success_ok, body, headers);
  }
  void write(SimpleWeb::StatusCode code, const std::string &body,
             const SimpleWeb::CaseInsensitiveMultimap &) const {
    auto data = nlohmann::json::parse(body);
    if (data.contains("path")) {
      data["path"] = "covers/" + fs::path(data["path"].get<std::string>()).filename().string();
    }
    std::cout << static_cast<int>(code) << ' ' << data.dump() << '\n';
  }
};
struct Request { std::ifstream content; };
using resp_https_t = std::shared_ptr<Response>;
using req_https_t = std::shared_ptr<Request>;
bool authenticate(const resp_https_t &, const req_https_t &) { return true; }
bool check_content_type(const resp_https_t &, const req_https_t &, std::string_view) { return true; }

namespace platf {
  fs::path directory;
  const fs::path &appdata() { return directory; }
}
namespace file_handler {
  bool make_directory(const std::string &path) { return fs::exists(path) || fs::create_directories(path); }
}
namespace http {
#include "url.inc"
  std::string fixture;
  bool download_file(const std::string &, const std::string &file) {
    // Sunshine opens the destination before attempting the download. Simulate
    // a successful reply or a failed transport without contacting the provider.
    std::ofstream output(file, std::ios::binary);
    if (fixture == "fail" || !output) return false;
    std::ifstream input(fixture, std::ios::binary);
    output << input.rdbuf();
    return input && output;
  }
}

#define BOOST_LOG(level) if (false) std::clog
#include "upload.inc"

int main(int argc, char **argv) {
  if (argc != 4) return 2;
  platf::directory = fs::path(argv[1]) / "original";
  fs::create_directories(platf::directory);
  auto request = std::make_shared<Request>();
  request->content.open(argv[2], std::ios::binary);
  if (!request->content) return 3;
  http::fixture = argv[3];
  uploadCover(std::make_shared<Response>(), request);
}
