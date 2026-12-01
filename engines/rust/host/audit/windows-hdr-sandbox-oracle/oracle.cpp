#include <windows.h>
#include <cwchar>
#include <iostream>
#include <optional>
#include <string>
#include <vector>

static const char* phase = "boot";

void trace(const char* call, LONG result) {
    std::cout << "{\"phase\":\"" << phase << "\",\"call\":\"" << call
              << "\",\"result\":" << result << "}" << std::endl;
}

void trace_device(const char* call, LONG result, const DISPLAYCONFIG_DEVICE_INFO_HEADER& header) {
    std::cout << "{\"phase\":\"" << phase << "\",\"call\":\"" << call
              << "\",\"result\":" << result << ",\"type\":" << int(header.type)
              << ",\"size\":" << header.size << ",\"adapterHigh\":" << header.adapterId.HighPart
              << ",\"adapterLow\":" << header.adapterId.LowPart << ",\"id\":" << header.id
              << "}" << std::endl;
}

LONG trace_get(DISPLAYCONFIG_DEVICE_INFO_HEADER* header) {
    const auto result = ::DisplayConfigGetDeviceInfo(header);
    trace_device("DisplayConfigGetDeviceInfo", result, *header);
    return result;
}

LONG trace_set(DISPLAYCONFIG_DEVICE_INFO_HEADER* header) {
    const auto result = ::DisplayConfigSetDeviceInfo(header);
    trace_device("DisplayConfigSetDeviceInfo", result, *header);
    return result;
}

BOOL trace_version(LPOSVERSIONINFOEXA version, DWORD type, DWORDLONG mask) {
    const auto result = ::VerifyVersionInfoA(version, type, mask);
    const auto error = result ? ERROR_SUCCESS : ::GetLastError();
    trace("VerifyVersionInfoA", error);
    ::SetLastError(error);
    return result;
}

enum class HdrState { Disabled, Enabled };

class WinApiLayerInterface {
public:
    std::string getErrorString(LONG error) const { return std::to_string(error); }
};

class WinApiLayer : public WinApiLayerInterface {
public:
    std::optional<HdrState> getHdrState(const DISPLAYCONFIG_PATH_INFO& path) const;
    bool setHdrState(const DISPLAYCONFIG_PATH_INFO& path, HdrState state);
};

// Keep the pinned method bodies untouched. The wrappers log raw Windows results.
class IgnoreUpstreamLog {
public:
    template <class T> const IgnoreUpstreamLog& operator<<(const T&) const { return *this; }
};

#define DD_LOG(level) IgnoreUpstreamLog{}
#define DisplayConfigGetDeviceInfo trace_get
#define DisplayConfigSetDeviceInfo trace_set
#define VerifyVersionInfoA trace_version
#include "pinned-libdisplaydevice.inc"
#undef VerifyVersionInfoA
#undef DisplayConfigSetDeviceInfo
#undef DisplayConfigGetDeviceInfo
#undef DD_LOG

bool require_sandbox() {
    wchar_t username[256]{};
    DWORD username_size = DWORD(std::size(username));
    wchar_t module[32768]{};
    const auto module_size = ::GetModuleFileNameW(nullptr, module, DWORD(std::size(module)));
    constexpr auto expected = L"C:\\PiuLinkQA\\Input\\hdr-oracle\\piulink-hdr-oracle.exe";
    return ::GetUserNameW(username, &username_size) &&
           std::wcscmp(username, L"WDAGUtilityAccount") == 0 &&
           module_size > 0 && module_size < std::size(module) &&
           ::CompareStringOrdinal(module, -1, expected, -1, TRUE) == CSTR_EQUAL;
}

bool same_string(const wchar_t* first, const wchar_t* second) {
    return ::CompareStringOrdinal(first, -1, second, -1, TRUE) == CSTR_EQUAL;
}

struct Target {
    DISPLAYCONFIG_PATH_INFO path;
    std::wstring monitor;
};

std::optional<Target> active_target(const wchar_t* source_name) {
    constexpr auto flags = QDC_ONLY_ACTIVE_PATHS;
    for (int attempt = 0; attempt < 5; ++attempt) {
        UINT32 path_count = 0, mode_count = 0;
        auto result = ::GetDisplayConfigBufferSizes(flags, &path_count, &mode_count);
        trace("GetDisplayConfigBufferSizes", result);
        if (result != ERROR_SUCCESS) return std::nullopt;
        std::vector<DISPLAYCONFIG_PATH_INFO> paths(path_count);
        std::vector<DISPLAYCONFIG_MODE_INFO> modes(mode_count);
        result = ::QueryDisplayConfig(flags, &path_count, paths.data(), &mode_count, modes.data(), nullptr);
        trace("QueryDisplayConfig", result);
        if (result == ERROR_INSUFFICIENT_BUFFER) continue;
        if (result != ERROR_SUCCESS) return std::nullopt;

        std::optional<Target> selected;
        for (UINT32 i = 0; i < path_count; ++i) {
            const auto& path = paths[i];
            if ((path.flags & DISPLAYCONFIG_PATH_ACTIVE) == 0) continue;
            DISPLAYCONFIG_SOURCE_DEVICE_NAME source{};
            source.header = {DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, sizeof(source),
                             path.sourceInfo.adapterId, path.sourceInfo.id};
            if (trace_get(&source.header) != ERROR_SUCCESS) return std::nullopt;
            if (!same_string(source.viewGdiDeviceName, source_name)) continue;
            DISPLAYCONFIG_TARGET_DEVICE_NAME target{};
            target.header = {DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, sizeof(target),
                             path.targetInfo.adapterId, path.targetInfo.id};
            if (selected || trace_get(&target.header) != ERROR_SUCCESS || !target.monitorDevicePath[0]) {
                trace("UniqueActiveTargetAndMonitorPath", ERROR_INVALID_DATA);
                return std::nullopt;
            }
            selected = Target{path, target.monitorDevicePath};
        }
        trace("UniqueActiveTargetAndMonitorPath", selected ? ERROR_SUCCESS : ERROR_NOT_FOUND);
        return selected;
    }
    return std::nullopt;
}

bool same_id(LUID first, LUID second, UINT32 first_id, UINT32 second_id) {
    return first.HighPart == second.HighPart && first.LowPart == second.LowPart &&
           first_id == second_id;
}

std::optional<Target> refresh(const wchar_t* source_name, const Target& original) {
    auto current = active_target(source_name);
    if (!current) return std::nullopt;
    const auto& first = original.path;
    const auto& second = current->path;
    const bool same = same_id(first.sourceInfo.adapterId, second.sourceInfo.adapterId,
                              first.sourceInfo.id, second.sourceInfo.id) &&
                      same_id(first.targetInfo.adapterId, second.targetInfo.adapterId,
                              first.targetInfo.id, second.targetInfo.id) &&
                      same_string(original.monitor.c_str(), current->monitor.c_str());
    trace("SameSourceTargetAndMonitorPath", same ? ERROR_SUCCESS : ERROR_NOT_FOUND);
    return same ? current : std::nullopt;
}

std::optional<HdrState> read_state(const WinApiLayer& api, const Target& target) {
    const auto state = api.getHdrState(target.path);
    std::cout << "{\"phase\":\"" << phase << "\",\"state\":\""
              << (!state ? "unknown" : *state == HdrState::Enabled ? "HDR" : "SDR")
              << "\"}" << std::endl;
    return state;
}

bool check_access() {
    constexpr auto flags = SDC_VALIDATE | SDC_USE_DATABASE_CURRENT;
    const auto result = ::SetDisplayConfig(0, nullptr, 0, nullptr, flags);
    trace("SetDisplayConfig(SDC_VALIDATE|SDC_USE_DATABASE_CURRENT)", result);
    return result == ERROR_SUCCESS;
}

bool wait_for_state(const WinApiLayer& api, const wchar_t* source_name, const Target& original,
                    HdrState desired) {
    for (int attempt = 0; attempt < 12; ++attempt) {
        auto current = refresh(source_name, original);
        if (current && read_state(api, *current) == desired) return true;
        ::Sleep(125);
    }
    return false;
}

bool restore(WinApiLayer& api, const wchar_t* source_name, const Target& original,
             bool enable_reported_success) {
    phase = "restore-access";
    // Follow the pinned revert gate, but still record a live state if access fails.
    const bool access = check_access();
    phase = "restore-owned-state";
    // Allow an OS-accepted transition time to appear even after first verification failed.
    bool known_sdr = false;
    for (int attempt = 0; attempt < 12; ++attempt) {
        const auto current = refresh(source_name, original);
        const auto state = current ? read_state(api, *current) : std::nullopt;
        known_sdr = state == HdrState::Disabled;
        if (state == HdrState::Enabled) {
            if (!access) return false;
            phase = "write-SDR";
            const bool written = api.setHdrState(current->path, HdrState::Disabled);
            phase = "verify-SDR";
            const bool verified = wait_for_state(api, source_name, original, HdrState::Disabled);
            trace("RestoreWriteAndReadback", written && verified ? ERROR_SUCCESS : ERROR_GEN_FAILURE);
            return verified;
        }
        if (known_sdr && !enable_reported_success && attempt >= 3) return true;
        ::Sleep(125);
    }
    return known_sdr;
}

int wmain(int argc, wchar_t** argv) {
    if (!require_sandbox() || argc != 2) {
        trace("SandboxGuardOrSourceArgument", ERROR_ACCESS_DENIED);
        return 2;
    }
    phase = "apply-access";
    if (!check_access()) return 3;

    WinApiLayer api;
    phase = "baseline";
    const auto original = active_target(argv[1]);
    if (!original || read_state(api, *original) != HdrState::Disabled) return 4;
    phase = "precondition";
    const auto confirmed = refresh(argv[1], *original);
    if (!confirmed || read_state(api, *confirmed) != HdrState::Disabled) return 4;

    bool written = false;
    bool verified = false;
    try {
        phase = "write-HDR";
        written = api.setHdrState(confirmed->path, HdrState::Enabled);
        phase = "verify-HDR";
        verified = wait_for_state(api, argv[1], *original, HdrState::Enabled);
    } catch (...) {
        trace("ApplyException", ERROR_GEN_FAILURE);
    }
    bool restored = false;
    try {
        restored = restore(api, argv[1], *original, written);
    } catch (...) {
        trace("RestoreException", ERROR_GEN_FAILURE);
    }
    phase = "final";
    trace("KnownSameTargetSDR", restored ? ERROR_SUCCESS : ERROR_GEN_FAILURE);
    trace("ObservedHDRAndRestoredSDR", written && verified && restored ? ERROR_SUCCESS : ERROR_GEN_FAILURE);
    if (!restored) return 6;
    return written && verified ? 0 : 5;
}
