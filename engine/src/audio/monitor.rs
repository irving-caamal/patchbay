//! A monitor: plays one virtual device to headphones, speakers or another output.
use super::mixer::{limit, Channel, Out, Shared, Strip};
use super::{input, Pulse};
use crate::macos::hal::{self, Aggregate, BufferList, Io};
use serde_json::json;
use std::ffi::c_void;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What a running monitor was built from.
#[derive(PartialEq, Clone, Debug)]
pub struct MonitorPlan {
    pub device_uid: String,
    pub device_inputs: usize,
    pub output_uid: String,
    pub output_inputs: usize,
    pub output_streams: usize,
    pub device_channels: usize,
    pub output_channels: usize,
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
pub struct MonitorGraph {
    _io: Io<MonitorContext>,
    _device: Aggregate,
    pub pulse: Pulse,
}

impl MonitorGraph {
    pub fn build(plan: &MonitorPlan, shared: Arc<Shared>, strip: Arc<Strip>) -> Result<MonitorGraph, String> {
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
