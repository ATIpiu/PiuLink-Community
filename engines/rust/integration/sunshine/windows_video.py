"""Replace Windows DXGI duplication and native NVENC resource setup in the source overlay."""
from pathlib import Path
import shutil


def integrate(src: Path):
    base = src / "platform/windows/display_base.cpp"
    code = base.read_text()
    begin = code.index("    HRESULT status;", code.index("int duplication_t::init("))
    end = code.index("    DXGI_OUTDUPL_DESC dup_desc;", begin)
    base.write_text(code[:begin] + """    display->capture_format = DXGI_FORMAT_UNKNOWN;
    const auto formats = display->get_supported_capture_formats();
    void *handle = nullptr;
    const HRESULT status = pl_dxgi_duplicate(display->output.get(), display->device.get(),
        formats.data(), static_cast<uint32_t>(formats.size()), [] { syncThreadDesktop(); }, &handle);
    if (FAILED(status)) {
      BOOST_LOG(warning) << "Rust DXGI duplication failed: " << util::hex(status).to_string_view();
      return -1;
    }
    dup.reset(static_cast<IDXGIOutputDuplication *>(handle));
    BOOST_LOG(info) << "Rust DXGI duplication opened";

""" + code[end:])
    here = Path(__file__).resolve().parent
    target = src / "nvenc"
    header = target / "nvenc_d3d11_on_cuda.h"
    code = header.read_text()
    begin = code.index("    bool cuda_succeeded(")
    end = code.index("\n  };", begin)
    code = code[:begin] + """    const ID3D11DevicePtr d3d_device;
    PlCudaInterop *interop = nullptr;
    ID3D11Texture2D *input_texture = nullptr;
""" + code[end:]
    code = code.replace("  // lib includes\n  #include <ffnvcodec/dynlink_cuda.h>\n\n", "")
    header.write_text(code.replace('#include "nvenc_d3d11.h"',
                                   '#include "nvenc_d3d11.h"\n  #include "cuda_interop.h"'))
    shutil.copyfile(here / "nv_input.h", target / "nv_input.h")
    shutil.copyfile(here / "cuda_interop.h", target / "cuda_interop.h")
    shutil.copyfile(here / "cuda_encoder.inc", target / "nvenc_d3d11_on_cuda.cpp")

    unit = src / "nvenc/nvenc_d3d11_native.cpp"
    code = unit.read_text().replace('#include "nvenc_utils.h"', '#include "nvenc_utils.h"\n  #include "nv_input.h"')
    begin = code.index("    if (!d3d_input_texture)")
    end = code.index("    return true;", begin) + len("    return true;")
    unit.write_text(code[:begin] + """    if (registered_input_buffer) return true;
    const PlNvSession session {encoder, nvenc->nvEncRegisterResource};
    ID3D11Texture2D *texture = nullptr;
    const auto status = pl_nv_bind_d3d11(&session, d3d_device.GetInterfacePtr(), d3d_input_texture.GetInterfacePtr(),
        encoder_params.width, encoder_params.height, dxgi_format_from_nvenc_format(encoder_params.buffer_format),
        encoder_params.buffer_format, &texture, &registered_input_buffer);
    if (status) {
      BOOST_LOG(error) << "NvEnc: D3D11 input registration failed: " << status;
      return false;
    }
    d3d_input_texture.Attach(texture);
    return true;""" + code[end:])
    unit = src / "nvenc/nvenc_base.cpp"
    code = unit.read_text().replace("namespace nvenc {", """extern "C" int pl_nv_supports_codec(void *, const GUID *, PNVENCGETENCODEGUIDCOUNT, PNVENCGETENCODEGUIDS, bool *);

namespace nvenc {""", 1)
    begin = code.index("    uint32_t encode_guid_count = 0;")
    end = code.index("    NV_ENC_INITIALIZE_PARAMS init_params", begin)
    code = code[:begin] + code[end:]
    begin = code.index("      auto search_predicate")
    end = code.index("        BOOST_LOG(error)", begin)
    unit.write_text(code[:begin] + """      bool supported = false;
      const auto status = static_cast<NVENCSTATUS>(pl_nv_supports_codec(encoder, &init_params.encodeGUID,
          nvenc->nvEncGetEncodeGUIDCount, nvenc->nvEncGetEncodeGUIDs, &supported));
      if (nvenc_failed(status) || !supported) {
""" + code[end:])

    unit = src / "platform/windows/display_vram.cpp"
    code = unit.read_text()
    anchor = "namespace platf::dxgi {"
    code = code.replace(anchor, """struct PlFrameActions { uint32_t save, output; };
extern "C" PlFrameActions pl_dxgi_plan_frame(bool, bool, bool, bool, bool);
""" + anchor, 1)
    begin = code.index("    auto last_frame_action = lfa::nothing;")
    end = code.index("    auto create_surface =", begin)
    unit.write_text(code[:begin] + """    static_assert(static_cast<uint32_t>(lfa::copy_src_to_surface) == 4);
    static_assert(static_cast<uint32_t>(ofa::dummy_fallback) == 2);
    const auto actions = pl_dxgi_plan_frame(capture_format != DXGI_FORMAT_UNKNOWN, !!src, blend_mouse_cursor_flag,
        std::holds_alternative<std::shared_ptr<platf::img_t>>(last_frame_variant),
        std::holds_alternative<texture2d_t>(last_frame_variant));
    const auto last_frame_action = static_cast<lfa>(actions.save);
    const auto out_frame_action = static_cast<ofa>(actions.output);

""" + code[end:])
    unit = src / "nvenc/nvenc_base.cpp"
    code = unit.read_text()
    begin = code.index("    if (output_bitstream)", code.index("  void nvenc_base::destroy_encoder()"))
    end = code.index("    encoder_state = {};", begin)
    code = code[:begin] + """    if (encoder) {
      NV_ENC_EVENT_PARAMS event {NV_ENC_EVENT_PARAMS_VER};
      event.completionEvent = async_event_handle;
      const PlNvCleanup resources {encoder, output_bitstream, output_bitstream && async_event_handle ? &event : nullptr, registered_input_buffer,
        nvenc->nvEncDestroyBitstreamBuffer, nvenc->nvEncUnregisterAsyncEvent, nvenc->nvEncUnregisterResource, nvenc->nvEncDestroyEncoder};
      int errors[4] {};
      pl_nv_close(&resources, errors);
      for (int i = 0; i < 4; ++i) {
        if (errors[i]) BOOST_LOG(error) << "Rust NVENC release stage " << i << " failed: " << errors[i];
      }
    }
    output_bitstream = nullptr;
    registered_input_buffer = nullptr;
    encoder = nullptr;
""" + code[end:]
    unit.write_text(code.replace('extern "C" int pl_nv_supports_codec', """struct PlNvCleanup {
  void *encoder, *buffer, *event, *input;
  PNVENCDESTROYBITSTREAMBUFFER free_buffer;
  PNVENCUNREGISTERASYNCEVENT unregister_event;
  PNVENCUNREGISTERRESOURCE unregister_input;
  PNVENCDESTROYENCODER close;
};
extern "C" void pl_nv_close(const PlNvCleanup *, int *);
extern "C" int pl_nv_supports_codec""", 1))
