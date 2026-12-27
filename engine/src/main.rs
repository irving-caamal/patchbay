//! Patchbay's audio process. It outlives the window and is controlled with one
//! JSON object per line over a Unix socket; every request returns the status.
mod apps;
mod hal;
mod mixer;

use hal::driver::{self, Virtual};
use hal::{Aggregate, BufferList, Io, MicAccess, Tap};
use mixer::{limit, Channel, Input, Mixer, Out, Shared, Strip, Wire, CHANNELS, WIRES};
#[cfg(feature = "test-recording")]
use mixer::CAPTURE_SAMPLES;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ffi::c_void;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FALLBACK_PREFIX: &str = "BlackHole";

const MAX_DEVICES: usize = 16;
const MAX_SOURCES: usize = 8;
const MAX_MONITORS: usize = 4;
const MAX_CHANNELS: u32 = 64;
/// Rebuild audio whose device has stopped asking for sound for this long.
const STALLED: Duration = Duration::from_secs(5);

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
enum Kind {
    App,
    Mic,
    /// What other apps play to the virtual device. The driver routes it, even while audio is off here.
    Pass,
    /// An output device that plays what the virtual device delivers.
    Monitor,
}

/// One app or microphone feeding a device, or one monitor playing it.
#[derive(Serialize, Deserialize, Clone)]
struct Source {
    /// Never reused within a device, so it always names the same strip.
    id: u32,
    kind: Kind,
    /// App bundle path, or UID of the microphone or output.
    target: String,
    /// Last known name, for when the app or microphone is not there.
    name: String,
    on: bool,
    gain: f32,
    /// Which channels go where. Files from before single channels have pairs in `wires` instead.
    #[serde(rename = "links", default = "stereo")]
    wires: Vec<Wire>,
}

fn stereo() -> Vec<Wire> {
    vec![[0, 0], [1, 1]]
}

/// Duplicates are dropped, because they would double the volume.
fn check_wires(wires: Vec<Wire>) -> Result<Vec<Wire>, String> {
    let mut out: Vec<Wire> = vec![];
    for w in wires {
        if w.iter().any(|p| *p as usize >= CHANNELS) {
            return Err("Those channels do not exist".into());
        }
        if !out.contains(&w) {
            out.push(w);
        }
    }
    if out.len() > WIRES {
        return Err(format!("One source or monitor can have up to {WIRES} cables"));
    }
    Ok(out)
}

/// What the user chose for one virtual device. Saved between runs.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Route {
    /// Never restored as on: audio only starts when the user asks for it.
    #[serde(skip)]
    running: bool,
    next_id: u32,
    sources: Vec<Source>,
    /// Whether Pass-Thru was added once. After that it is the user's to remove.
    pass_added: bool,
}

/// Every channel to the same channel.
fn straight(channels: u32) -> Vec<Wire> {
    (0..channels.min(CHANNELS as u32) as u8).map(|c| [c, c]).collect()
}

impl Route {
    /// Devices always passed sound through before it could be changed, so each starts with it.
    fn ensure_pass(&mut self, channels: u32) -> bool {
        if std::mem::replace(&mut self.pass_added, true) {
            return false;
        }
        if self.add(Kind::Pass, "pass".into(), "Pass-Thru".into(), channels).is_ok() {
            let s = self.sources.pop().unwrap();
            self.sources.insert(0, s);
        }
        true
    }
    /// Pass-Thru has as many channels as the device. New ones go straight across.
    fn resize_pass(&mut self, before: u32, now: u32) {
        for s in self.sources.iter_mut().filter(|s| s.kind == Kind::Pass) {
            s.wires.retain(|w| w.iter().all(|c| u32::from(*c) < now));
            s.wires.extend(straight(now).into_iter().skip(before as usize));
        }
    }
    /// What the driver should do with sound from apps: its wires and volume.
    fn thru(&self) -> (Vec<u16>, u32) {
        match self.sources.iter().find(|s| s.kind == Kind::Pass) {
            Some(s) => (s.wires.iter().map(|w| u16::from(w[0]) << 8 | u16::from(w[1])).collect(), if s.on { (s.gain * 1000.0).round() as u32 } else { 0 }),
            None => (vec![], 0),
        }
    }
    /// `channels` is the device's channel count.
    fn add(&mut self, kind: Kind, target: String, name: String, channels: u32) -> Result<u32, String> {
        if target.is_empty() {
            return Err("Choose an app, microphone or output".into());
        }
        if self.sources.iter().any(|s| s.kind == kind && s.target == target) {
            return Err(format!("{name} is already in this device"));
        }
        let monitor = kind == Kind::Monitor;
        let (max, what) = if monitor { (MAX_MONITORS, "monitors") } else { (MAX_SOURCES, "apps and microphones") };
        if kind != Kind::Pass && self.sources.iter().filter(|s| s.kind != Kind::Pass && (s.kind == Kind::Monitor) == monitor).count() >= max {
            return Err(format!("A device can have up to {max} {what}"));
        }
        let id = self.next_id;
        self.next_id += 1;
        // Monitors start off: with speakers, a live microphone could feed back.
        self.sources.push(Source { id, kind, target, name, on: !monitor, gain: 1.0, wires: if kind == Kind::Pass { straight(channels) } else { stereo() } });
        Ok(id)
    }
}

/// Reads saved settings, including the first format with one app and one microphone.
/// Reads the settings. A file that makes no sense is kept aside instead of being overwritten.
fn open_routes(file: &std::path::Path) -> HashMap<String, Route> {
    let Ok(bytes) = std::fs::read(file) else { return HashMap::new() };
    load_routes(&bytes).unwrap_or_else(|| {
        let aside = file.with_extension("damaged.json");
        eprintln!("could not read the settings; keeping them as {}", aside.display());
        let _ = std::fs::rename(file, aside);
        HashMap::new()
    })
}

fn load_routes(bytes: &[u8]) -> Option<HashMap<String, Route>> {
    let saved = serde_json::from_slice::<HashMap<String, Value>>(bytes).ok()?;
    let mut routes = HashMap::new();
    for (uid, mut v) in saved {
        for s in v.get_mut("sources").and_then(Value::as_array_mut).into_iter().flatten() {
            let Ok(pairs) = serde_json::from_value::<Vec<Wire>>(s["wires"].clone()) else { continue };
            if s.get("links").is_none() {
                let links: Vec<_> = pairs.iter().filter(|p| p.iter().all(|c| *c < 32)).flat_map(|[a, b]| [[a * 2, b * 2], [a * 2 + 1, b * 2 + 1]]).collect();
                s["links"] = json!(links);
            }
        }
        let mut r: Route = serde_json::from_value(v.clone()).unwrap_or_default();
        if v.get("sources").is_none() {
            for (kind, key) in [(Kind::App, "app"), (Kind::Mic, "mic")] {
                let target = v[key].as_str().unwrap_or_default().to_string();
                let name = target.rsplit('/').next().unwrap_or_default().trim_end_matches(".app").to_string();
                if r.add(kind, target, name, 2).is_ok() {
                    let s = r.sources.last_mut().unwrap();
                    s.on = v[format!("{key}_on")].as_bool().unwrap_or(true);
                    s.gain = v[format!("{key}_gain")].as_f64().unwrap_or(1.0) as f32;
                }
            }
        }
        routes.insert(uid, r);
    }
    Some(routes)
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Request {
    /// The virtual device that the settings below apply to.
    device: Option<String>,
    running: Option<bool>,
    /// Add a source to `device`.
    add: Option<NewSource>,
    /// The source that `on`, `gain` and `remove_source` apply to.
    source: Option<u32>,
    on: Option<bool>,
    gain: Option<f32>,
    wires: Option<Vec<Wire>>,
    remove_source: bool,
    /// Tests only: record this many seconds of what the virtual device delivers.
    #[cfg(feature = "test-recording")]
    capture: Option<Capture>,
    /// Name of a new device.
    create: Option<String>,
    /// New name for `device`.
    rename: Option<String>,
    /// New channel count for `device`.
    channels: Option<u32>,
    /// Remove `device`.
    remove: bool,
    quit: bool,
}

#[derive(Deserialize)]
struct NewSource {
    kind: Kind,
    target: String,
}

#[cfg(feature = "test-recording")]
#[derive(Deserialize)]
struct Capture {
    path: String,
    seconds: f64,
    /// Channel pair to record.
    #[serde(default)]
    pair: usize,
}

/// What the control loop last saw for one device.
#[derive(Serialize, Clone, Default)]
struct Health {
    active: bool,
    error: Option<String>,
    note: Option<String>,
    sample_rate: f64,
    /// Problems with single sources, by source id.
    #[serde(skip)]
    source_notes: HashMap<u32, String>,
    /// Ids of the monitors that are playing.
    #[serde(skip)]
    monitoring: Vec<u32>,
}

#[derive(Serialize, Clone, Default)]
struct Snapshot {
    /// Whether our own driver is installed. Without it BlackHole is the only device.
    driver: bool,
    apps: Vec<apps::App>,
    mics: Vec<Value>,
    outputs: Vec<Value>,
    #[serde(skip)]
    devices: Vec<Virtual>,
    #[serde(skip)]
    health: HashMap<String, Health>,
}

struct State {
    file: PathBuf,
    routes: Mutex<HashMap<String, Route>>,
    shared: Mutex<HashMap<String, Arc<Shared>>>,
    strips: Mutex<HashMap<(String, u32), Arc<Strip>>>,
    snap: Mutex<Snapshot>,
    /// Levels of the sound apps play to each device, and when a window last asked.
    pass_levels: Mutex<HashMap<String, Vec<f32>>>,
    asked_at: Mutex<Instant>,
    /// Serializes read-modify-write of the driver's device list.
    editing: Mutex<()>,
}

impl State {
    fn shared(&self, uid: &str) -> Arc<Shared> {
        self.shared.lock().unwrap().entry(uid.into()).or_insert_with(|| Arc::new(Shared::new())).clone()
    }
    /// The live controls of a source, set to its saved values when first used.
    fn strip(&self, uid: &str, src: &Source) -> Arc<Strip> {
        let new = || {
            let s = Strip::new();
            s.on.store(src.on, Relaxed);
            s.set_gain(src.gain);
            s.set_wires(&src.wires);
            Arc::new(s)
        };
        self.strips.lock().unwrap().entry((uid.into(), src.id)).or_insert_with(new).clone()
    }
    fn save(&self) {
        let json = serde_json::to_vec_pretty(&*self.routes.lock().unwrap()).unwrap();
        // Replace in one step so that a crash cannot leave half a file.
        let tmp = self.file.with_extension("tmp");
        if let Err(e) = std::fs::write(&tmp, json).and_then(|_| std::fs::rename(&tmp, &self.file)) {
            eprintln!("could not save settings: {e}");
        }
    }
}

/// What the running audio graph was built from; a difference means rebuild.
#[derive(PartialEq, Clone, Debug)]
struct Plan {
    output_uid: String,
    output_inputs: usize,
    output_channels: usize,
    /// Source id, device UID and number of input streams and channels.
    mics: Vec<(u32, String, usize, usize)>,
    /// Source id and app. Their processes may change without a rebuild.
    apps: Vec<(u32, String)>,
}

struct Context {
    shared: Arc<Shared>,
    mixer: Mixer,
    next_time: Option<f64>,
}

unsafe fn input<'a>(list: *const BufferList, i: usize) -> Option<Input<'a>> {
    let b = BufferList::get(list, i)?;
    Some(Input { data: std::slice::from_raw_parts(b.data, b.bytes as usize / 4), channels: b.channels as usize })
}

unsafe extern "C" fn io_proc(_: hal::Id, _: *const c_void, inp: *const BufferList, time: *const f64, out: *mut BufferList, _: *const c_void, client: *mut c_void) -> i32 {
    let c = &mut *client.cast::<Context>();
    let Some(first) = BufferList::get(out, 0) else { return 0 };
    for i in 1..(*out).count as usize {
        if let Some(b) = BufferList::get(out, i) {
            std::ptr::write_bytes(b.data.cast::<u8>(), 0, b.bytes as usize);
        }
    }
    let ch = first.channels as usize;
    let data = std::slice::from_raw_parts_mut(first.data, first.bytes as usize / 4);
    let frames = data.len() / ch.max(1);
    if !time.is_null() {
        let t = *time; // AudioTimeStamp starts with mSampleTime
        if c.next_time.is_some_and(|n| (n - t).abs() > 0.5) {
            c.shared.discontinuities.fetch_add(1, Relaxed);
        }
        c.next_time = Some(t + frames as f64);
    }
    c.mixer.process(&c.shared, |i| input(inp, i), input(inp, 0), data, ch);
    c.shared.callbacks.fetch_add(1, Relaxed);
    0
}

/// Fields drop in order: IO stops before its device, and the device before the taps.
struct Graph {
    _io: Io<Context>,
    device: Aggregate,
    taps: Vec<Tap>,
    pulse: Pulse,
}

/// Notices when audio callbacks stop, for example because macOS restarted its audio system.
struct Pulse {
    shared: Arc<Shared>,
    /// Callback count when it last changed, and when that was.
    seen: (u64, Instant),
}

impl Pulse {
    fn new(shared: Arc<Shared>) -> Pulse {
        let seen = (shared.callbacks.load(Relaxed), Instant::now());
        Pulse { shared, seen }
    }
    fn stopped(&mut self) -> bool {
        let n = self.shared.callbacks.load(Relaxed);
        if n != self.seen.0 {
            self.seen = (n, Instant::now());
        }
        self.seen.1.elapsed() > STALLED
    }
}

impl Graph {
    fn build(plan: &Plan, processes: &[Vec<hal::Id>], shared: &Arc<Shared>, strip: impl Fn(u32) -> Option<Arc<Strip>>) -> Result<Graph, String> {
        let taps = processes.iter().map(|p| Tap::new(p)).collect::<Result<Vec<_>, _>>()?;
        let mut subs = vec![json!({"uid": plan.output_uid})];
        subs.extend(plan.mics.iter().map(|m| json!({"uid": m.1, "drift": 1})));
        let tap_list: Vec<Value> = taps.iter().map(|t| json!({"uid": t.uid, "drift": 1})).collect();
        // The virtual device is the clock; Core Audio resamples the others to it.
        let device = Aggregate::new(&json!({
            "uid": format!("mix.{}.{}", std::process::id(), plan.output_uid),
            "name": "Patchbay Mix",
            "private": 1, "stacked": 0, "tapautostart": 0,
            "master": plan.output_uid,
            "subdevices": subs,
            "taps": tap_list,
        }))?;
        // Inputs arrive in this order: the virtual device, each microphone, each app.
        let mut next = plan.output_inputs;
        let mut channels = vec![];
        let sources = plan.mics.iter().map(|m| (m.0, m.2)).chain(plan.apps.iter().map(|a| (a.0, 1)));
        for (id, streams) in sources {
            if let Some(s) = strip(id) {
                s.clear();
                channels.push(Channel::new(s, next, streams));
            }
            next += streams;
        }
        let expected = next;
        let deadline = Instant::now() + Duration::from_secs(3);
        while hal::input_streams(device.id) < expected {
            if Instant::now() > deadline {
                return Err(format!("The mix device has {} of {expected} inputs", hal::input_streams(device.id)));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let ctx = Context {
            shared: shared.clone(),
            mixer: Mixer { channels },
            next_time: None,
        };
        let io = unsafe { Io::start(device.id, io_proc, ctx)? };
        Ok(Graph { _io: io, device, taps, pulse: Pulse::new(shared.clone()) })
    }
}

/// What a running monitor was built from.
#[derive(PartialEq, Clone, Debug)]
struct MonitorPlan {
    device_uid: String,
    device_inputs: usize,
    output_uid: String,
    output_inputs: usize,
    output_streams: usize,
    device_channels: usize,
    output_channels: usize,
}

struct MonitorContext {
    shared: Arc<Shared>,
    channel: Channel,
    /// Streams of the output device. The rest belong to the virtual device and must stay silent.
    streams: usize,
    next_time: Option<f64>,
}

unsafe extern "C" fn monitor_proc(_: hal::Id, _: *const c_void, inp: *const BufferList, time: *const f64, out: *mut BufferList, _: *const c_void, client: *mut c_void) -> i32 {
    let c = &mut *client.cast::<MonitorContext>();
    if out.is_null() {
        return 0;
    }
    let mut frames = 0;
    for i in 0..(*out).count as usize {
        if let Some(b) = BufferList::get(out, i) {
            std::ptr::write_bytes(b.data.cast::<u8>(), 0, b.bytes as usize);
            if i == 0 && b.channels > 0 {
                frames = b.bytes as usize / 4 / b.channels as usize;
            }
        }
    }
    if !time.is_null() {
        let t = *time;
        if c.next_time.is_some_and(|n| (n - t).abs() > 0.5) {
            c.shared.discontinuities.fetch_add(1, Relaxed);
        }
        c.next_time = Some(t + frames as f64);
    }
    // Some interfaces give every channel its own stream.
    let streams = c.streams;
    let find = |mut channel: usize| {
        for i in 0..streams {
            let b = BufferList::get(out, i)?;
            let n = b.channels as usize;
            if channel < n {
                return Out::new(b.data, b.bytes as usize / 4, channel, n);
            }
            channel -= n;
        }
        None
    };
    c.channel.mix(&|i| input(inp, i), frames, &find);
    for i in 0..streams {
        if let Some(b) = BufferList::get(out, i) {
            limit(std::slice::from_raw_parts_mut(b.data, b.bytes as usize / 4));
        }
    }
    c.shared.callbacks.fetch_add(1, Relaxed);
    0
}

/// Plays a virtual device to an output. Separate from the mix, so it can never interrupt it.
struct MonitorGraph {
    _io: Io<MonitorContext>,
    _device: Aggregate,
    pulse: Pulse,
}

impl MonitorGraph {
    fn build(plan: &MonitorPlan, shared: Arc<Shared>, strip: Arc<Strip>) -> Result<MonitorGraph, String> {
        // The output is the clock, so it is never resampled or changed.
        let device = Aggregate::new(&json!({
            "uid": format!("monitor.{}.{}.{}", std::process::id(), plan.device_uid, plan.output_uid),
            "name": "Patchbay Monitor",
            "private": 1, "stacked": 0,
            "master": plan.output_uid,
            "subdevices": [{"uid": plan.output_uid}, {"uid": plan.device_uid, "drift": 1}],
        }))?;
        let expected = plan.output_inputs + plan.device_inputs;
        let deadline = Instant::now() + Duration::from_secs(3);
        while hal::input_streams(device.id) < expected {
            if Instant::now() > deadline {
                return Err("The output did not become ready".into());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        strip.clear();
        let ctx = MonitorContext {
            shared: shared.clone(),
            channel: Channel::new(strip, plan.output_inputs, plan.device_inputs),
            streams: plan.output_streams,
            next_time: None,
        };
        let io = unsafe { Io::start(device.id, monitor_proc, ctx)? };
        Ok(MonitorGraph { _io: io, _device: device, pulse: Pulse::new(shared) })
    }
}

/// Key of a monitor's counters in `State::shared`.
fn monitor_key(uid: &str, id: u32) -> String {
    format!("{uid}#{id}")
}

/// Starts, stops and repairs the monitors of one device whose mix is running.
fn update_monitors(
    state: &State,
    uid: &str,
    route: &Route,
    devices: &[hal::Device],
    h: &mut Health,
    monitors: &mut HashMap<(String, u32), (MonitorPlan, MonitorGraph)>,
    asked: &mut bool,
) {
    let wanted: Vec<&Source> = route.sources.iter().filter(|s| s.kind == Kind::Monitor && s.on && h.active).collect();
    monitors.retain(|(u, id), _| u != uid || wanted.iter().any(|s| s.id == *id));
    for s in route.sources.iter().filter(|s| s.kind == Kind::Monitor && !wanted.iter().any(|w| w.id == s.id)) {
        state.strip(uid, s).clear();
    }
    let Some(dev) = devices.iter().find(|d| d.uid == uid) else { return };
    for s in wanted {
        let key = (uid.to_string(), s.id);
        let out = devices.iter().find(|d| d.uid == s.target && d.outputs > 0);
        let plan = match (mic_note(asked), out) {
            (Some(n), _) => Err(n),
            (None, None) => Err("Disconnected. It will play again when it returns."),
            (None, Some(o)) => Ok(MonitorPlan {
                device_uid: uid.into(),
                device_inputs: dev.inputs,
                output_uid: o.uid.clone(),
                output_inputs: o.inputs,
                output_streams: o.outputs,
                device_channels: dev.out_channels,
                output_channels: o.out_channels,
            }),
        };
        let plan = match plan {
            Ok(p) => p,
            Err(n) => {
                monitors.remove(&key);
                state.strip(uid, s).clear();
                h.source_notes.insert(s.id, n.into());
                continue;
            }
        };
        let keep = monitors.get_mut(&key).is_some_and(|(p, g)| *p == plan && !g.pulse.stopped());
        if !keep {
            monitors.remove(&key); // stop the old one first
            match MonitorGraph::build(&plan, state.shared(&monitor_key(uid, s.id)), state.strip(uid, s)) {
                Ok(g) => {
                    eprintln!("monitoring {plan:?}");
                    monitors.insert(key, (plan, g));
                }
                Err(e) => {
                    eprintln!("{uid}: monitor: {e}");
                    h.source_notes.insert(s.id, e);
                    continue;
                }
            }
        }
        h.monitoring.push(s.id);
    }
}

/// Reading a virtual device counts as using a microphone, so monitors need this too.
fn mic_note(asked: &mut bool) -> Option<&'static str> {
    match hal::mic_access() {
        MicAccess::Allowed => None,
        MicAccess::Denied => Some("Microphone access is off. Allow it in System Settings, Privacy & Security."),
        MicAccess::NotAsked => {
            if !std::mem::replace(asked, true) {
                hal::request_mic_access();
            }
            Some("Waiting for you to allow microphone access.")
        }
    }
}

/// Whether macOS has settled if we may capture sound from apps.
#[derive(Clone, Copy, PartialEq, Debug)]
enum CaptureAccess {
    NotAsked,
    Asking,
    Settled,
}

static CAPTURE_ACCESS: Mutex<CaptureAccess> = Mutex::new(CaptureAccess::NotAsked);

/// macOS cannot tell us whether app capture is allowed; it asks when a capture first starts, and
/// holds that start until answered. Any other request about the held device waits too, even
/// listing the devices, so the first capture is made by a separate process.
fn capture_note(processes: &[hal::Id]) -> Option<&'static str> {
    let mut access = CAPTURE_ACCESS.lock().unwrap();
    if *access == CaptureAccess::NotAsked && !processes.is_empty() {
        *access = CaptureAccess::Asking;
        let ids: Vec<String> = processes.iter().map(|p| p.to_string()).collect();
        std::thread::spawn(move || {
            let done = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg(ASK).args(ids).status());
            let ok = done.is_ok_and(|s| s.success());
            if !ok {
                // The app may just have closed: ask again with the next one, but not at once.
                eprintln!("the first app capture failed");
                std::thread::sleep(Duration::from_secs(5));
            }
            *CAPTURE_ACCESS.lock().unwrap() = if ok { CaptureAccess::Settled } else { CaptureAccess::NotAsked };
        });
    }
    (*access != CaptureAccess::Settled).then_some("Waiting for you to allow audio capture.")
}

/// Tells this program to make one capture, so that macOS asks about it, and exit.
const ASK: &str = "--ask-for-app-capture";

/// The separate process of `capture_note`. Never outlives the engine that started it.
fn ask_for_capture(processes: &[hal::Id]) -> i32 {
    let parent = std::os::unix::process::parent_id();
    std::thread::spawn(move || loop {
        if std::os::unix::process::parent_id() != parent {
            std::process::exit(1);
        }
        std::thread::sleep(Duration::from_millis(200));
    });
    match try_capture(processes) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("asking to capture apps: {e}");
            1
        }
    }
}

/// Captures from the processes and throws the sound away.
fn try_capture(processes: &[hal::Id]) -> Result<(), String> {
    unsafe extern "C" fn ignore(_: hal::Id, _: *const c_void, _: *const BufferList, _: *const f64, _: *mut BufferList, _: *const c_void, _: *mut c_void) -> i32 {
        0
    }
    let tap = Tap::new(processes)?;
    let device = Aggregate::new(&json!({
        "uid": format!("ask.{}", std::process::id()),
        "name": "Patchbay Capture",
        "private": 1, "stacked": 0, "tapautostart": 0,
        "taps": [{"uid": tap.uid}],
    }))?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while hal::input_streams(device.id) == 0 {
        if Instant::now() > deadline {
            return Err("The capture did not become ready".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _io = unsafe { Io::start(device.id, ignore, ())? };
    Ok(())
}

/// Devices to offer: ours if the driver is installed, otherwise BlackHole.
fn virtual_devices(devices: &[hal::Device]) -> (bool, Vec<Virtual>) {
    match driver::list() {
        Some(v) => (true, v),
        None => (
            false,
            devices
                .iter()
                .filter(|d| d.name.starts_with(FALLBACK_PREFIX) && !d.aggregate)
                .map(|d| Virtual { uid: d.uid.clone(), name: d.name.clone(), channels: Some(d.out_channels as u32), ..Default::default() })
                .collect(),
        ),
    }
}

/// Owns the audio graphs. Re-checks once a second so that devices and apps can come and go.
fn control(state: Arc<State>, wake: Receiver<()>) {
    let mut graphs: HashMap<String, (Plan, Graph)> = HashMap::new();
    let mut monitors = HashMap::new();
    let mut asked = false;
    loop {
        let devices = hal::devices();
        let app_list = apps::list();
        let (driver, virtuals) = virtual_devices(&devices);
        if driver {
            follow_pass(&state, &virtuals);
        }
        let ours = |d: &hal::Device| d.aggregate || d.uid.starts_with("patchbay.") || virtuals.iter().any(|v| v.uid == d.uid);
        let outputs = devices
            .iter()
            .filter(|d| d.outputs > 0 && !ours(d))
            .map(|d| json!({"uid": d.uid, "name": d.name, "channels": d.out_channels, "virtual": d.is_virtual}))
            .collect();
        let mics = devices
            .iter()
            .filter(|d| d.inputs > 0 && !ours(d))
            .map(|d| json!({"uid": d.uid, "name": d.name, "channels": d.in_channels}))
            .collect();
        let routes = state.routes.lock().unwrap().clone();
        let mut health = HashMap::new();
        monitors.retain(|(uid, _), _| virtuals.iter().any(|v| v.uid == *uid));
        graphs.retain(|uid, _| virtuals.iter().any(|v| v.uid == *uid));
        for v in &virtuals {
            let route = routes.get(&v.uid).cloned().unwrap_or_default();
            let mut h = Health::default();
            let mut plan = None;
            let mut processes = vec![];
            if route.running {
                if hal::mic_access() == MicAccess::NotAsked {
                    // Starting now would make macOS hold our start, and every request to our
                    // driver, until the question is answered. Pass-Thru works meanwhile.
                    h.note = mic_note(&mut asked).map(Into::into);
                } else if let Some(out) = devices.iter().find(|d| d.uid == v.uid) {
                    let p;
                    (p, processes) = make_plan(&route, out, &devices, &app_list, &mut h.source_notes, &mut asked);
                    plan = Some(p);
                } else {
                    h.note = Some("Waiting for macOS to add this device.".into());
                }
            }
            if graphs.get_mut(&v.uid).is_some_and(|(_, g)| g.pulse.stopped()) {
                eprintln!("{}: audio stopped, restarting", v.uid);
                graphs.remove(&v.uid);
            }
            if graphs.get(&v.uid).map(|g| &g.0) == plan.as_ref() {
                if let Some((_, g)) = graphs.get_mut(&v.uid) {
                    for (tap, p) in g.taps.iter_mut().zip(&processes) {
                        if let Err(e) = tap.set_processes(p) {
                            eprintln!("{}: {e}", v.uid);
                            h.error = Some(e);
                        }
                    }
                }
            } else {
                graphs.remove(&v.uid); // stop the old graph before starting its replacement
                let shared = state.shared(&v.uid);
                shared.clear_meters();
                for s in &route.sources {
                    state.strip(&v.uid, s).clear();
                }
                if let Some(p) = plan {
                    let strip = |id| route.sources.iter().find(|s| s.id == id).map(|s| state.strip(&v.uid, s));
                    match Graph::build(&p, &processes, &shared, strip) {
                        Ok(g) => {
                            eprintln!("started {p:?}");
                            graphs.insert(v.uid.clone(), (p, g));
                        }
                        Err(e) => {
                            eprintln!("{}: {e}", v.uid);
                            h.error = Some(e)
                        }
                    }
                }
            }
            if let Some(g) = graphs.get(&v.uid) {
                h.active = true;
                h.sample_rate = hal::sample_rate(g.1.device.id);
            }
            health.insert(v.uid.clone(), h);
        }
        // Every mix first: a Bluetooth output can take seconds to start.
        for v in &virtuals {
            if let (Some(route), Some(h)) = (routes.get(&v.uid), health.get_mut(&v.uid)) {
                update_monitors(&state, &v.uid, route, &devices, h, &mut monitors, &mut asked);
            }
        }
        {
            // The list may have been edited while graphs were being built.
            let _editing = state.editing.lock().unwrap();
            let devices = if driver { driver::list().unwrap_or(virtuals) } else { virtuals };
            *state.snap.lock().unwrap() = Snapshot { driver, apps: app_list, mics, outputs, devices, health };
        }
        match wake.recv_timeout(Duration::from_secs(1)) {
            Err(RecvTimeoutError::Disconnected) => return,
            _ => while wake.try_recv().is_ok() {},
        }
    }
}

/// Gives new devices their Pass-Thru, and repeats the routing if the driver lost or never had it.
fn follow_pass(state: &State, virtuals: &[Virtual]) {
    let (mut added, mut wrong) = (false, false);
    {
        let mut routes = state.routes.lock().unwrap();
        for v in virtuals {
            let r = routes.entry(v.uid.clone()).or_default();
            added |= r.ensure_pass(v.channels.unwrap_or(2));
            wrong |= with_thru(v, r) != *v;
        }
    }
    if added {
        state.save();
    }
    if wrong {
        if let Err(e) = edit_devices(state, |_| Ok(())) {
            eprintln!("pass-thru: {e}");
        }
    }
}

/// The driver's entry for a device with the routing it should have. Older drivers have none.
fn with_thru(v: &Virtual, r: &Route) -> Virtual {
    if v.thru.is_none() {
        return v.clone();
    }
    let (thru, gain) = r.thru();
    Virtual { thru: Some(thru), gain: Some(gain), own: Some(std::process::id()), ..v.clone() }
}

/// Reads the levels of sound from apps, only while a window shows them.
fn watch_levels(state: Arc<State>) {
    loop {
        std::thread::sleep(Duration::from_millis(100));
        let routed = state.snap.lock().unwrap().devices.iter().any(|d| d.thru.is_some());
        if !routed || state.asked_at.lock().unwrap().elapsed() > Duration::from_secs(1) {
            state.pass_levels.lock().unwrap().clear();
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        let now = driver::levels().unwrap_or_default();
        let mut shown = state.pass_levels.lock().unwrap();
        shown.retain(|uid, _| now.contains_key(uid));
        for (uid, levels) in now {
            let old = shown.entry(uid).or_default();
            old.resize(levels.len(), 0.0);
            for (o, l) in old.iter_mut().zip(levels) {
                *o = (l as f32 / 1000.0).max(*o * 0.75);
            }
        }
    }
}

/// Returns the plan and, for each of its apps, the processes to capture.
fn make_plan(
    route: &Route,
    out: &hal::Device,
    devices: &[hal::Device],
    app_list: &[apps::App],
    notes: &mut HashMap<u32, String>,
    asked: &mut bool,
) -> (Plan, Vec<Vec<hal::Id>>) {
    let mut plan = Plan { output_uid: out.uid.clone(), output_inputs: out.inputs, output_channels: out.out_channels, mics: vec![], apps: vec![] };
    let mut processes = vec![];
    for s in &route.sources {
        let note = match s.kind {
            Kind::App => {
                let found = app_list.iter().find(|a| a.key == s.target).map_or(vec![], |a| a.processes.clone());
                let closed = found.is_empty().then_some("Waiting for the app to open and play sound.");
                let waiting = capture_note(&found);
                if waiting.is_none() {
                    // A closed app keeps its place, so that opening it does not restart the mix.
                    plan.apps.push((s.id, s.target.clone()));
                    processes.push(found);
                }
                closed.or(waiting)
            }
            Kind::Monitor | Kind::Pass => continue,
            Kind::Mic => match (mic_note(asked), devices.iter().find(|d| d.uid == s.target && d.inputs > 0)) {
                (Some(n), _) => Some(n),
                (_, None) => Some("Disconnected. It will rejoin when it returns."),
                (_, Some(d)) => {
                    plan.mics.push((s.id, d.uid.clone(), d.inputs, d.in_channels));
                    None
                }
            },
        };
        if let Some(n) = note {
            notes.insert(s.id, n.into());
        }
    }
    (plan, processes)
}

#[cfg(feature = "test-recording")]
fn capture(c: &Capture, shared: &Shared, rate: f64) -> Result<(), String> {
    let samples = ((c.seconds.clamp(0.1, 3.9) * rate) as usize * 2).min(CAPTURE_SAMPLES);
    if samples == 0 {
        return Err("Audio is not running".into());
    }
    let start = CAPTURE_SAMPLES - samples;
    shared.capture_pair.store(c.pair, Relaxed);
    shared.capture_pos.store(start, Relaxed);
    let deadline = Instant::now() + Duration::from_secs(12);
    while shared.capture_pos.load(Relaxed) < CAPTURE_SAMPLES {
        if Instant::now() > deadline {
            return Err("Capture timed out".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let bytes: Vec<u8> = shared.capture[start..].iter().flat_map(|s| s.load(Relaxed).to_le_bytes()).collect();
    std::fs::write(&c.path, bytes).map_err(|e| e.to_string())
}

fn status(state: &State) -> Value {
    *state.asked_at.lock().unwrap() = Instant::now();
    let pass_levels = state.pass_levels.lock().unwrap().clone();
    let snap = state.snap.lock().unwrap().clone();
    let routes = state.routes.lock().unwrap().clone();
    let mut v = serde_json::to_value(&snap).unwrap();
    v["pid"] = json!(std::process::id());
    v["version"] = json!(env!("CARGO_PKG_VERSION"));
    v["devices"] = snap
        .devices
        .iter()
        .map(|d| {
            let r = routes.get(&d.uid).cloned().unwrap_or_default();
            let sh = state.shared(&d.uid);
            let health = snap.health.get(&d.uid).cloned().unwrap_or_default();
            let mut o = serde_json::to_value(&health).unwrap();
            o["uid"] = json!(d.uid);
            o["name"] = json!(d.name);
            o["running"] = json!(r.running);
            o["channels"] = json!(d.channels.unwrap_or(2));
            o["resizable"] = json!(snap.driver && d.channels.is_some());
            let list = |monitors: bool| -> Value {
                let picked = r.sources.iter().filter(|s| (s.kind == Kind::Monitor) == monitors);
                let show = |s: &Source| {
                    let strip = state.strip(&d.uid, s);
                    let mut o = json!({"id": s.id, "kind": s.kind, "target": s.target, "name": s.name, "note": health.source_notes.get(&s.id),
                        "on": strip.on.load(Relaxed), "gain": strip.gain(), "peak": strip.peak(), "wires": s.wires});
                    if s.kind == Kind::Pass {
                        let levels = pass_levels.get(&d.uid).cloned().unwrap_or_default();
                        o["peak"] = json!(levels.iter().fold(0f32, |a, b| a.max(*b)));
                        o["peaks"] = json!(levels);
                        if d.thru.is_none() {
                            o["note"] = json!("Update the Patchbay driver to change this. Until then, sound from apps always goes straight across.");
                        }
                    }
                    if monitors {
                        o["active"] = json!(health.monitoring.contains(&s.id));
                        o["discontinuities"] = json!(state.shared(&monitor_key(&d.uid, s.id)).discontinuities.load(Relaxed));
                    }
                    o
                };
                picked.map(show).collect()
            };
            o["sources"] = list(false);
            o["monitors"] = list(true);
            o["out_peak"] = json!(sh.out.peak());
            let received = sh.received();
            o["received_peak"] = json!(received.iter().fold(0f32, |a, b| a.max(*b)));
            o["received_peaks"] = json!(&received[..(d.channels.unwrap_or(2) as usize).clamp(1, CHANNELS)]);
            o["callbacks"] = json!(sh.callbacks.load(Relaxed));
            o["discontinuities"] = json!(sh.discontinuities.load(Relaxed));
            o
        })
        .collect();
    v
}

fn clean_name(name: &str) -> Result<String, String> {
    let n: String = name.trim().chars().filter(|c| !c.is_control()).take(60).collect();
    if n.is_empty() { Err("Enter a name for the device".into()) } else { Ok(n) }
}

fn new_uid() -> Result<String, String> {
    let mut b = [0u8; 8];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).map_err(|e| e.to_string())?;
    Ok(format!("patchbay.{:016x}", u64::from_be_bytes(b)))
}

/// Changes the driver's device list and shows it without waiting for the next check.
fn edit_devices(state: &State, f: impl FnOnce(&mut Vec<Virtual>) -> Result<(), String>) -> Result<(), String> {
    let _one = state.editing.lock().unwrap();
    let mut list = driver::list().ok_or("Install the Patchbay driver to manage devices")?;
    let before = list.clone();
    f(&mut list)?;
    {
        let routes = state.routes.lock().unwrap();
        for v in &mut list {
            if let Some(r) = routes.get(&v.uid) {
                *v = with_thru(v, r);
            }
        }
    }
    if list != before {
        driver::set(&list)?;
        list = driver::list().unwrap_or(list); // with what the driver fills in
    }
    state.snap.lock().unwrap().devices = list;
    Ok(())
}

fn handle(r: Request, state: &State, wake: &Sender<()>) -> Result<Option<String>, String> {
    let mut created = None;
    if let Some(name) = r.create {
        let (uid, name) = (new_uid()?, clean_name(&name)?);
        edit_devices(state, |l| {
            if l.len() >= MAX_DEVICES {
                return Err(format!("You can have up to {MAX_DEVICES} devices"));
            }
            // An older driver reports no channel counts and ignores them.
            l.push(Virtual { uid: uid.clone(), name, channels: Some(2), ..Default::default() });
            state.routes.lock().unwrap().entry(uid.clone()).or_default().ensure_pass(2);
            Ok(())
        })?;
        state.save();
        created = Some(uid);
        let _ = wake.send(());
    }
    let Some(uid) = r.device else { return Ok(created) };
    if !state.snap.lock().unwrap().devices.iter().any(|d| d.uid == uid) {
        return Err("That device no longer exists".into());
    }
    if let Some(name) = r.rename {
        let name = clean_name(&name)?;
        edit_devices(state, |l| {
            l.iter_mut().find(|d| d.uid == uid).ok_or("That device no longer exists")?.name = name;
            Ok(())
        })?;
    }
    if let Some(n) = r.channels {
        if !(2..=MAX_CHANNELS).contains(&n) || n % 2 != 0 {
            return Err(format!("Choose an even number of channels, from 2 to {MAX_CHANNELS}"));
        }
        edit_devices(state, |l| {
            let d = l.iter_mut().find(|d| d.uid == uid).ok_or("That device no longer exists")?;
            let count = d.channels.as_mut().ok_or("Update the Patchbay driver to use more than 2 channels")?;
            let before = std::mem::replace(count, n);
            state.routes.lock().unwrap().entry(uid.clone()).or_default().resize_pass(before, n);
            Ok(())
        })?;
        state.save();
        // The driver changes the device a moment later; the mix then has to follow.
        for _ in 0..50 {
            if hal::devices().iter().any(|d| d.uid == uid && d.out_channels == n as usize) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = wake.send(());
    }
    if r.remove {
        // Stop our own audio first, then take the device away.
        if let Some(route) = state.routes.lock().unwrap().get_mut(&uid) {
            route.running = false;
        }
        let _ = wake.send(());
        for _ in 0..100 {
            if !state.snap.lock().unwrap().health.get(&uid).is_some_and(|h| h.active) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        edit_devices(state, |l| {
            l.retain(|d| d.uid != uid);
            Ok(())
        })?;
        state.routes.lock().unwrap().remove(&uid);
        let own = format!("{uid}#");
        state.shared.lock().unwrap().retain(|k, _| *k != uid && !k.starts_with(&own));
        state.strips.lock().unwrap().retain(|k, _| k.0 != uid);
        state.save();
        let _ = wake.send(());
        return Ok(created);
    }
    // Look the name up before taking the routes lock.
    let add = r.add.map(|a| {
        let snap = state.snap.lock().unwrap();
        let name = match a.kind {
            Kind::App => snap.apps.iter().find(|x| x.key == a.target).map(|x| x.name.clone()),
            Kind::Mic | Kind::Monitor => {
                let list = if a.kind == Kind::Mic { &snap.mics } else { &snap.outputs };
                list.iter().find(|x| x["uid"] == json!(a.target)).and_then(|x| x["name"].as_str().map(String::from))
            }
            Kind::Pass => snap.driver.then(|| "Pass-Thru".into()),
        };
        // Whatever is played to a virtual output comes straight back from it.
        let echoes = snap.outputs.iter().any(|x| x["uid"] == json!(a.target) && x["virtual"] == json!(true));
        let channels = snap.devices.iter().find(|d| d.uid == uid).and_then(|d| d.channels).unwrap_or(2);
        let target = if a.kind == Kind::Pass { "pass".into() } else { a.target };
        (a.kind, target, name, echoes, channels)
    });
    if r.running.is_some() || add.is_some() || r.source.is_some() {
        let mut rebuild = r.running.is_some();
        let mut pass = false;
        {
            let mut routes = state.routes.lock().unwrap();
            let route = routes.entry(uid.clone()).or_default();
            route.running = r.running.unwrap_or(route.running);
            if let Some((kind, target, name, echoes, channels)) = add {
                let name = name.ok_or("That app, microphone or output is no longer available")?;
                if echoes && route.sources.iter().any(|s| s.target == target && s.kind != kind) {
                    return Err(format!("{name} can't be both a source and a monitor here. It would feed back into itself."));
                }
                route.add(kind, target, name, channels)?;
                pass = kind == Kind::Pass;
                rebuild = true;
            }
            if let Some(id) = r.source {
                let i = route.sources.iter().position(|s| s.id == id).ok_or("That source was already removed")?;
                pass |= route.sources[i].kind == Kind::Pass;
                if r.remove_source {
                    route.sources.remove(i);
                    state.strips.lock().unwrap().remove(&(uid.clone(), id));
                    state.shared.lock().unwrap().remove(&monitor_key(&uid, id));
                    rebuild = true;
                } else {
                    let s = &mut route.sources[i];
                    let strip = state.strip(&uid, s);
                    let on = r.on.unwrap_or(s.on);
                    rebuild |= s.kind == Kind::Monitor && on != s.on;
                    s.on = on;
                    strip.on.store(s.on, Relaxed);
                    if let Some(w) = r.wires {
                        s.wires = check_wires(w)?;
                        strip.set_wires(&s.wires);
                    }
                    if let Some(g) = r.gain {
                        strip.set_gain(g);
                        s.gain = strip.gain();
                    }
                }
            }
        }
        state.save();
        if pass {
            edit_devices(state, |_| Ok(()))?;
        }
        if rebuild {
            let _ = wake.send(());
        }
    }
    #[cfg(feature = "test-recording")]
    if let Some(c) = r.capture {
        let shared = state.shared(&uid);
        let rate = state.snap.lock().unwrap().health.get(&uid).map_or(0.0, |h| h.sample_rate);
        capture(&c, &shared, rate)?;
    }
    Ok(created)
}

fn serve(stream: UnixStream, state: Arc<State>, wake: Sender<()>) {
    let Ok(mut writer) = stream.try_clone() else { return };
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new();
        match reader.by_ref().take(64 * 1024).read_line(&mut line) {
            Ok(n) if n > 0 => {}
            _ => return,
        }
        let mut quit = false;
        let result = serde_json::from_str::<Request>(&line).map_err(|e| e.to_string()).and_then(|r| {
            quit = r.quit;
            handle(r, &state, &wake)
        });
        let mut reply = status(&state);
        match result {
            Ok(Some(uid)) => reply["created"] = json!(uid),
            Ok(None) => {}
            Err(e) => reply["request_error"] = json!(e),
        }
        if writeln!(writer, "{reply}").is_err() {
            return;
        }
        if quit {
            std::process::exit(0); // Core Audio removes our private device and tap
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == ASK) {
        let processes: Vec<hal::Id> = args[1..].iter().filter_map(|a| a.parse().ok()).collect();
        std::process::exit(ask_for_capture(&processes));
    }
    let home = std::env::var("HOME").expect("HOME is set");
    let dir = std::path::Path::new(&home).join("Library/Application Support/Patchbay");
    std::fs::create_dir_all(&dir).expect("create support folder");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("protect support folder");
    let sock = dir.join("engine.sock");
    if UnixStream::connect(&sock).is_ok() {
        return; // already running
    }
    let _ = std::fs::remove_file(&sock);
    let listener = UnixListener::bind(&sock).expect("open control socket");

    let file = dir.join("routes.json");
    let routes = open_routes(&file);
    let state = Arc::new(State {
        file,
        routes: Mutex::new(routes),
        shared: Default::default(),
        strips: Default::default(),
        snap: Default::default(),
        pass_levels: Default::default(),
        asked_at: Mutex::new(Instant::now()),
        editing: Default::default(),
    });
    let (tx, rx) = channel();
    let s = state.clone();
    std::thread::spawn(move || watch_levels(s));
    let s = state.clone();
    std::thread::spawn(move || {
        control(s, rx);
        std::process::exit(1);
    });
    for stream in listener.incoming().flatten() {
        let (s, tx) = (state.clone(), tx.clone());
        std::thread::spawn(move || serve(stream, s, tx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_settings_are_kept_aside() {
        let dir = std::env::temp_dir().join(format!("patchbay-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("routes.json");
        std::fs::write(&file, b"{\"d\": ").unwrap();
        assert!(open_routes(&file).is_empty() && !file.exists());
        assert_eq!(std::fs::read(dir.join("routes.damaged.json")).unwrap(), b"{\"d\": ");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[cfg(not(feature = "test-recording"))]
    fn normal_builds_cannot_record_to_a_file() {
        assert!(serde_json::from_str::<Request>(r#"{"capture":{"path":"/tmp/x","seconds":1}}"#).is_err());
    }

    #[test]
    fn reads_settings_from_the_single_source_version() {
        let old = br#"{"patchbay.default":{"app":"/Applications/Logic Pro.app","mic":"Mic1","app_on":false,"app_gain":0.5,"mic_on":true,"mic_gain":1.0},
            "patchbay.b":{"app":"","mic":"","app_on":true,"app_gain":1.0,"mic_on":true,"mic_gain":1.0}}"#;
        let r = load_routes(old).unwrap();
        let s = &r["patchbay.default"].sources;
        assert_eq!((s.len(), s[0].name.as_str(), s[0].on, s[0].gain, s[1].target.as_str()), (2, "Logic Pro", false, 0.5, "Mic1"));
        assert!(r["patchbay.b"].sources.is_empty());
        let again = load_routes(&serde_json::to_vec(&r).unwrap()).unwrap();
        assert_eq!(again["patchbay.default"].next_id, 2);
        assert_eq!(again["patchbay.default"].sources.len(), 2);
        let before_wires = br#"{"d":{"next_id":1,"sources":[{"id":0,"kind":"monitor","target":"x","name":"X","on":false,"gain":1.0}]}}"#;
        assert_eq!(load_routes(before_wires).unwrap()["d"].sources[0].wires, [[0, 0], [1, 1]]);
        let pairs = br#"{"d":{"next_id":1,"sources":[{"id":0,"kind":"monitor","target":"x","name":"X","on":true,"gain":1.0,"wires":[[0,0],[5,0]]}]}}"#;
        let r = load_routes(pairs).unwrap();
        assert_eq!(r["d"].sources[0].wires, [[0, 0], [1, 1], [10, 0], [11, 1]]);
        assert_eq!(load_routes(&serde_json::to_vec(&r).unwrap()).unwrap()["d"].sources[0].wires, r["d"].sources[0].wires);
        assert!(load_routes(b"broken").is_none());
    }

    #[test]
    fn wires_are_checked() {
        assert_eq!(check_wires(vec![[0, 0], [5, 0], [0, 0]]), Ok(vec![[0, 0], [5, 0]]));
        assert!(check_wires(vec![]).is_ok() && check_wires(vec![[0, 64]]).is_err());
        assert!(check_wires((0..129).map(|i| [i % 64, i / 64]).collect()).is_err());
    }

    #[test]
    fn sources_are_unique_limited_and_ids_are_not_reused() {
        let mut r = Route::default();
        let a = r.add(Kind::App, "a".into(), "A".into(), 2).unwrap();
        assert!(r.add(Kind::App, "a".into(), "A".into(), 2).is_err());
        assert!(r.add(Kind::Mic, "".into(), "".into(), 2).is_err());
        r.sources.clear();
        assert_ne!(r.add(Kind::App, "a".into(), "A".into(), 2).unwrap(), a);
        for i in 1..MAX_SOURCES {
            r.add(Kind::Mic, i.to_string(), "M".into(), 2).unwrap();
        }
        assert!(r.add(Kind::Mic, "x".into(), "X".into(), 2).is_err());
        for i in 0..MAX_MONITORS {
            r.add(Kind::Monitor, i.to_string(), "O".into(), 2).unwrap();
        }
        assert!(r.add(Kind::Monitor, "x".into(), "X".into(), 2).is_err());
        assert!(r.sources.iter().all(|s| s.on == (s.kind != Kind::Monitor)));
    }

    #[test]
    fn pass_thru_follows_the_channel_count() {
        let mut r = Route::default();
        r.add(Kind::App, "a".into(), "A".into(), 4).unwrap();
        assert!(r.ensure_pass(4) && !r.ensure_pass(4));
        assert!(r.sources[0].kind == Kind::Pass && r.sources[0].wires == straight(4));
        assert_eq!(r.thru(), (vec![0, 0x101, 0x202, 0x303], 1000));
        // The user's own cables stay; only new channels are added, straight across.
        r.sources[0].wires = vec![[0, 3], [2, 0]];
        r.resize_pass(4, 6);
        assert_eq!(r.sources[0].wires, [[0, 3], [2, 0], [4, 4], [5, 5]]);
        r.resize_pass(6, 2);
        assert!(r.sources[0].wires.is_empty());
        r.resize_pass(2, 4);
        assert_eq!(r.sources[0].wires, [[2, 2], [3, 3]]);
        r.sources[0].gain = 0.5;
        assert_eq!(r.thru().1, 500);
        r.sources[0].on = false;
        assert_eq!(r.thru().1, 0);
        // Removing it sticks, also after a restart, and it can be added back.
        r.sources.remove(0);
        let mut again = load_routes(&serde_json::to_vec(&HashMap::from([("d", &r)])).unwrap()).unwrap().remove("d").unwrap();
        assert!(!again.ensure_pass(4) && again.thru() == (vec![], 0));
        again.add(Kind::Pass, "pass".into(), "Pass-Thru".into(), 64).unwrap();
        assert_eq!(again.thru().0.len(), 64);
        assert!(again.add(Kind::Pass, "pass".into(), "Pass-Thru".into(), 64).is_err());
    }

    #[test]
    fn older_drivers_are_left_alone() {
        let mut r = Route::default();
        r.ensure_pass(2);
        let old = Virtual { uid: "u".into(), channels: Some(2), ..Default::default() };
        assert!(with_thru(&old, &r) == old);
        assert_eq!(with_thru(&Virtual { thru: Some(vec![]), ..old }, &r).thru, Some(vec![0, 0x101]));
    }
}
