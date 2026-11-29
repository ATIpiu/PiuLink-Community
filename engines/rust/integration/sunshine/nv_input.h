#pragma once
#include <cstddef>
#include <ffnvcodec/nvEncodeAPI.h>

static_assert(NV_ENC_REGISTER_RESOURCE_VER == 0x7005000d);
static_assert(NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX == 0 && NV_ENC_INPUT_RESOURCE_TYPE_CUDADEVICEPTR == 1 && NV_ENC_INPUT_IMAGE == 0);
static_assert(sizeof(NV_ENC_REGISTER_RESOURCE) == (sizeof(void *) == 8 ? 1536 : 1280));
static_assert(offsetof(NV_ENC_REGISTER_RESOURCE, resourceToRegister) == 24);
static_assert(offsetof(NV_ENC_REGISTER_RESOURCE, registeredResource) == 24 + sizeof(void *));
static_assert(offsetof(NV_ENC_REGISTER_RESOURCE, bufferFormat) == 24 + 2 * sizeof(void *));

struct PlNvSession {
  void *encoder;
  PNVENCREGISTERRESOURCE register_resource;
};
extern "C" int32_t pl_nv_bind_d3d11(const PlNvSession *, ID3D11Device *, ID3D11Texture2D *,
    uint32_t, uint32_t, DXGI_FORMAT, NV_ENC_BUFFER_FORMAT, ID3D11Texture2D **, NV_ENC_REGISTERED_PTR *);
