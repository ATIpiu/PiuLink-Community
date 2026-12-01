#include <cstdlib>
#include <cstring>
#include <iostream>
#include <sstream>
#include <string>
#include <string_view>
#include <chrono>

using namespace std::literals;
constexpr auto PORT_MAPPING_LIFETIME = 3600s;
constexpr auto UPNPCOMMAND_SUCCESS = 0;

struct IGDdatas { struct { const char *servicetype; } first; };
struct urls_t { const char *controlURL; const urls_t *operator->() const { return this; } };
struct mapping_t {
  struct { std::string wan, lan, proto; } port;
  std::string description;
};

std::string_view mode;
int lease_error, static_error;
std::ostringstream ignored;
#define BOOST_LOG(level) ignored

int UPNP_GetSpecificPortMappingEntry(const char *, const char *, const char *, const char *,
    const char *, char *client, char *port, char *description, char *enabled, char *lease) {
  std::cout << "lookup\n";
  if (mode == "missing") return 714;
  if (mode == "unknown") return 501;
  if (mode == "unauthorized") return 606;
  std::strcpy(client, mode == "foreign" ? "192.0.2.3" : "192.0.2.2");
  std::strcpy(port, "48010");
  std::strcpy(description, "Sunshine - RTSP");
  std::strcpy(enabled, "1");
  std::strcpy(lease, mode == "static" ? "0" : "3550");
  return 0;
}

int UPNP_DeletePortMapping(const char *, const char *, const char *, const char *, const char *) {
  std::cout << "delete\n";
  return 0;
}

int UPNP_AddPortMapping(const char *, const char *, const char *wan, const char *lan,
    const char *, const char *, const char *proto, const char *, const char *lease) {
  std::cout << "add " << proto << ' ' << wan << ' ' << lan << ' ' << lease << '\n';
  return std::atoi(lease) == 0 ? static_error : lease_error;
}

#include "mapping.inc"

int main(int argc, char **argv) {
  if (argc != 7) return 2;
  mode = argv[1];
  lease_error = std::atoi(argv[2]);
  static_error = std::atoi(argv[3]);
  const mapping_t mapping {{argv[5], argv[5], argv[4]}, argv[6]};
  const bool success = map_upnp_port({{"service"}}, {"loopback-fixture"}, "192.0.2.2", mapping);
  std::cout << "ready=" << success << '\n';
}
