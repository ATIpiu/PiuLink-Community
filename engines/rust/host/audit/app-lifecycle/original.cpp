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

namespace display_device {
    int restores{};
    void revert_configuration() { ++restores; }
}
namespace proc {
    struct Entry { std::string name; };
    struct proc_t {
        int _app_id = -1;
        Entry _app;
        std::string get_last_run_app_name();
        void selected(int app_id, const Entry* iter) {
#include "selected.inc"
        }
        void finished();
    };
    proc_t proc;
    void proc_t::finished() {
#include "finished.inc"
    }
#include "getter.inc"
}

int main(int argc, char**argv) {
    if (argc == 5 && std::string_view(argv[1]) == "--app-exit") {
        proc::Entry entry{argv[3]};
        proc::proc.selected(std::stoi(argv[2]), &entry);
        entry.name = argv[4];
        proc::proc.finished();
        std::cout << display_device::restores << ' ';
        proc::proc.finished();
        std::cout << display_device::restores << '\n';
        return 0;
    }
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
