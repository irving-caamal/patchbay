// Patchbay virtual audio devices.
//
// Each device is a loopback with 2 to 64 channels: audio played to it is what apps record
// from it. The plug-in's custom property 'pbdv' holds the device list as a
// property list, [{uid, name, channels, thru, gain, own}, ...]; setting it adds,
// renames, resizes and removes devices. Without channels a device is stereo.
// thru and gain route what apps play to the device (see PassThru.hpp), but not
// what programs that capture those apps get. Without
// them it goes straight across. own is the process whose sound is never
// rerouted: Patchbay's mix, which already is what the user asked for. The list is
// stored by coreaudiod, so devices survive a restart.
// 'pbpk' holds {uid: [level, ...]}, the loudest sound from apps since the last
// read, by channel, in thousandths.
#include "LoopbackRing.hpp"
#include "PassThru.hpp"

#include <algorithm>
#include <aspl/Driver.hpp>
#include <CoreFoundation/CoreFoundation.h>
#include <dispatch/dispatch.h>

#include <cmath>
#include <map>
#include <mutex>
#include <set>

namespace {

constexpr AudioObjectPropertySelector kDeviceList = 'pbdv';
constexpr AudioObjectPropertySelector kLevels = 'pbpk';
constexpr const char* kStorageKey = "devices";
constexpr size_t kMaxDevices = 16;
constexpr size_t kMaxNameBytes = 256;
constexpr SInt64 kMaxChannels = 64;
constexpr Float64 kRates[] = {44100, 48000, 88200, 96000};

struct Entry
{
    std::string uid, name;
    UInt32 channels = 2;
    PassThru thru = PassThru::Straight(2);
    pid_t own = 0;
};

// Whole numbers in a range only. A narrower type would wrap large ones.
bool ToInt(CFTypeRef value, SInt64 min, SInt64 max, SInt64& n)
{
    return value && CFGetTypeID(value) == CFNumberGetTypeID() &&
           CFNumberGetValue(CFNumberRef(value), kCFNumberSInt64Type, &n) && n >= min && n <= max;
}

CFNumberRef CopyInt(SInt64 n) { return CFNumberCreate(nullptr, kCFNumberSInt64Type, &n); }

std::string ToString(CFTypeRef value)
{
    if (!value || CFGetTypeID(value) != CFStringGetTypeID()) {
        return {};
    }
    char buf[kMaxNameBytes + 1];
    if (!CFStringGetCString(CFStringRef(value), buf, sizeof(buf), kCFStringEncodingUTF8)) {
        return {};
    }
    return buf;
}

// Any process can set the property, so nothing about its shape is assumed.
bool Parse(CFPropertyListRef list, std::vector<Entry>& out)
{
    if (!list || CFGetTypeID(list) != CFArrayGetTypeID()) {
        return false;
    }
    const auto array = CFArrayRef(list);
    const CFIndex count = CFArrayGetCount(array);
    if (count > CFIndex(kMaxDevices)) {
        return false;
    }
    std::set<std::string> seen;
    for (CFIndex i = 0; i < count; i++) {
        const auto item = CFTypeRef(CFArrayGetValueAtIndex(array, i));
        if (!item || CFGetTypeID(item) != CFDictionaryGetTypeID()) {
            return false;
        }
        const auto dict = CFDictionaryRef(item);
        Entry e {ToString(CFDictionaryGetValue(dict, CFSTR("uid"))),
            ToString(CFDictionaryGetValue(dict, CFSTR("name")))};
        if (e.uid.rfind("patchbay.", 0) != 0 || e.name.empty() || !seen.insert(e.uid).second) {
            return false;
        }
        if (const auto value = CFTypeRef(CFDictionaryGetValue(dict, CFSTR("channels")))) {
            SInt64 n = 0;
            if (!ToInt(value, 2, kMaxChannels, n) || n % 2) {
                return false;
            }
            e.channels = UInt32(n);
        }
        e.thru = PassThru::Straight(e.channels);
        if (const auto value = CFTypeRef(CFDictionaryGetValue(dict, CFSTR("thru")))) {
            if (CFGetTypeID(value) != CFArrayGetTypeID() ||
                CFArrayGetCount(CFArrayRef(value)) > CFIndex(PassThru::kMaxWires)) {
                return false;
            }
            e.thru.count = 0;
            for (CFIndex w = 0; w < CFArrayGetCount(CFArrayRef(value)); w++) {
                SInt64 n = 0;
                if (!ToInt(CFArrayGetValueAtIndex(CFArrayRef(value), w), 0, 0xffff, n)) {
                    return false;
                }
                e.thru.wires[e.thru.count++] = uint16_t(n);
            }
        }
        if (const auto value = CFTypeRef(CFDictionaryGetValue(dict, CFSTR("gain")))) {
            SInt64 n = 0;
            if (!ToInt(value, 0, 4000, n)) {
                return false;
            }
            e.thru.gain = uint32_t(n);
        }
        if (const auto value = CFTypeRef(CFDictionaryGetValue(dict, CFSTR("own")))) {
            SInt64 n = 0;
            if (!ToInt(value, 0, INT32_MAX, n)) {
                return false;
            }
            e.own = pid_t(n);
        }
        out.push_back(std::move(e));
    }
    return true;
}

CFPropertyListRef CopyList(const std::vector<Entry>& entries)
{
    auto array = CFArrayCreateMutable(nullptr, 0, &kCFTypeArrayCallBacks);
    for (const auto& e : entries) {
        auto uid = CFStringCreateWithCString(nullptr, e.uid.c_str(), kCFStringEncodingUTF8);
        auto name = CFStringCreateWithCString(nullptr, e.name.c_str(), kCFStringEncodingUTF8);
        auto channels = CopyInt(e.channels), gain = CopyInt(e.thru.gain), own = CopyInt(e.own);
        auto thru = CFArrayCreateMutable(nullptr, 0, &kCFTypeArrayCallBacks);
        for (uint32_t i = 0; i < e.thru.count; i++) {
            auto wire = CopyInt(e.thru.wires[i]);
            CFArrayAppendValue(thru, wire);
            CFRelease(wire);
        }
        const void* keys[] = {CFSTR("uid"), CFSTR("name"), CFSTR("channels"), CFSTR("thru"), CFSTR("gain"), CFSTR("own")};
        const void* values[] = {uid, name, channels, thru, gain, own};
        auto dict = CFDictionaryCreate(nullptr, keys, values, 6, &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks);
        CFRelease(thru);
        CFRelease(own);
        CFRelease(gain);
        CFArrayAppendValue(array, dict);
        CFRelease(dict);
        CFRelease(channels);
        CFRelease(name);
        CFRelease(uid);
    }
    return array;
}

AudioStreamBasicDescription Format(Float64 rate, UInt32 channels)
{
    AudioStreamBasicDescription f = {};
    f.mSampleRate = rate;
    f.mFormatID = kAudioFormatLinearPCM;
    f.mFormatFlags = kAudioFormatFlagIsFloat | kAudioFormatFlagsNativeEndian | kAudioFormatFlagIsPacked;
    f.mBitsPerChannel = 32;
    f.mChannelsPerFrame = channels;
    f.mBytesPerFrame = f.mBytesPerPacket = channels * 4;
    f.mFramesPerPacket = 1;
    return f;
}

std::vector<AudioStreamRangedDescription> Formats(UInt32 channels)
{
    std::vector<AudioStreamRangedDescription> formats;
    for (auto r : kRates) {
        formats.push_back({Format(r, channels), {r, r}});
    }
    return formats;
}

// Left and right, then plain numbered channels: the library's own labels would
// make channel 3 a center speaker and channel 4 a subwoofer.
std::vector<AudioChannelDescription> Labels(UInt32 channels)
{
    std::vector<AudioChannelDescription> labels(channels);
    for (UInt32 i = 0; i < channels; i++) {
        labels[i].mChannelLabel = i < 2 ? kAudioChannelLabel_Left + i : kAudioChannelLabel_Discrete_0 | i;
    }
    return labels;
}

// An app that has the device open, and the routing its last sound had.
struct App : aspl::Client
{
    using aspl::Client::Client;
    PassThru last;
    bool heard = false;
};

class Loopback : public aspl::IORequestHandler, public aspl::ControlRequestHandler
{
public:
    explicit Loopback(UInt32 channels)
        : ring_(channels)
        , thru_(PassThru::Straight(channels))
        , peaks_(std::make_shared<Peaks>())
    {
    }

    std::shared_ptr<aspl::Client> OnAddClient(const aspl::ClientInfo& info) override
    {
        return std::make_shared<App>(info);
    }

    void SetThru(const PassThru& thru, pid_t own)
    {
        std::lock_guard lock(mutex_);
        thru_ = thru;
        own_ = own;
    }

    std::shared_ptr<Peaks> GetPeaks() const { return peaks_; }

    // Only while the HAL has stopped all sound on the device.
    void Resize(UInt32 channels)
    {
        LoopbackRing ring(channels);
        std::lock_guard lock(mutex_);
        std::swap(ring_, ring);
    }

    // One app's sound. The library lets us do the mixing, so that Pass-Thru can apply to our copy
    // and not to the sound that macOS gives to programs that capture the app.
    void OnWriteClientOutput(const std::shared_ptr<aspl::Client>& client, const std::shared_ptr<aspl::Stream>&,
        Float64, Float64 time, const Float32* data, UInt32 frames, UInt32 channels) override
    {
        std::lock_guard lock(mutex_);
        if (channels != UInt32(ring_.Channels())) {
            return;
        }
        const auto at = std::llround(time);
        if (client && own_ && client->GetProcessID() == own_) {
            ring_.Mix(at, frames, [&](float* ring, int64_t offset, int64_t n) {
                PassThru::Plain(data + offset * channels, ring, size_t(n) * channels);
            });
            return;
        }
        peaks_->Add(data, frames, channels, float(thru_.gain) / 1000);
        auto app = static_cast<App*>(client.get()); // made by OnAddClient
        const PassThru& before = app && app->heard ? app->last : thru_;
        ring_.Mix(at, frames, [&](float* ring, int64_t offset, int64_t n) {
            thru_.Mix(before, data, frames, uint32_t(offset), uint32_t(n), ring, channels);
        });
        if (app) {
            app->last = thru_;
            app->heard = true;
        }
    }

    OSStatus OnStartIO() override
    {
        std::lock_guard lock(mutex_);
        ring_.Reset();
        return kAudioHardwareNoError;
    }

    void OnReadClientInput(const std::shared_ptr<aspl::Client>&, const std::shared_ptr<aspl::Stream>&,
        Float64, Float64 time, void* bytes, UInt32 size) override
    {
        std::lock_guard lock(mutex_);
        ring_.Read(std::llround(time), static_cast<float*>(bytes), size / 4 / ring_.Channels());
    }

private:
    LoopbackRing ring_;
    std::mutex mutex_;
    PassThru thru_;
    pid_t own_ = 0;
    std::shared_ptr<Peaks> peaks_;
};

// A stream whose format always has the rate of its device. The library treats them as unrelated,
// but macOS may change either one: when the audio service starts, it puts back the last format.
// The device's clock would then run at another rate than its sound.
class DeviceStream : public aspl::Stream
{
public:
    DeviceStream(std::shared_ptr<aspl::Context> context, const std::shared_ptr<aspl::Device>& device,
        const aspl::StreamParameters& params)
        : aspl::Stream(context, device, params)
        , owner_(device)
    {
    }

protected:
    // Both run while the HAL has stopped all sound on the device.
    OSStatus SetPhysicalFormatImpl(const AudioStreamBasicDescription& format) override
    {
        return Follow(format) ? kAudioHardwareNoError : aspl::Stream::SetPhysicalFormatImpl(format);
    }

    OSStatus SetVirtualFormatImpl(const AudioStreamBasicDescription& format) override
    {
        return Follow(format) ? kAudioHardwareNoError : aspl::Stream::SetVirtualFormatImpl(format);
    }

private:
    // Changes the device's rate if the format has another one. That updates every stream, this one too.
    bool Follow(const AudioStreamBasicDescription& format)
    {
        const auto device = owner_.lock();
        return device && format.mSampleRate != device->GetNominalSampleRate() &&
               device->SetNominalSampleRateAsync(format.mSampleRate) == kAudioHardwareNoError;
    }

    std::weak_ptr<aspl::Device> owner_;
};

class VirtualDevice : public aspl::Device
{
public:
    VirtualDevice(std::shared_ptr<aspl::Context> context, const aspl::DeviceParameters& params)
        : aspl::Device(context, params)
        , name_(params.Name)
        , channels_(params.ChannelCount)
        , asked_(params.ChannelCount)
        , loopback_(std::make_shared<Loopback>(params.ChannelCount))
    {
        SetIOHandler(loopback_);
        SetControlHandler(loopback_);
        SetPreferredChannelsAsync(Labels(channels_));
    }

    std::string GetName() const override
    {
        std::lock_guard lock(nameMutex_);
        return name_;
    }

    void Rename(const std::string& name)
    {
        {
            std::lock_guard lock(nameMutex_);
            if (name_ == name) {
                return;
            }
            name_ = name;
        }
        NotifyPropertyChanged(kAudioObjectPropertyName);
    }

    // Changes the channel count while apps keep the device open: the HAL stops
    // their sound, lets the change happen, and starts it again.
    void Resize(UInt32 channels)
    {
        if (asked_.exchange(channels) == channels) {
            return;
        }
        RequestConfigurationChange([this, channels] {
            // The library also runs this when the device is removed first, and
            // then without stopping the sound. Its buffers still have the old size.
            if (!HasOwner() || channels == channels_) {
                return;
            }
            channels_ = channels;
            loopback_->Resize(channels);
            ForEachStream([&](aspl::Stream& stream) {
                stream.SetAvailablePhysicalFormatsAsync(Formats(channels));
                stream.SetAvailableVirtualFormatsAsync(Formats(channels));
            });
            UpdateFormats(GetNominalSampleRate());
            SetPreferredChannelCountAsync(channels);
            SetPreferredChannelsAsync(Labels(channels));
        });
    }

    // The HAL refused a change. Forget it, so that it can be asked for again.
    OSStatus AbortConfigurationChange(AudioObjectID object, UInt64 action, void* info) override
    {
        const auto status = aspl::Device::AbortConfigurationChange(object, action, info);
        asked_ = channels_.load();
        return status;
    }

    void SetThru(const PassThru& thru, pid_t own) { loopback_->SetThru(thru, own); }
    std::shared_ptr<Peaks> GetPeaks() const { return loopback_->GetPeaks(); }

protected:
    // The library leaves stream formats at the old rate, so move them too.
    OSStatus SetNominalSampleRateImpl(Float64 rate) override
    {
        const auto status = aspl::Device::SetNominalSampleRateImpl(rate);
        UpdateFormats(rate);
        return status;
    }

private:
    template <class F>
    void ForEachStream(F f)
    {
        for (auto dir : {aspl::Direction::Input, aspl::Direction::Output}) {
            for (UInt32 i = 0; i < GetStreamCount(dir); i++) {
                if (auto stream = GetStreamByIndex(dir, i)) {
                    f(*stream);
                }
            }
        }
    }

    void UpdateFormats(Float64 rate)
    {
        const auto format = Format(rate, channels_);
        ForEachStream([&](aspl::Stream& stream) {
            stream.SetPhysicalFormatAsync(format);
            stream.SetVirtualFormatAsync(format);
        });
    }

    mutable std::mutex nameMutex_;
    std::string name_;
    std::atomic<UInt32> channels_, asked_; // now, and once the HAL allows it
    std::shared_ptr<Loopback> loopback_;
};

// Stands between the library and the HAL. Calls to the HAL wait for a reply, and
// the library makes them while it is itself answering the HAL. If the HAL is
// then waiting for us too, coreaudiod freezes and all audio with it. This
// happened: a device was arriving while the device list was being stored. So
// anything that can be sent from inside a HAL call is queued instead.
class AsyncHost
{
public:
    static AudioServerPlugInHostRef Wrap(AudioServerPlugInHostRef host)
    {
        real_ = host;
        queue_ = dispatch_queue_create("io.github.irving-caamal.patchbay.driver.host", DISPATCH_QUEUE_SERIAL);
        return &interface_;
    }

private:
    static OSStatus PropertiesChanged(AudioServerPlugInHostRef, AudioObjectID object, UInt32 count,
        const AudioObjectPropertyAddress* addresses)
    {
        const std::vector<AudioObjectPropertyAddress> copy(addresses, addresses + count);
        dispatch_async(queue_, ^{
            real_->PropertiesChanged(real_, object, UInt32(copy.size()), copy.data());
        });
        return kAudioHardwareNoError;
    }

    static OSStatus RequestChange(AudioServerPlugInHostRef, AudioObjectID device, UInt64 action, void* info)
    {
        dispatch_async(queue_, ^{
            real_->RequestDeviceConfigurationChange(real_, device, action, info);
        });
        return kAudioHardwareNoError;
    }

    // Storage is only used while starting and from the manager's own queue.
    static OSStatus Copy(AudioServerPlugInHostRef, CFStringRef key, CFPropertyListRef* value)
    {
        return real_->CopyFromStorage(real_, key, value);
    }
    static OSStatus Write(AudioServerPlugInHostRef, CFStringRef key, CFPropertyListRef value)
    {
        return real_->WriteToStorage(real_, key, value);
    }
    static OSStatus Delete(AudioServerPlugInHostRef, CFStringRef key)
    {
        return real_->DeleteFromStorage(real_, key);
    }

    static inline AudioServerPlugInHostRef real_ = nullptr;
    static inline dispatch_queue_t queue_ = nullptr;
    static constexpr AudioServerPlugInHostInterface interface_ = {PropertiesChanged, Copy, Write, Delete, RequestChange};
};

class Manager : public aspl::DriverRequestHandler
{
public:
    Manager()
        : context_(std::make_shared<aspl::Context>(std::make_shared<aspl::Tracer>(aspl::Tracer::Mode::Noop)))
        , queue_(dispatch_queue_create("io.github.irving-caamal.patchbay.driver", DISPATCH_QUEUE_SERIAL))
    {
        aspl::PluginParameters params;
        params.Manufacturer = "Patchbay";
        plugin_ = std::make_shared<aspl::Plugin>(context_, params);
        plugin_->RegisterCustomProperty(
            kDeviceList, std::function<CFPropertyListRef()>([this] { return Get(); }),
            std::function<void(CFPropertyListRef)>([this](CFPropertyListRef v) { Set(v); }));
        plugin_->RegisterCustomProperty(kLevels, std::function<CFPropertyListRef()>([this] { return Levels(); }));
        driver_ = std::make_shared<aspl::Driver>(context_, plugin_);
        driver_->SetDriverHandler(this);
    }

    AudioServerPlugInDriverRef GetReference() { return driver_->GetReference(); }

    OSStatus OnInitialize() override
    {
        context_->Host = AsyncHost::Wrap(context_->Host);
        std::vector<Entry> entries;
        const auto [stored, ok] = driver_->GetStorage()->ReadCustom(kStorageKey);
        if (!ok || !Parse(stored, entries)) {
            entries.assign(1, {"patchbay.default", "Patchbay"});
        }
        if (stored) {
            CFRelease(stored);
        }
        {
            std::lock_guard lock(mutex_);
            wanted_ = entries;
        }
        Apply(entries);
        return kAudioHardwareNoError;
    }

private:
    CFPropertyListRef Get()
    {
        std::lock_guard lock(mutex_);
        return CopyList(wanted_);
    }

    void Set(CFPropertyListRef value)
    {
        std::vector<Entry> entries;
        if (!Parse(value, entries)) {
            return;
        }
        std::lock_guard lock(mutex_);
        wanted_ = entries;
        const auto turn = ++sets_;
        // Not from inside the HAL's own call: adding devices calls back into it.
        dispatch_async(queue_, ^{
            Apply(entries);
            if (turn != sets_) {
                return; // moving a volume slider sets many; store the last
            }
            auto list = CopyList(entries);
            driver_->GetStorage()->WriteCustom(kStorageKey, list);
            CFRelease(list);
        });
    }

    CFPropertyListRef Levels()
    {
        auto dict = CFDictionaryCreateMutable(nullptr, 0, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
        std::lock_guard lock(mutex_);
        for (const auto& [uid, meter] : meters_) {
            auto levels = CFArrayCreateMutable(nullptr, 0, &kCFTypeArrayCallBacks);
            for (UInt32 c = 0; c < meter.first; c++) {
                const auto level = meter.second->level[c].exchange(0, std::memory_order_relaxed);
                auto n = CopyInt(SInt64(std::min(level, 1000.f) * 1000));
                CFArrayAppendValue(levels, n);
                CFRelease(n);
            }
            auto key = CFStringCreateWithCString(nullptr, uid.c_str(), kCFStringEncodingUTF8);
            CFDictionarySetValue(dict, key, levels);
            CFRelease(key);
            CFRelease(levels);
        }
        return dict;
    }

    // Runs during initialization, then only on queue_.
    void Apply(const std::vector<Entry>& entries)
    {
        for (auto it = devices_.begin(); it != devices_.end();) {
            if (std::any_of(entries.begin(), entries.end(), [&](const Entry& e) { return e.uid == it->first; })) {
                ++it;
            } else {
                plugin_->RemoveDevice(it->second);
                it = devices_.erase(it);
            }
        }
        std::map<std::string, std::pair<UInt32, std::shared_ptr<Peaks>>> meters;
        for (const auto& e : entries) {
            if (auto it = devices_.find(e.uid); it != devices_.end()) {
                it->second->Rename(e.name);
                it->second->Resize(e.channels);
            } else {
                devices_[e.uid] = Create(e);
            }
            devices_[e.uid]->SetThru(e.thru, e.own);
            meters[e.uid] = {e.channels, devices_[e.uid]->GetPeaks()};
        }
        std::lock_guard lock(mutex_); // never held while calling the HAL
        meters_ = std::move(meters);
    }

    std::shared_ptr<VirtualDevice> Create(const Entry& e)
    {
        aspl::DeviceParameters params;
        params.Name = e.name;
        params.Manufacturer = "Patchbay";
        params.DeviceUID = e.uid;
        params.ModelUID = "patchbay.device";
        params.SampleRate = 48000;
        params.ChannelCount = e.channels;
        params.EnableMixing = false; // Loopback does it
        params.CanBeDefaultForSystemSounds = false;
        auto device = std::make_shared<VirtualDevice>(context_, params);

        std::vector<AudioValueRange> rates;
        for (auto r : kRates) {
            rates.push_back({r, r});
        }
        device->SetAvailableSampleRatesAsync(rates);
        for (auto dir : {aspl::Direction::Input, aspl::Direction::Output}) {
            aspl::StreamParameters sp;
            sp.Direction = dir;
            sp.Format = Format(params.SampleRate, e.channels);
            auto stream = std::make_shared<DeviceStream>(context_, device, sp);
            device->AddStreamAsync(stream);
            stream->SetAvailablePhysicalFormatsAsync(Formats(e.channels));
            stream->SetAvailableVirtualFormatsAsync(Formats(e.channels));
        }
        device->SetThru(e.thru, e.own); // before any app can play to it
        plugin_->AddDevice(device);
        return device;
    }

    std::shared_ptr<aspl::Context> context_;
    dispatch_queue_t queue_;
    std::shared_ptr<aspl::Plugin> plugin_;
    std::shared_ptr<aspl::Driver> driver_;
    std::map<std::string, std::shared_ptr<VirtualDevice>> devices_;
    std::mutex mutex_;
    std::vector<Entry> wanted_;
    std::atomic<UInt64> sets_ {0};
    std::map<std::string, std::pair<UInt32, std::shared_ptr<Peaks>>> meters_;
};

} // namespace

extern "C" __attribute__((visibility("default"))) void* PatchbayDriverCreate(CFAllocatorRef, CFUUIDRef type)
{
    if (!CFEqual(type, kAudioServerPlugInTypeUUID)) {
        return nullptr;
    }
    // Lives as long as the host process.
    static auto* manager = new Manager;
    return manager->GetReference();
}
