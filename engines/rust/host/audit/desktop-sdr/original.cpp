// The original Sunshine VS/PS and color coefficient implementation execute
// on the same hardware as the Rust candidate. This harness only binds D3D11
// resources and copies the two render-target planes to tightly packed NV12.
#include "video.h"
#include "video_colorspace.h"
#include <algorithm>
#include <array>
#include <cstdint>
#include <cstdlib>
#include <d3d11.h>
#include <d3dcompiler.h>
#include <fcntl.h>
#include <filesystem>
#include <fstream>
#include <io.h>
#include <iomanip>
#include <iostream>
#include <iterator>
#include <stdexcept>
#include <string>
#include <vector>
#include <windows.h>
#include <wrl/client.h>

using Microsoft::WRL::ComPtr;
void check(HRESULT hr) {
  if (FAILED(hr))
    throw std::runtime_error("D3D11 failure " + std::to_string(hr));
}
ComPtr<ID3DBlob> shader(const std::string &name, bool vertex) {
  wchar_t exe[32768];
  GetModuleFileNameW(nullptr, exe, 32768);
  std::ifstream file(std::filesystem::path(exe).parent_path() / "shaders" /
                     (name + ".hlsl"));
  std::string text((std::istreambuf_iterator<char>(file)), {});
  ComPtr<ID3DBlob> blob, errors;
  HRESULT hr =
      D3DCompile(text.data(), text.size(), name.c_str(), nullptr, nullptr,
                 vertex ? "main_vs" : "main_ps", vertex ? "vs_5_0" : "ps_5_0",
                 D3DCOMPILE_ENABLE_STRICTNESS, 0, &blob, &errors);
  if (errors)
    std::cerr << static_cast<const char *>(errors->GetBufferPointer());
  check(hr);
  return blob;
}
int main(int argc, char **argv) try {
  _setmode(_fileno(stdout), _O_BINARY);
  const std::string kind = argc == 10 ? argv[9] : "";
  const bool hdr = kind == "pq" || kind == "pq444";
  const bool yuv444 = kind == "444" || kind == "444-10" || kind == "pq444";
  const bool ten_bit = hdr || kind == "444-10";
  if (argc != 9 && !hdr && !yuv444)
    return 2;
  UINT sw = std::stoul(argv[2]), sh = std::stoul(argv[3]),
       w = std::stoul(argv[4]), h = std::stoul(argv[5]);
  int rotation = std::stoi(argv[8]);
  video::config_t config{};
  config.encoderCscMode = std::stoi(argv[6]);
  config.dynamicRange = ten_bit;
  auto c = video::colorspace_from_client_config(config, hdr);
  const auto &colors = *video::color_vectors_from_colorspace(c, !yuv444);
  std::ifstream file(argv[1], std::ios::binary);
  std::vector<char> input((std::istreambuf_iterator<char>(file)), {});
  if (input.size() != size_t(sw) * sh * 8)
    return 2;
  ComPtr<ID3D11Device> dev;
  ComPtr<ID3D11DeviceContext> ctx;
  check(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, 0,
                          nullptr, 0, D3D11_SDK_VERSION, &dev, nullptr, &ctx));
  auto texture = [&](UINT width, UINT height, DXGI_FORMAT format, UINT bind,
                     const D3D11_SUBRESOURCE_DATA *init = nullptr) {
    D3D11_TEXTURE2D_DESC d{};
    d.Width = width;
    d.Height = height;
    d.MipLevels = d.ArraySize = d.SampleDesc.Count = 1;
    d.Format = format;
    d.Usage = bind ? D3D11_USAGE_DEFAULT : D3D11_USAGE_STAGING;
    d.BindFlags = bind;
    d.CPUAccessFlags = bind ? 0 : D3D11_CPU_ACCESS_READ;
    ComPtr<ID3D11Texture2D> t;
    check(dev->CreateTexture2D(&d, init, &t));
    return t;
  };
  auto constant = [&](const void *data, UINT size) {
    D3D11_BUFFER_DESC d{};
    d.ByteWidth = size;
    d.Usage = D3D11_USAGE_IMMUTABLE;
    d.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    D3D11_SUBRESOURCE_DATA init{data};
    ComPtr<ID3D11Buffer> b;
    check(dev->CreateBuffer(&d, &init, &b));
    return b;
  };
  D3D11_SUBRESOURCE_DATA initial{input.data(), sw * 8, 0};
  auto src = texture(sw, sh, DXGI_FORMAT_R16G16B16A16_FLOAT,
                     D3D11_BIND_SHADER_RESOURCE, &initial);
  ComPtr<ID3D11ShaderResourceView> view;
  check(dev->CreateShaderResourceView(src.Get(), nullptr, &view));
  D3D11_SAMPLER_DESC sd{};
  sd.Filter = D3D11_FILTER_MIN_MAG_MIP_LINEAR;
  sd.AddressU = sd.AddressV = D3D11_TEXTURE_ADDRESS_CLAMP;
  sd.AddressW = D3D11_TEXTURE_ADDRESS_WRAP;
  sd.ComparisonFunc = D3D11_COMPARISON_NEVER;
  sd.MaxLOD = D3D11_FLOAT32_MAX;
  ComPtr<ID3D11SamplerState> sampler;
  check(dev->CreateSamplerState(&sd, &sampler));
  ctx->PSSetSamplers(0, 1, sampler.GetAddressOf());
  ctx->PSSetShaderResources(0, 1, view.GetAddressOf());
  ctx->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
  const UINT ow = rotation % 2 ? sh : sw, oh = rotation % 2 ? sw : sh;
  float k = std::min(float(w) / ow, float(h) / oh), fw = ow * k, fh = oh * k;
  float offset[]{1 / fw, 1 / fh, 0, 0}, white[]{std::stof(argv[7]), 0, 0, 0};
  int angle[]{rotation, 0, 0, 0};
  auto offsets = constant(offset, 16), steps = constant(angle, 16),
       matrix = constant(&colors, sizeof colors), level = constant(white, 16);
  ctx->VSSetConstantBuffers(0, 1, offsets.GetAddressOf());
  ctx->VSSetConstantBuffers(1, 1, steps.GetAddressOf());
  ctx->PSSetConstantBuffers(0, 1, matrix.GetAddressOf());
  ctx->PSSetConstantBuffers(2, 1, level.GetAddressOf());
  std::vector<unsigned char> pixels;
  if (yuv444) {
    auto v = shader(ten_bit ? "convert_yuv444_planar_vs" : "convert_yuv444_packed_vs", true);
    const std::string prefix = ten_bit ? "convert_yuv444_planar" : "convert_yuv444_packed_ayuv";
    auto p = shader(prefix + (hdr ? "_ps_perceptual_quantizer" : "_ps_linear"), false);
    ComPtr<ID3D11VertexShader> vs;
    ComPtr<ID3D11PixelShader> ps;
    check(dev->CreateVertexShader(v->GetBufferPointer(), v->GetBufferSize(), nullptr, &vs));
    check(dev->CreatePixelShader(p->GetBufferPointer(), p->GetBufferSize(), nullptr, &ps));
    ctx->VSSetShader(vs.Get(), nullptr, 0);
    ctx->VSSetConstantBuffers(3, 1, matrix.GetAddressOf());
    ctx->PSSetShader(ps.Get(), nullptr, 0);
    const UINT planes = ten_bit ? 3 : 1;
    const auto fmt = ten_bit ? DXGI_FORMAT_R16_UINT : DXGI_FORMAT_R8G8B8A8_UINT;
    auto target = texture(w, h * planes, fmt, D3D11_BIND_RENDER_TARGET);
    auto readback = texture(w, h * planes, fmt, 0);
    ComPtr<ID3D11RenderTargetView> rtv;
    check(dev->CreateRenderTargetView(target.Get(), nullptr, &rtv));
    ctx->OMSetRenderTargets(1, rtv.GetAddressOf(), nullptr);
    std::array<uint16_t, 4> zero{};
    D3D11_SUBRESOURCE_DATA initial_black{zero.data(), 8, 0};
    auto black = texture(1, 1, DXGI_FORMAT_R16G16B16A16_FLOAT,
                         D3D11_BIND_SHADER_RESOURCE, &initial_black);
    ComPtr<ID3D11ShaderResourceView> black_view;
    check(dev->CreateShaderResourceView(black.Get(), nullptr, &black_view));
    std::array<D3D11_VIEWPORT, 3> full{}, fitted{};
    for (UINT i = 0; i < planes; ++i) {
      full[i] = {0, float(i*h), float(w), float(h), 0, 1};
      fitted[i] = {(w-fw)/2, i*h+(h-fh)/2, fw, fh, 0, 1};
    }
    ctx->PSSetShaderResources(0, 1, black_view.GetAddressOf());
    ctx->RSSetViewports(planes, full.data());
    ctx->Draw(planes * 3, 0);
    ctx->PSSetShaderResources(0, 1, view.GetAddressOf());
    ctx->RSSetViewports(planes, fitted.data());
    ctx->Draw(planes * 3, 0);
    ctx->CopyResource(readback.Get(), target.Get());
    D3D11_MAPPED_SUBRESOURCE mapped{};
    check(ctx->Map(readback.Get(), 0, D3D11_MAP_READ, 0, &mapped));
    for (UINT y = 0; y < h * planes; ++y) {
      const auto row = static_cast<unsigned char *>(mapped.pData) + y * mapped.RowPitch;
      if (ten_bit) {
        // NVENC reads the high ten bits. Full-range legacy pixels can
        // saturate the original R16 target to 0xffff.
        for (UINT x = 0; x < w; ++x) {
          pixels.push_back(row[x * 2] & 0xc0);
          pixels.push_back(row[x * 2 + 1]);
        }
      } else {
        pixels.insert(pixels.end(), row, row + w * 4);
      }
    }
    ctx->Unmap(readback.Get(), 0);
  }
  for (int plane = 0; !yuv444 && plane < 2; ++plane) {
    const UINT div = plane ? 2 : 1;
    std::string prefix =
        plane ? (ow > w || oh > h ? "convert_yuv420_packed_uv_type0s"
                                  : "convert_yuv420_packed_uv_type0")
              : "convert_yuv420_planar_y";
    auto v = shader(prefix + "_vs", true),
         p = shader(prefix + (hdr ? "_ps_perceptual_quantizer" : "_ps_linear"), false);
    ComPtr<ID3D11VertexShader> vs;
    ComPtr<ID3D11PixelShader> ps;
    check(dev->CreateVertexShader(v->GetBufferPointer(), v->GetBufferSize(),
                                  nullptr, &vs));
    check(dev->CreatePixelShader(p->GetBufferPointer(), p->GetBufferSize(),
                                 nullptr, &ps));
    ctx->VSSetShader(vs.Get(), nullptr, 0);
    ctx->PSSetShader(ps.Get(), nullptr, 0);
    auto format = hdr ? (plane ? DXGI_FORMAT_R16G16_UNORM : DXGI_FORMAT_R16_UNORM)
                      : (plane ? DXGI_FORMAT_R8G8_UNORM : DXGI_FORMAT_R8_UNORM);
    auto target = texture(w / div, h / div, format, D3D11_BIND_RENDER_TARGET),
         readback = texture(w / div, h / div, format, 0);
    ComPtr<ID3D11RenderTargetView> rtv;
    check(dev->CreateRenderTargetView(target.Get(), nullptr, &rtv));
    float neutral = hdr ? 512.f / 1023 : 128.f / 255;
    float pedestal = hdr ? 64.f / 1023 : 16.f / 255;
    float black[]{plane ? neutral : (c.full_range ? 0.f : pedestal), neutral, 0, 0};
    ctx->ClearRenderTargetView(rtv.Get(), black);
    ctx->OMSetRenderTargets(1, rtv.GetAddressOf(), nullptr);
    D3D11_VIEWPORT viewport{
        (w - fw) / (2 * div), (h - fh) / (2 * div), fw / div, fh / div, 0, 1};
    ctx->RSSetViewports(1, &viewport);
    ctx->Draw(3, 0);
    ctx->CopyResource(readback.Get(), target.Get());
    D3D11_MAPPED_SUBRESOURCE mapped{};
    check(ctx->Map(readback.Get(), 0, D3D11_MAP_READ, 0, &mapped));
    for (UINT y = 0; y < h / div; y++) {
      auto row =
          static_cast<unsigned char *>(mapped.pData) + y * mapped.RowPitch;
      if (hdr) {
        // Compare the ten significant bits of the original UNORM plane.
        for (UINT x = 0; x < w; ++x) {
          pixels.push_back(row[x * 2] & 0xc0);
          pixels.push_back(row[x * 2 + 1]);
        }
      } else {
        pixels.insert(pixels.end(), row, row + w);
      }
    }
    ctx->Unmap(readback.Get(), 0);
  }
  if (auto path = std::getenv("PIULINK_REPLAY_PIXELS"))
    std::ofstream(path, std::ios::binary)
        .write(reinterpret_cast<char *>(pixels.data()), pixels.size());
  uint64_t hash = 0xcbf29ce484222325ULL;
  for (auto b : pixels)
    hash = (hash ^ b) * 0x100000001b3ULL;
  std::cout << std::hex << std::setw(16) << std::setfill('0') << hash << "\n";
  return 0;
} catch (const std::exception &e) {
  std::cerr << e.what() << "\n";
  return 1;
}
