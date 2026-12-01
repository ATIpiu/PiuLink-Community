#include <windows.h>
#include <fstream>
#include <string>
#include <string_view>

static bool ignore_close;
static bool closing;
static LRESULT CALLBACK window_proc(HWND window, UINT message, WPARAM wparam, LPARAM lparam) {
    if (message == WM_CLOSE) {
        std::ofstream("requested") << "close\n";
        if (!ignore_close) {
            closing = true;
            PostMessageW(window, WM_APP, 0, 0);
        }
        return 0;
    }
    return DefWindowProcW(window, message, wparam, lparam);
}

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    std::string_view mode(argv[1]);
    if (mode == "descendant") {
        wchar_t path[MAX_PATH];
        if (!GetModuleFileNameW(nullptr, path, MAX_PATH)) return 5;
        std::wstring command = L"\"" + std::wstring(path) + L"\" filtered";
        STARTUPINFOW startup{};
        startup.cb = sizeof(startup);
        PROCESS_INFORMATION child{};
        if (!CreateProcessW(path, command.data(), nullptr, nullptr, FALSE, 0,
                            nullptr, nullptr, &startup, &child)) return 6;
        CloseHandle(child.hThread);
        auto result = WaitForSingleObject(child.hProcess, 15000);
        DWORD code = 7;
        if (result == WAIT_OBJECT_0) GetExitCodeProcess(child.hProcess, &code);
        CloseHandle(child.hProcess);
        return static_cast<int>(code);
    }
    if (mode == "windowless") {
        std::ofstream("ready") << "no window\n";
        Sleep(15000);
        return 3;
    }
    ignore_close = mode == "ignore";
    WNDCLASSW cls{};
    cls.lpfnWndProc = window_proc;
    cls.hInstance = GetModuleHandleW(nullptr);
    cls.lpszClassName = L"PiuLinkQaClose";
    if (!RegisterClassW(&cls) ||
        !CreateWindowExW(0, cls.lpszClassName, L"QA", WS_OVERLAPPED, 0, 0, 0, 0,
                         nullptr, nullptr, cls.hInstance, nullptr)) return 4;
    std::ofstream("ready") << "window\n";
    MSG msg;
    // Sent messages run in the target procedure even when GetMessage filters posted messages.
    const UINT filter = mode == "filtered" ? WM_APP : 0;
    while (!closing && GetMessageW(&msg, nullptr, filter, filter) > 0) DispatchMessageW(&msg);
    std::ofstream("finished") << "loop exited\n";
    return 0;
}
