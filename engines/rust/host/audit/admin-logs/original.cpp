#include <filesystem>
#include <fstream>
#include <iostream>
#include <iterator>
#include <memory>
#include "utility.hpp"

struct Response {
  void write(SimpleWeb::StatusCode code, const std::string &body,
             const SimpleWeb::CaseInsensitiveMultimap &headers) const {
    std::cout << static_cast<int>(code) << '\n';
    for (auto field : {"Content-Type", "X-Frame-Options", "Content-Security-Policy"}) {
      std::cout << field << ": " << headers.find(field)->second << '\n';
    }
    std::cout << '\n' << body;
  }
};

using resp_https_t = std::shared_ptr<Response>;
using req_https_t = bool;
bool authenticate(const resp_https_t &, const req_https_t &) { return true; }
void print_req(const req_https_t &) {}
namespace config {
  struct { std::string log_file; } sunshine;
}
namespace file_handler {
#define BOOST_LOG(level) if (false) std::clog
#include "read_file.inc"
#undef BOOST_LOG
}
#include "logs.inc"

int main(int argc, char **argv) {
  if (argc != 3) return 2;
  config::sunshine.log_file = argv[1];
  getLogs(std::make_shared<Response>(), true);
}
