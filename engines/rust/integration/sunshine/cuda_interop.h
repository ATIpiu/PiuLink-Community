#pragma once
// The owner outlives all borrowed views. Release the NVENC registration before
// requesting different dimensions or closing the owner.
struct PlCudaInterop;
struct PlCudaSurface {
  ID3D11Texture2D *texture;
  uintptr_t address;
  uint32_t pitch;
};
extern "C" int32_t pl_cuda_open(ID3D11Device *, PlCudaInterop **, void **);
extern "C" int32_t pl_cuda_prepare(PlCudaInterop *, uint32_t, uint32_t, PlCudaSurface *);
extern "C" int32_t pl_cuda_copy(PlCudaInterop *);
extern "C" int32_t pl_cuda_close(PlCudaInterop *);
struct PlNvSession;
extern "C" int32_t pl_cuda_bind_input(PlCudaInterop *, const PlNvSession *, uint32_t, uint32_t,
    NV_ENC_BUFFER_FORMAT, ID3D11Texture2D **, NV_ENC_REGISTERED_PTR *);
