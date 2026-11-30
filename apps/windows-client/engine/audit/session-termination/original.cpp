#include <cstdlib>
#include <iostream>
#include <sstream>
#include <vector>

#include "codes.inc"

#define Limelog(...) ((void)0)
#define LC_ASSERT(...) ((void)0)

static bool ConnectionInterrupted, alreadyTerminated, unexpected;
static int terminationCallbackErrorCode, terminationCallbackThread;
static std::vector<int> delivered;
static int classOf(int reason) {
#include "classify.inc"
}
static void originalTerminationCallback(int error) {
    delivered.push_back(error);
    if (classOf(error) != 0) unexpected = true;
}
static int PltCreateThread(const char*, void (*worker)(void*), void*, int*) { worker(nullptr); return 0; }
static void PltDetachThread(int*) {}

#include "dispatch.inc"

int main(int count, char** args) {
    if (count != 2) return 1;
    std::istringstream trace(args[1]);
    for (char op; trace >> op;) {
        int error;
        switch (op) {
        case 'a': ConnectionInterrupted = alreadyTerminated = false; unexpected = true; break;
        case 's': unexpected = false; break;
        case 't': trace >> error; ClInternalConnectionTerminated(error); break;
        case 'i': ConnectionInterrupted = true; break;
        case 'q': std::cout << "quit " << !unexpected << '\n'; break;
        case 'c': trace >> error; std::cout << "class " << classOf(error) << '\n'; break;
        case 'd':
            ConnectionInterrupted = alreadyTerminated = true;
            for (int reason : delivered) std::cout << "callback " << reason << '\n';
            delivered.clear();
            break;
        default: return 1;
        }
    }
}
