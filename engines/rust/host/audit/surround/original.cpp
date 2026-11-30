#include <algorithm>
#include <cstdint>
#include <iostream>
#include <sstream>
#include <string>
using namespace std::literals;
namespace platf {
#include "speakers.inc"
}
namespace audio {
#include "formats.inc"
#include "configs.inc"
}
int main(int argc, char **argv) {
    if (argc != 3) return 2;
    struct { std::string surround_params; } session{argv[1]};
    std::stringstream ss;
#include "describe.inc"
    std::string line;
    for (int i=0; i<=std::stoi(argv[2]); ++i)
        if (!std::getline(ss,line)) return 3;
    std::cout << line << '\n';
}
