#include "nvenc_d3d11_on_cuda.h"

namespace nvenc {
  nvenc_d3d11_on_cuda::nvenc_d3d11_on_cuda(ID3D11Device *input):
      nvenc_d3d11(NV_ENC_DEVICE_TYPE_CUDA), d3d_device(input) {}

  nvenc_d3d11_on_cuda::~nvenc_d3d11_on_cuda() {
    if (encoder) destroy_encoder();
    const auto status = pl_cuda_close(interop);
    if (status) BOOST_LOG(error) << "NvEnc: CUDA interop cleanup failed: " << status;
  }

  ID3D11Texture2D *nvenc_d3d11_on_cuda::get_input_texture() {
    return surface.texture;
  }

  bool nvenc_d3d11_on_cuda::init_library() {
    if (!interop) {
      const auto status = pl_cuda_open(d3d_device.GetInterfacePtr(), &interop, &device);
      if (status) {
        BOOST_LOG(error) << "NvEnc: CUDA interop initialization failed: " << status;
        return false;
      }
    }
    return nvenc_d3d11::init_library();
  }

  bool nvenc_d3d11_on_cuda::create_and_register_input_buffer() {
    if (encoder_params.buffer_format != NV_ENC_BUFFER_FORMAT_YUV444_10BIT) return false;
    if (registered_input_buffer) return true;
    const auto status = pl_cuda_prepare(interop, encoder_params.width, encoder_params.height, &surface);
    if (status) {
      BOOST_LOG(error) << "NvEnc: CUDA input surface setup failed: " << status;
      return false;
    }
    NV_ENC_REGISTER_RESOURCE reg {NV_ENC_REGISTER_RESOURCE_VER};
    reg.resourceType = NV_ENC_INPUT_RESOURCE_TYPE_CUDADEVICEPTR;
    reg.width = encoder_params.width;
    reg.height = encoder_params.height;
    reg.pitch = surface.pitch;
    reg.resourceToRegister = reinterpret_cast<void *>(surface.address);
    reg.bufferFormat = encoder_params.buffer_format;
    reg.bufferUsage = NV_ENC_INPUT_IMAGE;
    if (nvenc_failed(nvenc->nvEncRegisterResource(encoder, &reg))) {
      BOOST_LOG(error) << "NvEnc: CUDA input registration failed: " << last_nvenc_error_string;
      return false;
    }
    registered_input_buffer = reg.registeredResource;
    return true;
  }

  bool nvenc_d3d11_on_cuda::synchronize_input_buffer() {
    const auto status = pl_cuda_copy(interop);
    if (status) BOOST_LOG(error) << "NvEnc: CUDA input transfer failed: " << status;
    return status == 0;
  }
} // namespace nvenc
