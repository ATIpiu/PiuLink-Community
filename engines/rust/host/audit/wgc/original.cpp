#include <chrono>
#include <iostream>
#include <string_view>
#include <d3d11.h>
#include <dxgi1_2.h>

#define ____FIReference_1_boolean_INTERFACE_DEFINED__
#include <windows.graphics.capture.interop.h>
#include <winrt/windows.foundation.h>
#include <winrt/windows.foundation.metadata.h>
#include <winrt/windows.graphics.capture.h>
#include <winrt/windows.graphics.directx.direct3d11.h>

struct ignored_log {
  template<class T>
  ignored_log &operator<<(T &&) { return *this; }
};
#define BOOST_LOG(level) ignored_log{}
namespace util {
  struct hex {
    template<class T>
    explicit hex(T) {}
    std::string_view to_string_view() const { return {}; }
  };
}
namespace video {
  struct config_t { bool dynamicRange; };
}
namespace platf {
  using namespace std::literals;
  enum class capture_e { ok, reinit, timeout, interrupted, error };
  namespace dxgi {
    struct dxgi_t {
      IDXGIDevice *device = nullptr;
      ~dxgi_t() { if (device) device->Release(); }
      IDXGIDevice **operator&() { return &device; }
    };
    struct display_base_t {
      winrt::com_ptr<ID3D11Device> device;
      winrt::com_ptr<IDXGIOutput> output;
      DXGI_FORMAT capture_format;
    };
#include "original-class.inc"
  }
}

#include "original-wgc.inc"

int main(int argc, char **argv) {
  if (argc != 4) return 2;
  winrt::init_apartment(winrt::apartment_type::multi_threaded);
  using namespace std::literals;
  winrt::com_ptr<IDXGIFactory1> factory;
  winrt::check_hresult(CreateDXGIFactory1(IID_PPV_ARGS(factory.put())));
  winrt::com_ptr<IDXGIAdapter1> adapter;
  winrt::check_hresult(factory->EnumAdapters1(0, adapter.put()));
  platf::dxgi::display_base_t display;
  winrt::check_hresult(adapter->EnumOutputs(std::stoi(argv[1]), display.output.put()));
  winrt::check_hresult(D3D11CreateDevice(
    adapter.get(), D3D_DRIVER_TYPE_UNKNOWN, nullptr,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, nullptr, 0, D3D11_SDK_VERSION,
    display.device.put(), nullptr, nullptr));
  video::config_t mode {argv[2] == "hdr"sv};
  if (argv[3] == "invalid"sv || argv[3] == "recover"sv) {
    auto interop = winrt::get_activation_factory<winrt::GraphicsCaptureItem, IGraphicsCaptureItemInterop>();
    winrt::GraphicsCaptureItem absent {nullptr};
    HRESULT result = interop->CreateForMonitor(
      reinterpret_cast<HMONITOR>(-1), winrt::guid_of<winrt::IGraphicsCaptureItem>(),
      winrt::put_abi(absent));
    std::cout << (FAILED(result) ? "rejected" : "accepted") << '\n';
    if (SUCCEEDED(result)) return 5;
    if (argv[3] == "invalid"sv) return 0;
  }
  platf::dxgi::wgc_capture_t capture;
  if (capture.init(&display, mode)) return 3;
  if (argv[3] == "cursor"sv) {
    for (bool visible : {false, false, true}) {
      if (capture.set_cursor_visible(visible)) return 6;
      std::cout << "cursor=" << capture.cursor_visible() << '\n';
    }
  }
  winrt::com_ptr<ID3D11Texture2D> texture;
  uint64_t out_time;
  if (capture.next_frame(2000ms, texture.put(), out_time) != platf::capture_e::ok) return 4;
  D3D11_TEXTURE2D_DESC desc {};
  texture->GetDesc(&desc);
  std::cout << desc.Width << 'x' << desc.Height << " format=" << desc.Format << '\n';
}
