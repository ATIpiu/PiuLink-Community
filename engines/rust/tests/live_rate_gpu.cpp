#include "src/nvenc/nvenc_d3d11_native.h"
#include <wrl/client.h>
#include <array>
#include <fstream>
#include <iostream>
#include <stdexcept>

using Microsoft::WRL::ComPtr;
static constexpr int width = 1280, height = 720, fps = 30;

static void require(bool ok, const char *message) {
  if (!ok) throw std::runtime_error(message);
}

static void start(nvenc::nvenc_d3d11_native &encoder, int codec, bool pad) {
  video::config_t client {};
  client.width = width;
  client.height = height;
  client.framerate = fps;
  client.videoFormat = codec;
  client.slicesPerFrame = 1;
  client.bitrate = 12000;
  nvenc::nvenc_config config {};
  config.insert_filler_data = pad;
  nvenc::nvenc_colorspace_t color {NV_ENC_VUI_COLOR_PRIMARIES_BT709,
    NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709, NV_ENC_VUI_MATRIX_COEFFS_BT709, false};
  require(encoder.create_encoder(config, client, color, NV_ENC_BUFFER_FORMAT_NV12), "create encoder");
}

struct Pattern {
  std::vector<uint8_t> pixels = std::vector<uint8_t>(width * height * 3 / 2, 128);
  uint32_t random = 101;
  void upload(ID3D11DeviceContext *ctx, ID3D11Texture2D *texture, int frame, bool noisy) {
    if (noisy) {
      for (int i = 0; i < width * height; ++i) {
        random = 1664525 * random + 1013904223;
        pixels[i] = uint8_t(16 + (random >> 24) * 219 / 255);
      }
    }
    // A changing marker survives compression and identifies every decoded frame.
    for (int y = 0; y < 96; ++y) std::fill_n(&pixels[y * width], 96, 48 + (frame % 8) * 20);
    ctx->UpdateSubresource(texture, 0, nullptr, pixels.data(), width, 0);
  }
};

static void live_stream(ID3D11Device *device, ID3D11DeviceContext *ctx, int codec, const char *file) {
  nvenc::nvenc_d3d11_native encoder(device);
  start(encoder, codec, true);
  ID3D11Texture2D *texture = encoder.get_input_texture();
  Pattern pattern;
  std::ofstream stream(file, std::ios::binary);
  std::array<uint64_t, 3> bytes {};
  for (int i = 0; i < 90; ++i) {
    if (i == 30 || i == 60) require(encoder.reconfigure_bitrate(i == 30 ? 3000 : 12000), "live reconfigure");
    require(encoder.get_input_texture() == texture, "input texture changed");
    pattern.upload(ctx, texture, i, true);
    auto frame = encoder.encode_frame(i, i == 0);
    require(!frame.data.empty() && frame.frame_index == unsigned(i), "frame continuity");
    if (i % 30 == 0) require(frame.idr, "missing random access point after reconfiguration");
    bytes[i / 30] += frame.data.size();
    stream.write(reinterpret_cast<const char *>(frame.data.data()), frame.data.size());
  }
  stream.close();
  require(bool(stream), "save rate stream");
  for (auto size : bytes) std::cout << (size * 8 / 1000) << " ";
  std::cout << "kbps measured in " << file << std::endl;
  require(bytes[0] > 2 * bytes[1] && bytes[2] > 2 * bytes[1], "encoded bytes did not follow requested rates");
}

// Substitute one SDK call in the test encoder only. The real driver receives
// an unsupported parameter version and its return value reaches the application.
struct DriverAccess : nvenc::nvenc_base {
  static auto table() { return &DriverAccess::nvenc; }
};
static PNVENCRECONFIGUREENCODER original;
static NVENCSTATUS rejection;
static NVENCSTATUS NVENCAPI reject_version(void *encoder, NV_ENC_RECONFIGURE_PARAMS *params) {
  auto invalid = *params;
  invalid.version = 0;
  rejection = original(encoder, &invalid);
  return rejection;
}

static void failed_restore(ID3D11Device *device, ID3D11DeviceContext *ctx) {
  nvenc::nvenc_d3d11_native encoder(device);
  start(encoder, 1, false);
  require(encoder.set_content_adaptive_rate(true), "enable adaptive");
  require(encoder.take_content_adaptive_bitrate_update() == 12000, "initial ceiling");
  Pattern pattern;
  std::ofstream stream("adaptive.hevc", std::ios::binary);
  int index = 0;
  auto write_frame = [&](bool noisy) {
    pattern.upload(ctx, encoder.get_input_texture(), index, noisy);
    auto frame = encoder.encode_frame(index, index == 0);
    require(!frame.data.empty() && frame.frame_index == unsigned(index), "adaptive frame continuity");
    stream.write(reinterpret_cast<const char *>(frame.data.data()), frame.data.size());
    ++index;
  };
  auto until_change = [&](bool noise) -> uint32_t {
    for (int attempt = 0; attempt < 450; ++attempt) {
      write_frame(noise);
      if (auto rate = encoder.take_content_adaptive_bitrate_update()) return *rate;
    }
    return 0;
  };
  auto reduced = until_change(false);
  require(reduced == 7200, "quiet stream did not reduce to 7200 kbps");
  auto &call = (encoder.*DriverAccess::table())->nvEncReconfigureEncoder;
  original = call;
  call = reject_version;
  bool accepted = encoder.set_content_adaptive_rate(false);
  call = original;
  std::cout << "Restore rejection from NVENC: " << rejection << std::endl;
  require(!accepted && rejection != NV_ENC_SUCCESS, "expected driver rejection");
  require(!encoder.take_content_adaptive_bitrate_update(), "published a rejected update");
  require(until_change(true) == 12000, "adaptive mode stopped after rejected restore");
  require(encoder.set_content_adaptive_rate(false), "retry disable");
  require(encoder.take_content_adaptive_bitrate_update() == 12000, "final ceiling");
  write_frame(true);
  stream.close();
  require(bool(stream), "save adaptive stream");
  std::ofstream count("adaptive-count.txt");
  count << index;
  count.close();
  require(bool(count), "save adaptive frame count");
  std::cout << "Adaptive mode recovered from " << reduced << " to 12000 kbps at frame " << index << std::endl;
}

int main() {
  try {
    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> ctx;
    require(SUCCEEDED(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, 0, nullptr, 0,
        D3D11_SDK_VERSION, &device, nullptr, &ctx)), "D3D11 unavailable");
    live_stream(device.Get(), ctx.Get(), 0, "rate.h264");
    live_stream(device.Get(), ctx.Get(), 1, "rate.hevc");
    live_stream(device.Get(), ctx.Get(), 2, "rate.obu");
    failed_restore(device.Get(), ctx.Get());
  } catch (const std::exception &e) {
    std::cerr << e.what() << std::endl;
    return 1;
  }
}
