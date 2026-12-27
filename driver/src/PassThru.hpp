// Routes what other apps play to a device, before it is mixed: any channel to
// any channels, at one volume. No allocation, so it can run on the audio thread.
#pragma once
#include <algorithm>
#include <array>
#include <atomic>
#include <cmath>
#include <cstdint>

struct PassThru
{
    static constexpr uint32_t kMaxWires = 128, kMaxChannels = 64;
    // Volume in thousandths, a whole number so that settings compare exactly.
    uint32_t gain = 1000;
    uint32_t count = 0;
    // From channel << 8 | to channel, counted from 0.
    std::array<uint16_t, kMaxWires> wires {};

    bool operator==(const PassThru& o) const
    {
        return gain == o.gain && count == o.count && std::equal(wires.begin(), wires.begin() + count, o.wires.begin());
    }

    static PassThru Straight(uint32_t channels)
    {
        PassThru p;
        for (p.count = 0; p.count < channels; p.count++) {
            p.wires[p.count] = uint16_t(p.count << 8 | p.count);
        }
        return p;
    }

    // Adds one frame. Wires to channels that do not exist are skipped.
    void Add(const float* in, float* out, uint32_t channels, float share) const
    {
        const float g = float(gain) / 1000 * share;
        for (uint32_t i = 0; i < count; i++) {
            const uint32_t from = wires[i] >> 8, to = wires[i] & 0xff;
            if (from < channels && to < channels) {
                out[to] += in[from] * g;
            }
        }
    }

    // Replaces the frames in place, fading from the previous routing if it differs.
    void Run(const PassThru& before, float* data, uint32_t frames, uint32_t channels) const
    {
        const bool fade = !(before == *this);
        if (!frames || !channels || channels > kMaxChannels || (!fade && *this == Straight(channels))) {
            return;
        }
        std::array<float, kMaxChannels> in;
        for (uint32_t f = 0; f < frames; f++, data += channels) {
            std::copy(data, data + channels, in.begin());
            std::fill(data, data + channels, 0.f);
            const float t = fade ? float(f + 1) / float(frames) : 1.f;
            Add(in.data(), data, channels, t);
            if (fade) {
                before.Add(in.data(), data, channels, 1 - t);
            }
        }
    }
};

// Loudest sample per channel since it was last read.
struct Peaks
{
    std::array<std::atomic<float>, PassThru::kMaxChannels> level {};

    void Add(const float* data, uint32_t frames, uint32_t channels, float gain)
    {
        for (uint32_t c = 0; c < std::min(channels, PassThru::kMaxChannels); c++) {
            float peak = 0;
            for (uint32_t f = 0; f < frames; f++) {
                peak = std::max(peak, std::fabs(data[f * channels + c]));
            }
            if (peak * gain > level[c].load(std::memory_order_relaxed)) {
                level[c].store(peak * gain, std::memory_order_relaxed);
            }
        }
    }
};
