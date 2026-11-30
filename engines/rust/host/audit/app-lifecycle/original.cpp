#include <chrono>
#include <iostream>
#include <string_view>
using namespace std::literals;
#define BOOST_LOG(level) if(false) std::cerr
namespace platf { bool alive; bool process_group_running(std::uintptr_t) { return alive; } }
struct Process {
    bool live; int code;
    bool running() const { return live; }
    int native_exit_code() const { return code; }
    int native_handle() const { return 1; }
    int exit_code() const { return code; }
    explicit operator bool() const { return true; }
};
struct State {
    bool placebo;
    struct { bool wait_all; bool auto_detach; } _app;
    Process _process_group, _process;
    int _app_id = 42;
    bool closed = false;
    std::chrono::steady_clock::time_point _app_launch_time{};
    std::chrono::steady_clock::time_point sample;
    void terminate() { closed = true; }
    int running() {
#include "running.inc"
    }
};
int main(int argc, char**argv) {
    if (argc != 7) return 2;
    State s{};
    s.placebo = std::stoi(argv[1]);
    s._app.wait_all = std::stoi(argv[2]);
    platf::alive = std::stoi(argv[3]);
    s._process.code = std::stoi(argv[4]); s._process.live = s._process.code == -1;
    s._app.auto_detach = std::stoi(argv[5]);
    s.sample += std::chrono::milliseconds(std::stoi(argv[6]));
    auto id = s.running();
    std::cout << (s.closed ? "exited" : s.placebo ? "detached" : "running") << " " << id << "\n";
}
