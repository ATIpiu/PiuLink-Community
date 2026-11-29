#include "src/nvenc/nvenc_d3d11_on_cuda.h"
#include "src/nvenc/nvenc_d3d11_native.h"

#include <d3d11.h>
#include <wrl/client.h>
#include <algorithm>
#include <fstream>
#include <iostream>
#include <stdexcept>

using Microsoft::WRL::ComPtr;

static void require(bool ok, const char *message) {
  if (!ok) throw std::runtime_error(message);
}

static void encode(nvenc::nvenc_d3d11_on_cuda &encoder, ID3D11DeviceContext *context,
                   int width, int height, const char *file) {
  video::config_t config {};
  config.width = width;
  config.height = height;
  config.framerate = 60;
  config.videoFormat = 1;
  config.dynamicRange = 1;
  config.chromaSamplingType = 1;
  config.slicesPerFrame = 1;
  config.bitrate = 20000;
  nvenc::nvenc_colorspace_t color {NV_ENC_VUI_COLOR_PRIMARIES_BT709,
    NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709, NV_ENC_VUI_MATRIX_COEFFS_BT709, true};
  require(encoder.create_encoder({}, config, color, NV_ENC_BUFFER_FORMAT_YUV444_10BIT),
          "HEVC 4:4:4 10-bit session failed");
  auto *texture = encoder.get_input_texture();
  require(texture != nullptr, "missing D3D11 input texture");
  D3D11_TEXTURE2D_DESC desc {};
  texture->GetDesc(&desc);
  require(desc.Width == unsigned(width) && desc.Height == unsigned(3 * height) &&
          desc.Format == DXGI_FORMAT_R16_UINT, "incorrect plane geometry");
  std::ofstream stream(file, std::ios::binary);
  std::vector<uint16_t> planes(width * height * 3);
  for (int frame = 0; frame < 6; ++frame) {
    for (int p = 0; p < 3; ++p) {
      for (int y = 0; y < height; ++y) {
        for (int x = 0; x < width; ++x) {
          unsigned sample = 101 + 201 * p + 33 * frame + 80 * (x >= width / 2) + 35 * (y >= height / 2);
          planes[(p * height + y) * width + x] = uint16_t(sample << 6);
        }
      }
    }
    context->UpdateSubresource(texture, 0, nullptr, planes.data(), width * 2, 0);
    const auto result = encoder.encode_frame(frame, frame == 0);
    require(!result.data.empty() && result.frame_index == unsigned(frame), "lost or stale frame");
    if (frame == 0) require(result.idr, "missing initial IDR");
    stream.write(reinterpret_cast<const char *>(result.data.data()), result.data.size());
  }
  stream.close();
  require(bool(stream), "could not save HEVC stream");
}

static void encode_native(nvenc::nvenc_d3d11_native &encoder, ID3D11DeviceContext *context,
                          int width, int height, bool ten_bit, const char *file) {
  video::config_t config {};
  config.width = width;
  config.height = height;
  config.framerate = 60;
  config.videoFormat = ten_bit ? 1 : 0;
  config.dynamicRange = ten_bit;
  config.slicesPerFrame = 1;
  config.bitrate = 20000;
  nvenc::nvenc_colorspace_t color {NV_ENC_VUI_COLOR_PRIMARIES_BT709,
    NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709, NV_ENC_VUI_MATRIX_COEFFS_BT709, false};
  require(encoder.create_encoder({}, config, color, ten_bit ? NV_ENC_BUFFER_FORMAT_YUV420_10BIT :
                                                              NV_ENC_BUFFER_FORMAT_NV12), "native session failed");
  auto *texture = encoder.get_input_texture();
  require(texture != nullptr, "missing native surface");
  D3D11_TEXTURE2D_DESC desc {};
  texture->GetDesc(&desc);
  require(desc.Width == unsigned(width) && desc.Height == unsigned(height) &&
          desc.Format == (ten_bit ? DXGI_FORMAT_P010 : DXGI_FORMAT_NV12), "stale native surface");
  std::ofstream stream(file, std::ios::binary);
  // Y, then interleaved U/V. P010 uses the most significant ten bits of each word.
  const size_t pixels = size_t(width) * height;
  std::vector<uint8_t> bytes(pixels * 3 / 2);
  std::vector<uint16_t> words(ten_bit ? bytes.size() : 0);
  for (unsigned f = 0; f < 6; ++f) {
    std::fill_n(bytes.begin(), pixels, 44 + f * 13);
    for (size_t i = pixels; i < bytes.size(); i += 2) {
      bytes[i] = uint8_t(88 + f * 5);
      bytes[i+1] = uint8_t(178 - f * 7);
    }
    if (ten_bit) {
      std::transform(bytes.begin(), bytes.end(), words.begin(), [](uint8_t x) {return uint16_t((x * 4 + 1) << 6);});
      context->UpdateSubresource(texture, 0, nullptr, words.data(), width * 2, 0);
    } else {
      context->UpdateSubresource(texture, 0, nullptr, bytes.data(), width, 0);
    }
    const auto result = encoder.encode_frame(f, f == 0);
    require(!result.data.empty() && result.frame_index == f && (f || result.idr), "invalid native frame");
    stream.write(reinterpret_cast<const char *>(result.data.data()), result.data.size());
  }
  stream.close();
  require(bool(stream), "could not save native stream");
}

int main() {
  try {
    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> context;
    require(SUCCEEDED(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, 0,
        nullptr, 0, D3D11_SDK_VERSION, &device, nullptr, &context)), "D3D11 hardware unavailable");
    // Exercise lazy setup and resize on the same encoder, then tear it down
    // and recreate all driver resources on a second encoder.
    {
      nvenc::nvenc_d3d11_on_cuda encoder(device.Get());
      encode(encoder, context.Get(), 640, 360, "first.hevc");
      encode(encoder, context.Get(), 854, 480, "resized.hevc");
      encode(encoder, context.Get(), 3840, 2160, "uhd.hevc");
      encode(encoder, context.Get(), 640, 360, "restored.hevc");
    }
    nvenc::nvenc_d3d11_on_cuda fresh(device.Get());
    encode(fresh, context.Get(), 854, 480, "fresh.hevc");
    nvenc::nvenc_d3d11_native native(device.Get());
    encode_native(native, context.Get(), 640, 360, false, "first.h264");
    encode_native(native, context.Get(), 854, 480, false, "resized.h264");
    encode_native(native, context.Get(), 854, 480, true, "p010.hevc");
    encode_native(native, context.Get(), 640, 360, false, "restored.h264");
    return 0;
  } catch (const std::exception &error) {
    std::cerr << error.what() << '\n';
    return 1;
  }
}
