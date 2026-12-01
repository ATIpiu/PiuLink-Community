#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <boost/process/v1.hpp>
#include <chrono>
#include <cstdlib>
#include <filesystem>
#include <iostream>
#include <set>
#include <string_view>
#include <thread>

using namespace std::literals;
namespace fs = std::filesystem;
namespace bp = boost::process::v1;
#define BOOST_LOG(level) if (false) std::cerr
namespace util {
    template<class F> struct guard { F f; ~guard() { f(); } };
    template<class F> auto fail_guard(F f) { return guard<F>{f}; }
}
namespace platf {
#include "windows.inc"
}
#include "terminate.inc"

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    auto dir = fs::temp_directory_path() / ("piulink-close-cpp-" + std::to_string(GetCurrentProcessId()));
    if (!fs::create_directory(dir)) return 3;
    bp::group group;
    auto fixture = fs::absolute(argv[0]).parent_path() / "window.exe";
    bp::child child(fixture.string(), argv[1], bp::start_dir=dir.string(), group);
    auto process = OpenProcess(SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, FALSE, child.id());
    auto until = std::chrono::steady_clock::now() + 4s;
    while (!fs::exists(dir/"ready") && std::chrono::steady_clock::now() < until)
        std::this_thread::sleep_for(10ms);
    if (!process || !fs::exists(dir/"ready")) return 4;
    terminate_process_group(child, group, std::chrono::seconds(std::stoi(argv[2])));
    auto ended = WaitForSingleObject(process, 5000) == WAIT_OBJECT_0;
    DWORD code = STILL_ACTIVE;
    if (!GetExitCodeProcess(process, &code)) return 6;
    CloseHandle(process);
    std::cout << fs::exists(dir/"requested") << ' ' << fs::exists(dir/"finished")
              << ' ' << ended << ' ' << (code == 0) << '\n';
    for (auto file : {"ready","requested","finished"}) fs::remove(dir/file);
    fs::remove(dir);
    return ended ? 0 : 5;
}
