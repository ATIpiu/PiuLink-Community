#pragma once
#include <cstdint>
#include <cstddef>
#include <optional>

extern "C" {
struct pl_rate;
pl_rate* pl_rate_new();
void pl_rate_free(pl_rate*);
void pl_rate_reset(pl_rate*, uint32_t, uint32_t);
void pl_rate_enable(pl_rate*, uint8_t);
void pl_rate_ceiling(pl_rate*, uint32_t);
void pl_rate_applied(pl_rate*, uint32_t);
uint32_t pl_rate_observe(pl_rate*, uint64_t, uint32_t, uint8_t);
using pl_submit_rate = bool (*)(void*, uint32_t, uint32_t);
uint32_t pl_rate_limit(const pl_rate*);
bool pl_rate_enabled(const pl_rate*);
bool pl_rate_change(pl_rate*, uint32_t, uint32_t, uint32_t, uint32_t, bool, void*, pl_submit_rate);
uint32_t pl_rate_output(const pl_rate*);
uint32_t pl_rate_qp(const pl_rate*);
}

namespace nvenc::piulink {
enum class rate_change : uint32_t { manual, adaptive, enable, disable };
class content_rate_controller_t {
    pl_rate* state_ = pl_rate_new();
public:
    content_rate_controller_t() = default;
    ~content_rate_controller_t() { pl_rate_free(state_); }
    content_rate_controller_t(const content_rate_controller_t&) = delete;
    content_rate_controller_t& operator=(const content_rate_controller_t&) = delete;
    void reset(uint32_t rate, uint32_t fps) { pl_rate_reset(state_, rate, fps); }
    void set_enabled(bool enabled) { pl_rate_enable(state_, enabled); }
    bool enabled() const { return pl_rate_enabled(state_); }
    uint32_t ceiling_kbps() const { return pl_rate_limit(state_); }
    uint32_t output_kbps() const { return pl_rate_output(state_); }
    uint32_t average_qp_x100() const { return pl_rate_qp(state_); }
    void set_ceiling(uint32_t rate) { pl_rate_ceiling(state_, rate); }
    bool change(rate_change kind, uint32_t kbps, uint32_t current_bps, uint32_t vbv_bits,
                bool ready, void* ctx, pl_submit_rate submit) {
        return pl_rate_change(state_, static_cast<uint32_t>(kind), kbps, current_bps, vbv_bits, ready, ctx, submit);
    }
    void applied(uint32_t rate) { pl_rate_applied(state_, rate); }
    std::optional<uint32_t> observe(std::size_t bytes, uint32_t qp, bool idr) {
        auto target = pl_rate_observe(state_, bytes, qp, idr);
        return target ? std::optional<uint32_t>{target} : std::nullopt;
    }
};
}
