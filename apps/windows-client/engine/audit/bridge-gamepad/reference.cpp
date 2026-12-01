#include <cstdio>
#include <cstdlib>
#include <string>

// Exact virtual-gamepad parser added by 0001-integrated-qt-client.patch.
bool parseNamedValue(const std::string& line, const char* name, int& value) {
    std::string marker = std::string("\"") + name + "\":";
    auto valueAt = line.find(marker);
    if (valueAt == std::string::npos) return false;
    char* end = nullptr;
    const long parsed = std::strtol(line.c_str() + valueAt + marker.length(), &end, 10);
    if (end == line.c_str() + valueAt + marker.length()) return false;
    value = static_cast<int>(parsed);
    return true;
}

bool parseVirtualGamepad(const std::string& line, int& buttons, int& leftX, int& leftY,
                         int& rightX, int& rightY, int& leftTrigger, int& rightTrigger) {
    return line.find("\"command\":\"setVirtualGamepad\"") != std::string::npos &&
        parseNamedValue(line, "buttons", buttons) && parseNamedValue(line, "leftX", leftX) &&
        parseNamedValue(line, "leftY", leftY) && parseNamedValue(line, "rightX", rightX) &&
        parseNamedValue(line, "rightY", rightY) && parseNamedValue(line, "leftTrigger", leftTrigger) &&
        parseNamedValue(line, "rightTrigger", rightTrigger);
}

int main(int argc, char** argv) {
    if (argc != 2) return 2;
    int v[7] = {};
    const std::string line(argv[1]);
    const bool ok = parseVirtualGamepad(line, v[0], v[1], v[2], v[3], v[4], v[5], v[6]) &&
        v[0] >= 0 && v[0] <= 0x00FFFFFF && v[1] >= -32768 && v[1] <= 32767 &&
        v[2] >= -32768 && v[2] <= 32767 && v[3] >= -32768 && v[3] <= 32767 &&
        v[4] >= -32768 && v[4] <= 32767 && v[5] >= 0 && v[5] <= 255 &&
        v[6] >= 0 && v[6] <= 255;
    if (!ok) { std::puts("reject"); return 0; }
    std::printf("%d,%d,%d,%d,%d,%d,%d\n", v[0], v[1], v[2], v[3], v[4], v[5], v[6]);
    return 0;
}
