//! The mix of one virtual device: its apps and microphones, played into the device.
use super::mixer::{Channel, Mixer, Shared, Strip};
use super::{input, Pulse};
use crate::macos::hal::{self, Aggregate, BufferList, Io, Tap};
use serde_json::{json, Value};
use std::ffi::c_void;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What the running audio graph was built from; a difference means rebuild.
#[derive(PartialEq, Clone, Debug)]
pub struct Plan {
    pub output_uid: String,
    pub output_inputs: usize,
    pub output_channels: usize,
    /// Source id, device UID and number of input streams and channels.
    pub mics: Vec<(u32, String, usize, usize)>,
    /// Source id and app. Their processes may change without a rebuild.
    pub apps: Vec<(u32, String)>,
}

/// What the audio callback works with. Only that callback touches it while sound runs.
struct Context {
    shared: Arc<Shared>,
    mixer: Mixer,
    next_time: Option<f64>,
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
pub struct Graph {
    _io: Io<Context>,
    pub device: Aggregate,
    pub taps: Vec<Tap>,
    pub pulse: Pulse,
}

impl Graph {
    pub fn build(plan: &Plan, processes: &[Vec<hal::Id>], shared: &Arc<Shared>, strip: impl Fn(u32) -> Option<Arc<Strip>>) -> Result<Graph, String> {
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
            mixer: Mixer::new(channels, shared),
            next_time: None,
        };
        let io = unsafe { Io::start(device.id, io_proc, ctx)? };
        Ok(Graph { _io: io, device, taps, pulse: Pulse::new(shared.clone()) })
    }
}
