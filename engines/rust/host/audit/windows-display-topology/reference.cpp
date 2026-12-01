#include <algorithm>
#include <iostream>
#include <iterator>
#include <set>
#include <sstream>
#include <string>
#include <tuple>
#include <vector>

using ActiveTopology = std::vector<std::vector<std::string>>;
struct SingleDisplayConfiguration {
#include "device-preparation.inc"
};
struct SingleDisplayConfigState {
    struct Initial {
        ActiveTopology m_topology;
        std::set<std::string> m_primary_devices;
    };
};
class QuietLog {
public:
    template <typename T>
    const QuietLog& operator<<(const T&) const { return *this; }
};
template <typename T, typename... Args>
const T& toJson(const T& value, const Args&...) { return value; }
constexpr int JSON_COMPACT = 0;
#define DD_LOG(...) QuietLog{}
#include "topology-functions.inc"
#include "capture-audio.inc"

std::vector<std::string> split(const std::string& value, char separator) {
    std::istringstream input{value};
    std::vector<std::string> output;
    std::string part;
    while (std::getline(input, part, separator)) {
        output.push_back(part);
    }
    return output;
}

template <typename Items>
void print_joined(const Items& items, char separator) {
    bool first = true;
    for (const auto& item : items) {
        if (!first) std::cout << separator;
        std::cout << item;
        first = false;
    }
}

int main(int argc, char** argv) {
    if (argc != 5) return 1;
    using Prep = SingleDisplayConfiguration::DevicePreparation;
    const auto kind = std::string{argv[1]};
    const Prep requested = kind == "verify" ? Prep::VerifyOnly
        : kind == "active" ? Prep::EnsureActive
        : kind == "primary" ? Prep::EnsurePrimary : Prep::EnsureOnlyDisplay;
    const auto primary = split(argv[3], ',');
    SingleDisplayConfigState::Initial initial{{}, {primary.begin(), primary.end()}};
    for (const auto& group : split(argv[4], '/')) {
        initial.m_topology.push_back(split(group, ','));
    }
    const auto [topology, target, additional] =
        computeNewTopologyAndMetadata(requested, argv[2], initial);
    std::cout << target << '|';
    print_joined(additional, ',');
    for (const auto& group : topology) {
        std::cout << '|';
        print_joined(group, ',');
    }
    std::cout << "|capture_audio=" << capture_audio(initial.m_topology, topology) << '\n';
}
