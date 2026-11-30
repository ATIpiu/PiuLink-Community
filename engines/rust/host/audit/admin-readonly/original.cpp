#include <windows.h>
#include <algorithm>
#include <cstdlib>
#include <filesystem>
#include <format>
#include <fstream>
#include <functional>
#include <iostream>
#include <iterator>
#include <memory>
#include <optional>
#include <sstream>
#include <string_view>
#include <unordered_map>
#include <vector>
#include <nlohmann/json.hpp>

using namespace std::string_view_literals;
using resp_https_t = std::shared_ptr<std::ostream>;
using req_https_t = bool;

void print_req(const req_https_t &) {}
bool authenticate(const resp_https_t &, const req_https_t &request) { return request; }
void send_response(const resp_https_t &response, const nlohmann::json &document) {
  *response << document.dump() << '\n';
}

namespace config {
  struct { std::string locale; } sunshine;
#define KITTY_WHILE_LOOP(init, condition, body) for (init; condition;) body
#define TUPLE_2D(a, b, expression) auto [a, b] = expression
#define BOOST_LOG(level) std::clog
#include "configuration.inc"
#undef BOOST_LOG
#undef TUPLE_2D
#undef KITTY_WHILE_LOOP
}

namespace platf {
#include "version.inc"
}

#include "locale.inc"
#include "vigembus.inc"

int main(int argc, char **argv) {
  if (argc != 3) return 2;
  auto response = std::shared_ptr<std::ostream>(&std::cout, [](auto *) {});
  std::string_view mode = argv[1];
  if (mode == "locale") {
    std::ifstream file(argv[2], std::ios::binary);
    if (!file) return 3;
    const std::string bytes{std::istreambuf_iterator<char>(file), {}};
    auto vars = config::parse_config(bytes);
    using config::string_restricted_f;
#include "apply_locale.inc"
    getLocale(response, true);
  } else if (mode == "driver") {
    if (std::string_view(argv[2]) != "actual" && _putenv_s("SystemRoot", argv[2])) return 3;
    getViGEmBusStatus(response, true);
  } else {
    return 2;
  }
}
