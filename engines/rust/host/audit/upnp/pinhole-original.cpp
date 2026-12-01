#include <array>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <iostream>
#include <sstream>
#include <string>
#include <string_view>
#include <vector>

using namespace std::literals;
constexpr int IPv6 = 1;
constexpr int INET6_ADDRESS_STRLEN = 46;
constexpr int UPNPCOMMAND_SUCCESS = 0;
constexpr auto PORT_MAPPING_LIFETIME = 3600s;

std::string_view scenario;
unsigned cutoff, failures, writes;
std::ostringstream quiet;
#define BOOST_LOG(level) quiet

struct device_t {
    int present;
    explicit operator bool() const { return present != 0; }
};
struct IGDdatas { struct { char controlurl[8]; const char *servicetype; } IPv6FC; };
struct urls_t { const char *controlURL_6FC = "fixture"; const urls_t *operator->() const { return this; } };
struct mapping_t { struct { std::string lan, proto; } port; };

int upnpDiscover(int timeout, const char *, const char *, int, int family, int ttl, int *error) {
    std::cout << "discover " << timeout << ' ' << family << ' ' << ttl << '\n';
    *error = scenario == "discovery-error" ? -1 : 0;
    return scenario == "no-device" ? 0 : 1;
}

namespace upnp {
    int UPNP_GetValidIGDStatus(device_t &, urls_t *, IGDdatas *data, std::array<char, INET6_ADDRESS_STRLEN> &address) {
        std::cout << "identify\n";
        std::strcpy(address.data(), "2001:db8::5");
        std::strcpy(data->IPv6FC.controlurl, scenario == "no-service" ? "" : "/test");
        data->IPv6FC.servicetype = "WANIPv6FirewallControl:1";
        return scenario == "not-igd" ? 3 : (scenario == "disconnected" ? 2 : 1);
    }
}

std::string_view status_string(int) { return "fixture"; }

int UPNP_GetFirewallStatus(const char *, const char *, int *enabled, int *allowed) {
    std::cout << "firewall-status\n";
    *enabled = scenario != "disabled-but-allowed";
    *allowed = scenario != "blocked";
    return scenario == "status-error" ? 606 : 0;
}

int UPNP_AddPinhole(const char *, const char *, const char *remote, const char *remote_port,
                    const char *client, const char *port, const char *proto, const char *duration, char *) {
    auto result = (failures & (1u << writes++)) != 0 ? 606 : 0;
    std::cout << "add " << (remote[0] ? remote : "*") << ' ' << remote_port << ' '
              << client << ' ' << port << ' ' << proto << ' ' << duration << ' ' << result << '\n';
    return result;
}

namespace mail {
    constexpr int shutdown = 0;
    struct Event { bool peek() const { return writes >= cutoff; } };
    struct Manager {
        template<class T> auto event(int) const { return &signal; }
        Event signal;
    } manager;
    auto *man = &manager;
}

struct Fixture {
    std::vector<mapping_t> mappings;
#include "pinhole.inc"
};

int main(int argc, char **argv) {
    if (argc != 5) return 2;
    scenario = argv[1];
    cutoff = std::atoi(argv[2]);
    failures = std::atoi(argv[3]);
    const auto base = std::atoi(argv[4]);
    Fixture fixture {{
        {{std::to_string(base + 21), "TCP"}},
        {{std::to_string(base + 9), "UDP"}},
        {{std::to_string(base + 11), "UDP"}},
        {{std::to_string(base + 10), "UDP"}},
        {{std::to_string(base), "TCP"}},
        {{std::to_string(base - 5), "TCP"}},
    }};
    (void)fixture.create_ipv6_pinholes();
}
