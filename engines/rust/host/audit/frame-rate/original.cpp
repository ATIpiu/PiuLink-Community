#include <cstdint>
#include <iostream>
#include <string>
extern "C" {
#include <libavutil/rational.h>
}
#include "frame_rate.inc"

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    const auto fps = std::stoi(argv[1]);
    const auto refresh = std::stoi(argv[2]);
    const AVRational r = refresh ? framerateX100_to_rational(refresh) : AVRational{fps, 1};
    std::cout << r.num << '/' << r.den << '\n';
}
