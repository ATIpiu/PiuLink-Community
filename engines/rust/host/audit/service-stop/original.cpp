#include <cstdio>
#include <cstdlib>

constexpr int WAIT_OBJECT_0 = 0, ERROR_PROCESS_ABORTED = 1067;
int console_token = 0, signal_ok, delay_ms;
struct { int dwProcessId, hProcess; } process_info{};
bool RunTerminationHelper(int, int) {
    std::puts("signal");
    return signal_ok != 0;
}
int WaitForSingleObject(int, int ms) {
    std::printf("wait %d\n", ms);
    return delay_ms < 0 ? -1 : (delay_ms <= ms ? WAIT_OBJECT_0 : 258);
}
void TerminateProcess(int, int) { std::puts("force"); }

int main(int argc, char **argv) {
    if (argc != 3) return 1;
    signal_ok = std::atoi(argv[1]);
    delay_ms = std::atoi(argv[2]);
#include "graceful.inc"
    std::puts("done");
}
