#pragma once

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct DecoderState DecoderState;

typedef struct {
    uint64_t enqueue_ms;
    uint32_t presentation_ms;
} PiuLinkFrameTiming;

typedef struct {
    uint32_t missing;
    bool accepted;
    bool first;
} PiuLinkFrameArrival;

DecoderState* pl_client_decoder_new(void);
void pl_client_decoder_free(DecoderState* state);
void pl_client_decoder_clear_pending(DecoderState* state);
void pl_client_decoder_configure(DecoderState* state, int32_t width, int32_t height);
bool pl_client_decoder_needs_resize(const DecoderState* state, int32_t width, int32_t height);
PiuLinkFrameArrival pl_client_decoder_observe(DecoderState* state, uint32_t frame, bool is_idr);
void pl_client_decoder_submitted(DecoderState* state, uint32_t frame, uint64_t enqueue_ms, uint32_t presentation_ms);
bool pl_client_decoder_pending(const DecoderState* state);
int32_t pl_client_decoder_front_number(const DecoderState* state);
bool pl_client_decoder_decoded(DecoderState* state, PiuLinkFrameTiming* timing);
bool pl_client_decoder_failed(DecoderState* state);

#ifdef __cplusplus
}
#endif
