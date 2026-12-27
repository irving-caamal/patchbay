// Stands in for coreaudiod: drives the plug-in through its C interface.
#include "../src/LoopbackRing.hpp"
#include <CoreAudio/AudioServerPlugIn.h>
#include <dispatch/dispatch.h>
#include <atomic>
#include <algorithm>
#include <cmath>
#include <csignal>
#include <cstdio>
#include <cstdlib>
#include <mutex>
#include <string>
#include <thread>
#include <unistd.h>

extern "C" void* PatchbayDriverCreate(CFAllocatorRef, CFUUIDRef);
#define CHECK(c) do { if (!(c)) { printf("FAILED line %d: %s\n", __LINE__, #c); exit(1); } } while (0)

static AudioServerPlugInDriverRef drv;
static std::mutex mu;
static CFMutableDictionaryRef store;
static std::atomic<int> nameChanges, listChanges;

// The queues of coreaudiod and its driver service, as seen in a recording of a
// real freeze. Every call here waits for its reply, as theirs do.
static dispatch_queue_t driverQ = dispatch_queue_create("calls into the driver", DISPATCH_QUEUE_SERIAL);
static dispatch_queue_t hostQ = dispatch_queue_create("calls from the driver", DISPATCH_QUEUE_SERIAL);
static dispatch_queue_t plugInQ = dispatch_queue_create("coreaudiod's plug-in work", DISPATCH_QUEUE_SERIAL);
template <class F> static void Hal(F f) { dispatch_sync(driverQ, ^{ f(); }); }
static void DevicesArrived();

static OSStatus Changed(AudioServerPlugInHostRef, AudioObjectID, UInt32 n, const AudioObjectPropertyAddress* a)
{
    bool list = false;
    for (UInt32 i = 0; i < n; i++) {
        nameChanges += a[i].mSelector == kAudioObjectPropertyName;
        list |= a[i].mSelector == kAudioPlugInPropertyDeviceList;
    }
    listChanges += list;
    dispatch_sync(hostQ, ^{
        if (list) dispatch_async(plugInQ, ^{ DevicesArrived(); });
    });
    return 0;
}
static OSStatus CopyStore(AudioServerPlugInHostRef, CFStringRef k, CFPropertyListRef* out)
{
    std::lock_guard l(mu);
    *out = CFDictionaryGetValue(store, k);
    if (*out) CFRetain(*out);
    return 0;
}
static OSStatus WriteStore(AudioServerPlugInHostRef, CFStringRef k, CFPropertyListRef v)
{
    dispatch_sync(hostQ, ^{
        dispatch_sync(plugInQ, ^{
            std::lock_guard l(mu);
            CFDictionarySetValue(store, k, v);
        });
    });
    return 0;
}
static OSStatus DeleteStore(AudioServerPlugInHostRef, CFStringRef) { return 0; }
// coreaudiod stops all sound on a device while it changes, then starts it again.
static std::mutex ioGate;
static std::atomic<bool> holdChanges;
static std::vector<std::pair<AudioObjectID, UInt64>> held; // guarded by mu
static OSStatus Reconfigure(AudioServerPlugInHostRef, AudioObjectID dev, UInt64 action, void* info)
{
    if (holdChanges) {
        std::lock_guard l(mu);
        held.push_back({dev, action});
        return 0;
    }
    dispatch_sync(hostQ, ^{
        // The strictest case: nothing returns until the change is done.
        dispatch_sync(plugInQ, ^{ std::lock_guard io(ioGate); Hal([&] { (*drv)->PerformDeviceConfigurationChange(drv, dev, action, info); }); });
    });
    return 0;
}
static AudioServerPlugInHostInterface host = {Changed, CopyStore, WriteStore, DeleteStore, Reconfigure};

template <class T> static std::vector<T> Get(AudioObjectID id, UInt32 sel, UInt32 scope = kAudioObjectPropertyScopeGlobal)
{
    AudioObjectPropertyAddress a = {sel, scope, 0};
    std::vector<T> v;
    Hal([&] {
        UInt32 size = 0;
        if ((*drv)->GetPropertyDataSize(drv, id, 0, &a, 0, nullptr, &size)) return;
        v.resize(size / sizeof(T));
        if ((*drv)->GetPropertyData(drv, id, 0, &a, 0, nullptr, size, &size, v.data())) size = 0;
        v.resize(size / sizeof(T));
    });
    return v;
}
static std::string Str(AudioObjectID id, UInt32 sel)
{
    auto v = Get<CFStringRef>(id, sel);
    char b[300] = "";
    if (v.empty()) return "";
    CFStringGetCString(v[0], b, sizeof b, kCFStringEncodingUTF8);
    CFRelease(v[0]);
    return b;
}
static std::vector<AudioObjectID> Devices() { return Get<AudioObjectID>(kAudioObjectPlugInObject, kAudioPlugInPropertyDeviceList); }
static OSStatus Set(AudioObjectID id, const AudioObjectPropertyAddress& a, UInt32 size, const void* data)
{
    OSStatus s = 0;
    Hal([&] { s = (*drv)->SetPropertyData(drv, id, 0, &a, 0, nullptr, size, data); });
    return s;
}
static OSStatus Client(AudioObjectID dev, UInt32 id)
{
    AudioServerPlugInClientInfo c = {id, getpid(), true, nullptr};
    OSStatus s = 0;
    Hal([&] { s = (*drv)->AddDeviceClient(drv, dev, &c); });
    return s;
}
static OSStatus Start(AudioObjectID dev)
{
    OSStatus s = 0;
    Hal([&] { s = (*drv)->StartIO(drv, dev, 1); });
    return s;
}
// What coreaudiod does with a new device: apps with audio open join it, while
// its audio engine separately switches unused streams off and on.
static void DevicesArrived()
{
    static std::vector<AudioObjectID> known;
    const auto now = Devices();
    for (auto dev : now) {
        if (std::find(known.begin(), known.end(), dev) != known.end()) continue;
        for (UInt32 i = 0; i < 4; i++) {
            Client(dev, 100 + i);
            dispatch_async(dispatch_get_global_queue(0, 0), ^{
                AudioObjectPropertyAddress a = {kAudioStreamPropertyIsActive, kAudioObjectPropertyScopeGlobal, 0};
                for (auto s : Get<AudioObjectID>(dev, kAudioDevicePropertyStreams))
                    for (UInt32 on : {0u, 1u}) Set(s, a, sizeof on, &on);
            });
        }
    }
    known = now;
}
static OSStatus SetList(const char* json)
{
    // JSON-like old-style property list text
    auto d = CFDataCreate(nullptr, (const UInt8*)json, strlen(json));
    auto p = CFPropertyListCreateWithData(nullptr, d, 0, nullptr, nullptr);
    CHECK(p);
    AudioObjectPropertyAddress a = {'pbdv', kAudioObjectPropertyScopeGlobal, 0};
    OSStatus s = 0;
    Hal([&] { s = (*drv)->SetPropertyData(drv, kAudioObjectPlugInObject, 0, &a, 0, nullptr, sizeof p, &p); });
    CFRelease(p);
    CFRelease(d);
    return s;
}
static std::string Item(const char* uid, const char* name, const char* channels)
{
    return std::string("<dict><key>uid</key><string>") + uid + "</string><key>name</key><string>" + name +
           "</string><key>channels</key>" + channels + "</dict>";
}
static OSStatus SetXml(const std::string& items)
{
    return SetList(("<?xml version=\"1.0\"?><plist version=\"1.0\"><array>" + items + "</array></plist>").c_str());
}
// The device, if there is exactly one. Asks once, as it may be mid-swap.
static AudioObjectID Only()
{
    const auto d = Devices();
    return d.size() == 1 ? d[0] : kAudioObjectUnknown;
}
template <class F> static bool Eventually(F f)
{
    for (int i = 0; i < 200; i++) { if (f()) return true; usleep(10000); }
    return false;
}
static const UInt32 N = 512;
static float Wave(int64_t t) { return 0.5f * float(std::sin(double(t) * 0.05)); }
static void Io(AudioObjectID dev, AudioObjectID stream, UInt32 op, double t, float* buf)
{
    AudioServerPlugInIOCycleInfo c = {};
    c.mInputTime.mSampleTime = c.mOutputTime.mSampleTime = t;
    (*drv)->BeginIOOperation(drv, dev, 1, op, N, &c);
    (*drv)->DoIOOperation(drv, dev, stream, 1, op, N, &c, buf, nullptr);
    (*drv)->EndIOOperation(drv, dev, 1, op, N, &c);
}

static bool HasChannels(AudioObjectID dev, UInt32 n)
{
    for (auto scope : {kAudioObjectPropertyScopeInput, kAudioObjectPropertyScopeOutput}) {
        auto s = Get<AudioObjectID>(dev, kAudioDevicePropertyStreams, scope);
        if (s.size() != 1) return false;
        for (auto sel : {kAudioStreamPropertyVirtualFormat, kAudioStreamPropertyPhysicalFormat}) {
            auto f = Get<AudioStreamBasicDescription>(s[0], sel); // empty if it was just replaced
            if (f.empty() || f[0].mChannelsPerFrame != n || f[0].mBytesPerFrame != n * 4) return false;
        }
        for (auto sel : {kAudioStreamPropertyAvailableVirtualFormats, kAudioStreamPropertyAvailablePhysicalFormats}) {
            auto f = Get<AudioStreamRangedDescription>(s[0], sel);
            if (f.size() != 4) return false;
            for (auto& x : f) if (x.mFormat.mChannelsPerFrame != n) return false;
        }
        auto raw = Get<char>(dev, kAudioDevicePropertyPreferredChannelLayout, scope);
        auto l = (const AudioChannelLayout*)raw.data();
        if (raw.size() < sizeof *l || l->mNumberChannelDescriptions != n) return false;
        for (UInt32 i = 0; i < n; i++)
            if (l->mChannelDescriptions[i].mChannelLabel != (i < 2 ? i + 1 : kAudioChannelLabel_Discrete_0 | i)) return false;
    }
    return true;
}
// Every channel carries its own signal and comes back unchanged.
static void LoopChannels(AudioObjectID dev, UInt32 n)
{
    auto in = Get<AudioObjectID>(dev, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput)[0];
    auto out = Get<AudioObjectID>(dev, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput)[0];
    std::vector<float> w(N * n), r(N * n);
    for (int64_t t = 0; t < 70000; t += N) {
        for (UInt32 i = 0; i < N * n; i++) w[i] = Wave(t + i / n) + float(i % n);
        Io(dev, out, kAudioServerPlugInIOOperationWriteMix, double(t), w.data());
        Io(dev, in, kAudioServerPlugInIOOperationReadInput, double(t), r.data());
        CHECK(w == r);
    }
}

// One app's sound goes through its own step, then the mix, then back.
static std::vector<float> Play(AudioObjectID dev, UInt32 n, int64_t t, const std::vector<float>& levels)
{
    auto in = Get<AudioObjectID>(dev, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput)[0];
    auto out = Get<AudioObjectID>(dev, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput)[0];
    std::vector<float> w(N * n), r(N * n);
    for (UInt32 i = 0; i < N * n; i++) w[i] = levels[i % n];
    Boolean will = false, inPlace = false;
    CHECK((*drv)->WillDoIOOperation(drv, dev, 1, kAudioServerPlugInIOOperationProcessOutput, &will, &inPlace) == 0 && will && inPlace);
    Io(dev, out, kAudioServerPlugInIOOperationProcessOutput, double(t), w.data());
    Io(dev, out, kAudioServerPlugInIOOperationWriteMix, double(t), w.data());
    Io(dev, in, kAudioServerPlugInIOOperationReadInput, double(t), r.data());
    return r;
}
static bool Ends(const std::vector<float>& r, std::vector<float> want)
{
    for (size_t c = 0; c < want.size(); c++)
        if (std::fabs(r[r.size() - want.size() + c] - want[c]) > 1e-5f) return false;
    return true;
}
static std::string Thru(const char* wires, const char* gain, int own)
{
    std::string x;
    for (const char* p = wires; *p; p++) x += *p == ' ' ? std::string("</integer><integer>") : std::string(1, *p);
    if (!x.empty()) x = "<integer>" + x + "</integer>";
    return "<integer>4</integer><key>thru</key><array>" + x + "</array><key>gain</key>" + gain +
           "<key>own</key><integer>" + std::to_string(own) + "</integer>";
}
static std::vector<int> Levels(const char* uid)
{
    auto v = Get<CFPropertyListRef>(kAudioObjectPlugInObject, 'pbpk');
    CHECK(v.size() == 1 && v[0]);
    std::vector<int> out;
    auto key = CFStringCreateWithCString(nullptr, uid, kCFStringEncodingUTF8);
    if (auto a = CFArrayRef(CFDictionaryGetValue(CFDictionaryRef(v[0]), key)))
        for (CFIndex i = 0; i < CFArrayGetCount(a); i++) {
            int n = 0;
            CFNumberGetValue(CFNumberRef(CFArrayGetValueAtIndex(a, i)), kCFNumberIntType, &n);
            out.push_back(n);
        }
    CFRelease(key);
    CFRelease(v[0]);
    return out;
}
static void PassThruTests()
{
    const auto one = "<integer>1000</integer>";
    auto set = [](const std::string& x) { SetXml(Item("patchbay.default", "Patchbay", x.c_str())); };
    SetXml(Item("patchbay.default", "Patchbay", "<integer>4</integer>"));
    CHECK(Eventually([] { return HasChannels(Only(), 4); }));
    const auto dev = Only();
    CHECK(Client(dev, 1) == 0 && Start(dev) == 0);
    const std::vector<float> in {.1f, .2f, .3f, .4f};
    int64_t t = 0;
    auto play = [&] { t += N; return Play(dev, 4, t, in); };
    // Without settings, everything goes straight across.
    auto r = play();
    for (size_t i = 0; i < r.size(); i++) CHECK(r[i] == in[i % 4]);
    CHECK((Levels("patchbay.default") == std::vector<int> {100, 200, 300, 400}));
    CHECK((Levels("patchbay.default") == std::vector<int> {0, 0, 0, 0}));

    // 1 to 3, 2 and 4 to 1, 3 nowhere; at half volume. The change is a smooth fade.
    set(Thru("2 256 768", "<integer>500</integer>", 0));
    std::vector<float> last = in;
    bool smooth = true;
    CHECK(Eventually([&] {
        r = play();
        for (size_t i = 0; i < r.size(); i++) {
            smooth &= std::fabs(r[i] - last[i % 4]) < .002f;
            last[i % 4] = r[i];
        }
        return Ends(r, {.3f, 0, .05f, 0});
    }));
    CHECK(smooth && Only() == dev);
    r = play();
    for (size_t i = 0; i < r.size(); i++) CHECK(std::fabs(r[i] - std::vector<float> {.3f, 0, .05f, 0}[i % 4]) < 1e-5f);
    // No cables is silence, also when some name channels that do not exist.
    set(Thru("", one, 0));
    CHECK(Eventually([&] { return Ends(play(), {0, 0, 0, 0}); }));
    set(Thru("63 16128 65535", one, 0));
    usleep(50000);
    play();
    CHECK(Ends(play(), {0, 0, 0, 0}));
    // Patchbay's own mix is never rerouted or metered.
    set(Thru("", one, getpid()));
    CHECK(Eventually([&] { return Ends(play(), in); }));
    Levels("patchbay.default");
    play();
    CHECK((Levels("patchbay.default") == std::vector<int> {0, 0, 0, 0}));
    // Bad settings are refused as a whole.
    for (auto& bad : {Thru("70000", one, 0), Thru("-1", one, 0), Thru("0", "<integer>-1</integer>", 0), Thru("0", "<string>1</string>", 0),
             Thru("0", "<integer>4001</integer>", 0), Thru("0", one, -5)}) set(bad);
    std::string many = "0";
    for (int i = 0; i < 128; i++) many += " 0";
    set(Thru(many.c_str(), one, 0));
    usleep(50000);
    CHECK(Ends(play(), in));
    CHECK(Only() == dev);
}

static void RingTests()
{
    LoopbackRing r;
    std::vector<float> a(200), b(200, 9);
    for (int i = 0; i < 200; i++) a[size_t(i)] = float(i + 1);
    r.Read(0, b.data(), 100);
    for (float x : b) CHECK(x == 0);
    r.Write(LoopbackRing::Frames - 50, a.data(), 100); // wraps
    r.Read(LoopbackRing::Frames - 50, b.data(), 100);
    CHECK(a == b);
    r.Read(LoopbackRing::Frames, b.data(), 100); // half past the end
    CHECK(b[0] == a[100] && b[99] == a[199] && b[100] == 0 && b[199] == 0);
    r.Write(LoopbackRing::Frames + 500, a.data(), 100); // gap must not replay old audio
    r.Read(LoopbackRing::Frames, b.data(), 100);
    for (float x : b) CHECK(x == 0);
    r.Write(0, a.data(), 100); // timeline restarted
    r.Read(0, b.data(), 100);
    CHECK(a == b);
    r.Reset();
    r.Read(0, b.data(), 100);
    for (float x : b) CHECK(x == 0);
}

// coreaudiod may take its time over a change, refuse it, or be too late.
static void HeldChanges(AudioObjectID dev)
{
    auto set = [](const char* n) { SetXml(Item("patchbay.default", "Patchbay", n)); };
    auto waiting = [](size_t n) { return Eventually([n] { std::lock_guard l(mu); return held.size() == n; }); };
    holdChanges = true;
    set("<integer>8</integer>");
    CHECK(waiting(1));
    CHECK(HasChannels(dev, 6)); // nothing moves before coreaudiod agrees
    LoopChannels(dev, 6);
    Hal([&] { (*drv)->AbortDeviceConfigurationChange(drv, held[0].first, held[0].second, nullptr); });
    CHECK(HasChannels(dev, 6));
    set("<integer>8</integer>"); // asking again works
    CHECK(waiting(2));
    Hal([&] { (*drv)->PerformDeviceConfigurationChange(drv, held[1].first, held[1].second, nullptr); });
    CHECK(HasChannels(dev, 8));
    LoopChannels(dev, 8);
    // Only the last of several counts matters.
    set("<integer>10</integer>");
    set("<integer>6</integer>");
    CHECK(waiting(4));
    for (int i : {2, 3}) Hal([&] { (*drv)->PerformDeviceConfigurationChange(drv, held[i].first, held[i].second, nullptr); });
    CHECK(HasChannels(dev, 6));
    LoopChannels(dev, 6);

    // A device removed while it waits must not change: its sound may still be running.
    SetXml(Item("patchbay.default", "Patchbay", "<integer>6</integer>") + Item("patchbay.gone", "Gone", "<integer>2</integer>"));
    CHECK(Eventually([] { return Devices().size() == 2; }));
    const auto gone = Devices()[1];
    const auto stream = Get<AudioObjectID>(gone, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput)[0];
    CHECK(Client(gone, 1) == 0 && Start(gone) == 0);
    std::atomic<bool> stop {false};
    std::thread io([&] {
        std::vector<float> small(N * 2);
        for (int64_t t = 0; !stop; t += N) Io(gone, stream, kAudioServerPlugInIOOperationProcessOutput, double(t), small.data());
    });
    SetXml(Item("patchbay.default", "Patchbay", "<integer>6</integer>") + Item("patchbay.gone", "Gone", "<integer>64</integer>"));
    CHECK(waiting(5));
    set("<integer>6</integer>");
    CHECK(Eventually([] { return Devices().size() == 1; }));
    usleep(20000);
    stop = true;
    io.join();
    Hal([&] { (*drv)->PerformDeviceConfigurationChange(drv, held[4].first, held[4].second, nullptr); }); // too late, ignored
    holdChanges = false;
    CHECK(Only() == dev && HasChannels(dev, 6));
}

int main()
{
    signal(SIGALRM, [](int) { const char m[] = "FAILED: frozen\n"; write(1, m, sizeof m - 1); _exit(1); });
    alarm(40);
    RingTests();
    store = CFDictionaryCreateMutable(nullptr, 0, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    CHECK(!PatchbayDriverCreate(nullptr, kAudioServerPlugInDriverInterfaceUUID));
    drv = (AudioServerPlugInDriverRef)PatchbayDriverCreate(nullptr, kAudioServerPlugInTypeUUID);
    CHECK(drv);
    void* itf = nullptr;
    CHECK((*drv)->QueryInterface(drv, CFUUIDGetUUIDBytes(kAudioServerPlugInDriverInterfaceUUID), &itf) == 0);
    CHECK((*drv)->Initialize(drv, &host) == 0);

    CHECK(Devices().size() == 1);
    auto dev = Devices()[0];
    CHECK(Str(dev, kAudioObjectPropertyName) == "Patchbay");
    CHECK(Str(dev, kAudioDevicePropertyDeviceUID) == "patchbay.default");
    auto in = Get<AudioObjectID>(dev, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput);
    auto out = Get<AudioObjectID>(dev, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput);
    CHECK(in.size() == 1 && out.size() == 1);
    CHECK(Get<AudioValueRange>(dev, kAudioDevicePropertyAvailableNominalSampleRates).size() == 4);

    // Sample rate changes reach the device and both streams.
    for (Float64 rate : {44100., 96000., 48000.}) {
        AudioObjectPropertyAddress a = {kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal, 0};
        CHECK(Set(dev, a, sizeof rate, &rate) == 0);
        CHECK(Eventually([&] {
            if (Get<Float64>(dev, kAudioDevicePropertyNominalSampleRate)[0] != rate) return false;
            for (auto s : {in[0], out[0]})
                for (auto sel : {kAudioStreamPropertyVirtualFormat, kAudioStreamPropertyPhysicalFormat})
                    if (Get<AudioStreamBasicDescription>(s, sel)[0].mSampleRate != rate) return false;
            return true;
        }));
    }

    // The device clock advances at the nominal rate.
    CHECK(Client(dev, 1) == 0);
    CHECK(Start(dev) == 0);
    Float64 st;
    UInt64 ht, seed;
    CHECK((*drv)->GetZeroTimeStamp(drv, dev, 1, &st, &ht, &seed) == 0 && st == 0);

    // Audio loops back exactly, including across the ring's end.
    float w[N * 2], r[N * 2];
    for (int64_t t = 0; t < 200000; t += N) {
        for (UInt32 i = 0; i < N; i++) { w[i * 2] = Wave(t + i); w[i * 2 + 1] = -w[i * 2]; }
        Io(dev, out[0], kAudioServerPlugInIOOperationWriteMix, double(t), w);
        Io(dev, in[0], kAudioServerPlugInIOOperationReadInput, double(t), r);
        CHECK(!memcmp(w, r, sizeof w));
    }
    Io(dev, in[0], kAudioServerPlugInIOOperationReadInput, 300000, r);
    for (float x : r) CHECK(x == 0);

    CHECK(HasChannels(dev, 2));
    // A new channel count keeps the device, its streams, its apps and its running sound.
    const auto lists = listChanges.load();
    for (UInt32 n : {18u, 64u, 6u}) {
        SetXml(Item("patchbay.default", "Patchbay", ("<integer>" + std::to_string(n) + "</integer>").c_str()));
        CHECK(Eventually([&] { return HasChannels(Only(), n); }));
        CHECK(Only() == dev && listChanges == lists);
        CHECK(Get<AudioObjectID>(dev, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput) == in);
        CHECK(Get<AudioObjectID>(dev, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput) == out);
        CHECK(Get<UInt32>(dev, kAudioDevicePropertyDeviceIsRunning)[0] == 1);
        CHECK(Str(dev, kAudioDevicePropertyDeviceUID) == "patchbay.default" && Str(dev, kAudioObjectPropertyName) == "Patchbay");
        LoopChannels(dev, n); // as the same app as before
    }
    HeldChanges(dev);
    AudioObjectPropertyAddress ra = {kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal, 0};
    for (Float64 rate : {48000., 44100.}) {
        CHECK(Set(dev, ra, sizeof rate, &rate) == 0);
        CHECK(Eventually([&] { return Get<Float64>(dev, kAudioDevicePropertyNominalSampleRate)[0] == rate && HasChannels(dev, 6); }));
    }
    for (const char* bad : {"<integer>0</integer>", "<integer>-2</integer>", "<integer>3</integer>", "<integer>66</integer>",
             "<string>4</string>", "<real>4.5</real>", "<integer>4294967300</integer>", "<array/>"}) {
        SetXml(Item("patchbay.default", "Bad", bad));
    }
    usleep(100000);
    CHECK(HasChannels(dev, 6) && Str(dev, kAudioObjectPropertyName) == "Patchbay");
    // A list from an older version has no channel counts and means stereo.
    SetList("({uid=\"patchbay.default\";name=Patchbay;})");
    CHECK(Eventually([&] { return HasChannels(Only(), 2); }));
    dev = Devices()[0];
    CHECK(Get<Float64>(dev, kAudioDevicePropertyNominalSampleRate)[0] == 44100);
    in = Get<AudioObjectID>(dev, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput);
    out = Get<AudioObjectID>(dev, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput);
    CHECK(Client(dev, 1) == 0);
    CHECK(Start(dev) == 0);

    PassThruTests();
    SetList("({uid=\"patchbay.default\";name=Patchbay;})");
    CHECK(Eventually([&] { return HasChannels(Only(), 2); }));
    dev = Devices()[0];
    in = Get<AudioObjectID>(dev, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput);
    out = Get<AudioObjectID>(dev, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput);
    CHECK(Client(dev, 1) == 0);
    CHECK(Start(dev) == 0);

    // Malformed lists are ignored.
    for (const char* bad : {"{a=1;}", "(x)", "({uid=\"other.1\";name=N;})", "({uid=\"patchbay.1\";name=\"\";})",
             "({uid=\"patchbay.1\";name=A;},{uid=\"patchbay.1\";name=B;})"}) {
        SetList(bad);
    }
    std::string many = "(";
    for (int i = 0; i < 17; i++) many += (i ? "," : "") + std::string("{uid=\"patchbay.") + std::to_string(i) + "\";name=N;}";
    SetList((many + ")").c_str());
    usleep(100000);
    CHECK(Devices().size() == 1 && Str(Devices()[0], kAudioObjectPropertyName) == "Patchbay");

    // Add and rename; the existing device keeps its identity and running IO.
    CHECK(SetList("({uid=\"patchbay.default\";name=\"Calls\";},{uid=\"patchbay.b\";name=\"M\\U00fasica\";})") == 0);
    CHECK(Eventually([] { return Devices().size() == 2 && nameChanges > 0; }));
    CHECK(Devices()[0] == dev && Str(dev, kAudioObjectPropertyName) == "Calls");
    CHECK(Str(Devices()[1], kAudioObjectPropertyName) == "Música");
    CHECK(listChanges > 0);

    // Devices come and go while another thread is doing IO.
    std::atomic<bool> stop {false};
    std::thread io([&] {
        std::vector<float> a, b;
        for (int64_t t = 0; !stop; t += N) {
            std::lock_guard gate(ioGate);
            const auto f = Get<AudioStreamBasicDescription>(out[0], kAudioStreamPropertyVirtualFormat);
            if (!f.empty()) a.assign(N * f[0].mChannelsPerFrame, 0), b = a; // else it is gone, as apps may notice late
            Io(dev, out[0], kAudioServerPlugInIOOperationProcessOutput, double(t), a.data());
            Io(dev, out[0], kAudioServerPlugInIOOperationWriteMix, double(t), a.data());
            Io(dev, in[0], kAudioServerPlugInIOOperationReadInput, double(t), b.data());
        }
    });
    for (int i = 0; i < 40; i++) {
        SetList(i % 2 ? "({uid=\"patchbay.default\";name=A;})" : "({uid=\"patchbay.default\";name=A;thru=();})");
        Levels("patchbay.default");
        usleep(1000);
    }
    for (int i = 0; i < 40; i++) {
        SetXml(Item("patchbay.default", "A", i % 2 ? "<integer>64</integer>" : "<integer>4</integer>"));
        for (auto d : Devices()) Str(d, kAudioObjectPropertyName);
        usleep(3000);
    }
    for (int i = 0; i < 60; i++) {
        SetList(i % 2 ? "({uid=\"patchbay.default\";name=A;})" : "({uid=\"patchbay.c\";name=C;})");
        Levels("patchbay.c");
        for (auto d : Devices()) Str(d, kAudioObjectPropertyName);
        usleep(3000);
    }
    stop = true;
    io.join();

    SetXml(Item("patchbay.z", "Last", "<integer>18</integer>"));
    CHECK(Eventually([] {
        std::lock_guard l(mu);
        auto v = CFArrayRef(CFDictionaryGetValue(store, CFSTR("devices")));
        return v && CFArrayGetCount(v) == 1 &&
               CFEqual(CFDictionaryGetValue(CFDictionaryRef(CFArrayGetValueAtIndex(v, 0)), CFSTR("name")), CFSTR("Last"));
    }));
    CHECK(Devices().size() == 1 && Str(Devices()[0], kAudioDevicePropertyDeviceUID) == "patchbay.z");
    CHECK(HasChannels(Devices()[0], 18));
    LoopChannels(Devices()[0], 18);
    printf("all driver checks passed\n");
    fflush(stdout);
    _exit(0); // simulated coreaudiod work may still be running
}
