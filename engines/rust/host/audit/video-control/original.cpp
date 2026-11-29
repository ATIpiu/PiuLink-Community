// Bind the original two callbacks to observable mail events in a private process.
#include <array>
#include <cstdint>
#include <cstring>
#include <functional>
#include <iostream>
#include <map>
#include <sstream>
#include <string_view>
using namespace std::string_view_literals;
#include "packet_types.inc"

struct Idr {
    void raise(bool enabled) { if (enabled) std::cout << "idr\n"; }
};
struct Invalidate {
    void raise(std::pair<std::int64_t, std::int64_t> range) {
        std::cout << "invalidate " << range.first << ' ' << range.second << '\n';
    }
};
struct session_t {
    struct { Idr *idr_events; Invalidate *invalidate_ref_frames_events; } video;
};
struct Server {
    using Handler = std::function<void(session_t *, const std::string_view &)>;
    std::map<int, Handler> handlers;
    void map(int kind, Handler func) { handlers.emplace(kind, func); }
};

int main(int argc, char **argv) {
    if (argc != 5) return 2;
    std::ostringstream logs;
#define BOOST_LOG(level) logs
    Server registry;
    auto server = &registry;
#include "callbacks.inc"
    Idr idr;
    Invalidate invalidate;
    session_t session{{&idr, &invalidate}};
    std::array<std::int64_t, 3> frames {std::stoll(argv[2]), std::stoll(argv[3]), 0};
    const size_t bytes = std::stoul(argv[4]);
    const int kind = std::stoi(argv[1]);
    if (bytes > sizeof(frames) || (kind == packetTypes[IDX_INVALIDATE_REF_FRAMES] && bytes < 16)) return 2;
    if (auto it = registry.handlers.find(kind); it != registry.handlers.end()) {
        it->second(&session, {reinterpret_cast<const char *>(frames.data()), bytes});
    }
}
