// Driver compiled against the original video_colorspace.cpp and FFmpeg headers.
#include "video_colorspace.h"
#include "video.h"
#include <array>
#include <bit>
#include <cstdint>
#include <cstdlib>
#include <iostream>

int main(int argc, char **argv) {
  if (argc != 4) return 2;
  video::config_t config{};
  config.encoderCscMode = std::atoi(argv[1]);
  config.dynamicRange = std::atoi(argv[2]);
  const auto c = video::colorspace_from_client_config(config, std::atoi(argv[3]) != 0);
  const auto av = video::avcodec_colorspace_from_sunshine_colorspace(c);
  std::cout << static_cast<int>(c.colorspace) << ' ' << c.full_range << ' ' << c.bit_depth
            << ' ' << video::colorspace_is_hdr(c) << ' ' << av.primaries << ' ' << av.transfer_function
            << ' ' << av.matrix << ' ' << av.range << ' ' << av.software_format << '\n';
  for (bool unorm : {false, true}) {
    const auto &v = *video::color_vectors_from_colorspace(c, unorm);
    for (auto value : std::bit_cast<std::array<float, 16>>(v))
      std::cout << std::bit_cast<std::uint32_t>(value) << ' ';
    std::cout << '\n';
  }
}
