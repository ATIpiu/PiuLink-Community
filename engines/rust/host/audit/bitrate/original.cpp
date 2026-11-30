#include <array>
#include <cstdint>
#include <cstring>
#include <iostream>
#include <string>
#include <string_view>

struct Event {
    const char* name{};
    void raise(uint32_t value) {
        std::cout << (std::string_view{name} == "piulink_content_adaptive" ? "adaptive " : "request ")
                  << value << '\n';
    }
};
struct Mail {
    template<typename T> Event* event(const char* name) { sink.name = name; return &sink; }
    Event sink;
};
struct session_t {
    struct { int controlProtocolType; } config;
    Mail* mail;
};
namespace util::endian { uint32_t little(uint32_t value) { return value; } }
void send_piulink_ack(session_t*, uint32_t op, uint32_t value) {
    std::cout << "ack " << op << ' ' << value << '\n';
}
struct Server {
    void (*handler)(session_t*, const std::string_view&) {};
    void map(int, decltype(handler) registered) { handler = registered; }
};
int main(int argc, char** argv) {
    if (argc != 5) return 2;
    Server table; auto server = &table;
#include "rate.inc"
    Mail mail;
    session_t session{{std::stoi(argv[1])}, &mail};
    std::array<uint32_t, 3> body{uint32_t(std::stoul(argv[2])), uint32_t(std::stoul(argv[3])), 0};
    auto n = std::stoul(argv[4]);
    if (n > sizeof(body)) return 2;
    table.handler(&session, {reinterpret_cast<const char*>(body.data()), n});
}
