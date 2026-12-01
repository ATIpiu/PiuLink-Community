#include <windows.h>
#include <wingdi.h>
#include <iostream>
#include <optional>
#include <sstream>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>

using ActiveTopology = std::vector<std::vector<std::string>>;
struct QuietLog {
    template <typename T> const QuietLog& operator<<(const T&) const { return *this; }
};
#define DD_LOG(...) QuietLog{}

struct ValidatedDeviceInfo {
    std::string m_device_path;
    std::string m_device_id;
};
enum class ValidatedPathType { Any, Active };
struct PathSourceIndexData {
    std::unordered_map<UINT32, std::size_t> m_source_id_to_path_index;
    LUID m_adapter_id;
    std::optional<UINT32> m_active_source_id;
};
using PathSourceIndexDataMap = std::unordered_map<std::string, PathSourceIndexData>;
struct WinApiLayerInterface {
    std::vector<std::vector<std::string>> rows;
    std::string getMonitorDevicePath(const DISPLAYCONFIG_PATH_INFO& path) const {
        return rows.at(path.targetInfo.id).at(1);
    }
    std::string getDeviceId(const DISPLAYCONFIG_PATH_INFO& path) const {
        return rows.at(path.targetInfo.id).at(0);
    }
    std::string getDisplayName(const DISPLAYCONFIG_PATH_INFO&) const { return "DISPLAY"; }
};

#include "path-adapter.inc"
namespace win_utils {
#include "path-selection.inc"
}

std::vector<std::string> split(const std::string& value, char separator) {
    std::istringstream input{value};
    std::vector<std::string> output;
    std::string part;
    while (std::getline(input, part, separator)) output.push_back(part);
    return output;
}

int main(int argc, char** argv) {
    if (argc != 3) return 1;
    WinApiLayerInterface data;
    std::vector<DISPLAYCONFIG_PATH_INFO> raw;
    for (const auto& row : split(argv[2], ';')) {
        const auto fields = split(row, ',');
        DISPLAYCONFIG_PATH_INFO path{};
        path.sourceInfo.adapterId.HighPart = std::stol(fields.at(2));
        path.sourceInfo.adapterId.LowPart = std::stoul(fields.at(3));
        path.sourceInfo.id = std::stoul(fields.at(4));
        path.sourceInfo.modeInfoIdx = 0x12345678;
        path.targetInfo.modeInfoIdx = 0xabcdef01;
        path.targetInfo.id = static_cast<UINT32>(data.rows.size());
        path.targetInfo.targetAvailable = fields.at(6) == "1";
        path.flags = fields.at(5) == "1" ? DISPLAYCONFIG_PATH_ACTIVE : 0;
        raw.push_back(path);
        data.rows.push_back(fields);
    }
    ActiveTopology groups;
    for (const auto& group : split(argv[1], '/')) groups.push_back(split(group, ','));
    const auto collected = win_utils::collectSourceDataForMatchingPaths(data, raw);
    const auto selected = win_utils::makePathsForNewTopology(groups, collected, raw);
    if (selected.empty()) {
        std::cout << "rejected\n";
    } else {
        std::cout << "selected";
        for (const auto& path : selected) {
            std::cout << ' ' << path.targetInfo.id << ':' << path.sourceInfo.modeInfoIdx
                      << ':' << path.targetInfo.modeInfoIdx << ':' << win_utils::isActive(path);
        }
        std::cout << '\n';
    }
}
