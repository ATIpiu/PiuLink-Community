#include <chrono>
#include <iostream>
#include <map>
#include <mutex>
#include <string>
#include <string_view>

using namespace std::literals;
struct request {
  const request& remote_endpoint() const { return *this; }
  const char* address() const { return "127.0.0.1"; }
};
using resp_https_t = int;
using req_https_t = const request*;
namespace net {
  std::string_view addr_to_normalized_string(const char* address) { return address; }
}
void bad_request(const resp_https_t&, const req_https_t&, const std::string& message) {
  std::cout << message << '\n';
}
struct ignored {
  const ignored& operator<<(std::string_view) const { return *this; }
};
#define BOOST_LOG(level) ignored{}

char next_token = 'A';
namespace crypto {
  std::string rand_alphabet(size_t bytes) { return std::string(bytes, next_token); }
}
std::chrono::steady_clock::time_point fixture_time;
auto fixture_now() { return fixture_time; }

#include "original.inc"

int main(int argc, char** argv) {
  if ((argc - 1) % 4 != 0) return 2;
  request input;
  for (int i = 1; i < argc; i += 4) {
    fixture_time = std::chrono::steady_clock::time_point(std::chrono::milliseconds(std::stoll(argv[i + 1])));
    const std::string account = argv[i + 2];
    const std::string value = argv[i + 3];
    if (argv[i] == "issue"sv) {
      next_token = value[0];
      std::cout << "issued " << generate_csrf_token(account) << '\n';
    } else if (validate_stored_csrf_token(0, &input, account, value == "-" ? "" : value)) {
      std::cout << "accept\n";
    }
  }
}
