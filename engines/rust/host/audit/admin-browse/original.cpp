#include <windows.h>
#include <algorithm>
#include <clocale>
#include <codecvt>
#include <filesystem>
#include <iostream>
#include <locale>
#include <memory>
#include <string_view>
#include <boost/algorithm/string/case_conv.hpp>
#include <nlohmann/json.hpp>
#include "utility.hpp"

using namespace std::string_view_literals;
namespace fs = std::filesystem;

struct Response {
  void write(const std::string &json, const SimpleWeb::CaseInsensitiveMultimap &) const {
    std::cout << "200 " << json << '\n';
  }
  void write(SimpleWeb::StatusCode code, const std::string &json,
             const SimpleWeb::CaseInsensitiveMultimap &) const {
    std::cout << static_cast<int>(code) << ' ' << json << '\n';
  }
};

struct Request {
  std::string query;
  auto parse_query_string() const { return SimpleWeb::QueryString::parse(query); }
};

using resp_https_t = std::shared_ptr<Response>;
using req_https_t = std::shared_ptr<Request>;
void print_req(const req_https_t &) {}
bool authenticate(const resp_https_t &, const req_https_t &) { return true; }
#define BOOST_LOG(level) if (false) std::clog
#include "browse.inc"

int main(int argc, char **argv) {
  if (argc != 3) return 2;
  std::setlocale(LC_ALL, "C");
  std::locale::global(std::locale(std::locale(), new std::codecvt_utf8<wchar_t>));
  fs::current_path(argv[1]);
  browseDirectory(std::make_shared<Response>(), std::make_shared<Request>(Request{argv[2]}));
}
