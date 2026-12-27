// Ring buffer of interleaved frames, addressed by absolute sample time. What was written for
// a sample time is returned for that time; anything else reads as silence.
// Not thread-safe: the device serializes all IO calls.
#pragma once
#include <algorithm>
#include <cstdint>
#include <cstring>
#include <vector>

class LoopbackRing
{
public:
    static constexpr int64_t Frames = 65536;

    explicit LoopbackRing(int64_t channels = 2)
        : channels_(channels)
        , data_(size_t(Frames * channels))
    {
    }

    int64_t Channels() const { return channels_; }

    void Reset() { valid_ = false; }

    void Write(int64_t time, const float* in, int64_t count)
    {
        if (count <= 0 || count > Frames) {
            return;
        }
        if (!valid_ || time > end_ || time < end_ - Frames / 2) {
            // First write, a gap, or a restarted timeline: nothing older is usable.
            begin_ = time;
        }
        Copy(time, count, [&](float* ring, int64_t offset, int64_t n) {
            std::memcpy(ring, in + offset * channels_, size_t(n * channels_) * sizeof(float));
        });
        valid_ = true;
        end_ = time + count;
        begin_ = std::max(std::min(begin_, time), end_ - Frames);
    }

    void Read(int64_t time, float* out, int64_t count) const
    {
        if (count <= 0) {
            return;
        }
        std::memset(out, 0, size_t(count * channels_) * sizeof(float));
        if (!valid_) {
            return;
        }
        const int64_t from = std::max(time, begin_), to = std::min(time + count, end_);
        if (from >= to) {
            return;
        }
        float* dst = out + (from - time) * channels_;
        const_cast<LoopbackRing*>(this)->Copy(from, to - from, [&](float* ring, int64_t offset, int64_t n) {
            std::memcpy(dst + offset * channels_, ring, size_t(n * channels_) * sizeof(float));
        });
    }

private:
    template <class F>
    void Copy(int64_t time, int64_t count, F f)
    {
        const int64_t pos = ((time % Frames) + Frames) % Frames;
        const int64_t first = std::min(count, Frames - pos);
        f(&data_[size_t(pos * channels_)], 0, first);
        if (count > first) {
            f(&data_[0], first, count - first);
        }
    }

    int64_t channels_;
    std::vector<float> data_;
    int64_t begin_ = 0, end_ = 0;
    bool valid_ = false;
};
