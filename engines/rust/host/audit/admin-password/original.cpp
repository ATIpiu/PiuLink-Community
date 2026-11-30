#include <windows.h>
#include <bcrypt.h>

#include <boost/algorithm/string.hpp>
#include <boost/json/src.hpp>
#include <boost/property_tree/ptree.hpp>
#include <array>
#include <iostream>
#include <map>
#include <memory>
#include <numeric>
#include <sstream>

using namespace std::literals;

// Use native Windows SHA-256 and fixed test entropy. The extracted Sunshine
// Hex template and credential writer decide the actual verifier bytes.
namespace crypto {
  std::array<unsigned char, 32> hash(std::string bytes) {
    BCRYPT_ALG_HANDLE algorithm {};
    if (BCryptOpenAlgorithmProvider(&algorithm, BCRYPT_SHA256_ALGORITHM, nullptr, 0)) {
      throw std::runtime_error("SHA-256 provider failed");
    }
    std::array<unsigned char, 32> digest {};
    auto status = BCryptHash(algorithm, nullptr, 0, reinterpret_cast<PUCHAR>(bytes.data()),
                             static_cast<ULONG>(bytes.size()), digest.data(), digest.size());
    BCryptCloseAlgorithmProvider(algorithm, 0);
    if (status) throw std::runtime_error("SHA-256 failed");
    return digest;
  }
  std::string rand_alphabet(std::size_t bytes) {
    if (bytes != 16) throw std::runtime_error("unexpected salt length");
    return "New%FixtureSaltA";
  }
}

namespace config {
  struct {
    std::string username = "qa";
    std::string salt = "Old%FixtureSaltA";
    std::string password;
    std::string credentials_file = "fixture";
  } sunshine;
}

namespace fs {
  bool exists(const std::string &) { return true; }
}

namespace pt {
  using boost::property_tree::ptree;
  ptree profile;
  void read_json(const std::string &, ptree &output) { output = profile; }
  void write_json(const std::string &, const ptree &input) { profile = input; }
}

// The route only uses parse, defaulted string fields and a boolean status.
namespace nlohmann {
  class json {
    boost::json::value data = boost::json::object {};
  public:
    static json parse(std::stringstream &input) {
      return {boost::json::parse(input.str())};
    }
    json() = default;
    json(boost::json::value value): data(std::move(value)) {}
    std::string value(const char *key, const char *fallback) const {
      const auto *item = data.as_object().if_contains(key);
      return item ? std::string(item->as_string()) : fallback;
    }
    boost::json::value &operator[](const char *key) { return data.as_object()[key]; }
  };
}

struct Request {
  std::map<std::string, std::string> header;
  std::istringstream content;
};
using req_https_t = std::shared_ptr<Request>;
struct Response { std::string decision; };
using resp_https_t = std::shared_ptr<Response>;

void bad_request(const resp_https_t &response, const req_https_t &, const std::string &error) {
  response->decision = error;
}
bool authenticate(const resp_https_t &, const req_https_t &) { return true; }
std::string get_client_id(const req_https_t &) { return "qa"; }
bool validate_csrf_token(const resp_https_t &, const req_https_t &, const std::string &) { return true; }
void print_req(const req_https_t &) {}
void send_response(const resp_https_t &response, nlohmann::json &body) {
  response->decision = body["status"].as_bool() ? "accepted" : "rejected";
}

std::ostringstream ignored_logs;
#define BOOST_LOG(level) ignored_logs
#include "original.inc"

int main(int argc, char **argv) {
  if (argc != 3) return 1;
  auto &initial = config::sunshine;
  initial.password = util::hex(crypto::hash("prior:pass"s + initial.salt)).to_string();
  pt::profile.put("username", initial.username);
  pt::profile.put("password", initial.password);
  pt::profile.put("salt", initial.salt);
  pt::profile.put("root.uniqueid", "paired-root");
  auto request = std::make_shared<Request>();
  if (argv[1] != "none"sv) request->header.emplace("content-type", argv[1]);
  request->content.str(argv[2]);
  auto response = std::make_shared<Response>();
  savePassword(response, request);
  for (auto const expected: {"accepted", "Invalid Username", "Invalid Current Credentials", "Password Mismatch",
                             "Content type not provided", "Content type mismatch"}) {
    if (response->decision == expected) {
      std::cout << expected << '\n';
      break;
    }
  }
  if (response->decision == "accepted") {
    std::cout << initial.username << '\n' << initial.salt << '\n' << initial.password << '\n';
  }
  std::cout << pt::profile.get<std::string>("root.uniqueid") << '\n';
}
