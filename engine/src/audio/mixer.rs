//! Real-time mixing. Nothing here allocates, locks or does I/O.
use std::array::from_fn;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;

/// Most channels a device can have.
pub const CHANNELS: usize = 64;
/// Most wires one source or monitor can have.
pub const WIRES: usize = 128;
const NO_WIRE: u32 = u32::MAX;

/// Connects one channel to another: `[from, to]`, counted from 0.
pub type Wire = [u8; 2];

/// The live controls of one source or monitor. Set by the control side, read by the audio thread.
pub struct Strip {
    pub on: AtomicBool,
    gain: AtomicU32,
    peak: AtomicU32,
    /// Whether any sound has arrived, whatever the volume and cables.
    heard: AtomicBool,
    wires: [AtomicU32; WIRES],
}

impl Strip {
    pub fn new() -> Self {
        Strip {
            on: AtomicBool::new(true),
            gain: AtomicU32::new(1f32.to_bits()),
            peak: AtomicU32::new(0),
            heard: AtomicBool::new(false),
            wires: from_fn(|_| AtomicU32::new(NO_WIRE)),
        }
    }
    pub fn gain(&self) -> f32 {
        f32::from_bits(self.gain.load(Relaxed))
    }
    pub fn set_gain(&self, g: f32) {
        if g.is_finite() {
            self.gain.store(g.clamp(0.0, 2.0).to_bits(), Relaxed)
        }
    }
    fn target(&self) -> f32 {
        if self.on.load(Relaxed) { self.gain() } else { 0.0 }
    }
    pub fn peak(&self) -> f32 {
        f32::from_bits(self.peak.load(Relaxed))
    }
    /// Peak-hold with decay, written only by the audio thread.
    fn meter(&self, p: f32, decay: f32) {
        hold(&self.peak, p, decay)
    }
    pub fn clear(&self) {
        self.peak.store(0, Relaxed);
        self.heard.store(false, Relaxed)
    }
    pub fn heard(&self) -> bool {
        self.heard.load(Relaxed)
    }
    /// Wires that stay keep their slot, so changing one does not disturb the others.
    /// Call from one thread at a time.
    pub fn set_wires(&self, wires: &[Wire]) {
        let pack = |w: &Wire| u32::from(w[0]) << 8 | u32::from(w[1]);
        for slot in &self.wires {
            if !wires.iter().any(|w| pack(w) == slot.load(Relaxed)) {
                slot.store(NO_WIRE, Relaxed);
            }
        }
        for w in wires.iter().map(pack) {
            if self.wires.iter().all(|s| s.load(Relaxed) != w) {
                if let Some(free) = self.wires.iter().find(|s| s.load(Relaxed) == NO_WIRE) {
                    free.store(w, Relaxed);
                }
            }
        }
    }
}

fn hold(peak: &AtomicU32, p: f32, decay: f32) {
    peak.store(p.max(f32::from_bits(peak.load(Relaxed)) * decay).to_bits(), Relaxed)
}

pub const CAPTURE_SAMPLES: usize = 48_000 * 2 * 4;

/// State shared between the audio thread and the control side.
pub struct Shared {
    /// The device's own volume, and the mix before limiting, so a peak above 1 means it is too loud.
    pub out: Strip,
    /// What comes back out of the virtual device, i.e. what other apps receive, by channel.
    received: [AtomicU32; CHANNELS],
    pub callbacks: AtomicU64,
    pub discontinuities: AtomicU64,
    pub capture: Box<[AtomicU32]>,
    pub capture_pos: AtomicUsize,
    pub capture_pair: AtomicUsize,
}

impl Shared {
    pub fn new() -> Self {
        Shared {
            out: Strip::new(),
            received: from_fn(|_| AtomicU32::new(0)),
            callbacks: AtomicU64::new(0),
            discontinuities: AtomicU64::new(0),
            capture: (0..CAPTURE_SAMPLES).map(|_| AtomicU32::new(0)).collect(),
            capture_pos: AtomicUsize::new(CAPTURE_SAMPLES),
            capture_pair: AtomicUsize::new(0),
        }
    }
    pub fn received(&self) -> [f32; CHANNELS] {
        from_fn(|i| f32::from_bits(self.received[i].load(Relaxed)))
    }
    pub fn clear_meters(&self) {
        self.out.clear();
        for p in &self.received {
            p.store(0, Relaxed)
        }
    }
}

/// An interleaved input stream.
#[derive(Clone, Copy)]
pub struct Input<'a> {
    pub data: &'a [f32],
    pub channels: usize,
}

/// One channel of an input stream.
#[derive(Clone, Copy)]
struct Lane<'a> {
    data: &'a [f32],
    offset: usize,
    step: usize,
}

impl Lane<'_> {
    fn at(&self, frame: usize) -> f32 {
        self.data.get(frame * self.step + self.offset).copied().unwrap_or(0.0)
    }
}

/// Finds a channel of a device whose channels may be spread over several streams.
fn lane<'a>(input: &impl Fn(usize) -> Option<Input<'a>>, first: usize, streams: usize, mut channel: usize) -> Option<Lane<'a>> {
    for i in first..first + streams {
        let s = input(i)?;
        if channel < s.channels {
            return Some(Lane { data: s.data, offset: channel, step: s.channels });
        }
        channel -= s.channels;
    }
    None
}

/// One channel of an output stream.
#[derive(Clone, Copy)]
pub struct Out {
    first: *mut f32,
    step: usize,
    frames: usize,
}

impl Out {
    /// `data` points to `len` interleaved samples.
    pub fn new(data: *mut f32, len: usize, channel: usize, channels: usize) -> Option<Out> {
        // Every sample below `frames` is then inside the buffer.
        (channel < channels).then(|| Out { first: data.wrapping_add(channel), step: channels, frames: len / channels })
    }
    /// # Safety
    /// The buffer this was made from must still be valid and not borrowed elsewhere.
    unsafe fn add(&self, frame: usize, v: f32) {
        if frame < self.frames {
            *self.first.add(frame * self.step) += v;
        }
    }
}

/// Longest block an app's sound is folded in. Core Audio's blocks are at most 4096 frames.
const FOLD_FRAMES: usize = 8192;

/// Turns every channel an app plays, on any of its devices, into left and right.
struct Fold {
    /// First input stream and number of streams of each device.
    devices: Vec<(usize, usize)>,
    stereo: Box<[f32]>,
}

impl Fold {
    /// Odd channels go left and even ones right, at full volume. A mono device goes to both.
    fn run<'a>(&mut self, input: &impl Fn(usize) -> Option<Input<'a>>, frames: usize) {
        let len = (frames * 2).min(self.stereo.len());
        let stereo = &mut self.stereo[..len];
        stereo.fill(0.0);
        for &(first, streams) in &self.devices {
            let mono = streams == 1 && input(first).is_some_and(|s| s.channels == 1);
            let mut side = 0;
            for s in (first..first + streams).filter_map(input).filter(|s| s.channels > 0) {
                for (to, from) in stereo.as_chunks_mut::<2>().0.iter_mut().zip(s.data.chunks_exact(s.channels)) {
                    if mono {
                        to[0] += from[0];
                        to[1] += from[0];
                    } else {
                        for (c, v) in from.iter().enumerate() {
                            to[(side + c) % 2] += v;
                        }
                    }
                }
                side += s.channels;
            }
        }
    }
}

/// One source or monitor: its controls and which input streams it reads.
pub struct Channel {
    strip: Arc<Strip>,
    first: usize,
    streams: usize,
    /// For apps, instead of `first` and `streams`.
    fold: Option<Fold>,
    /// The wire now playing in each slot, and its gain.
    playing: [(u32, f32); WIRES],
}

impl Channel {
    pub fn new(strip: Arc<Strip>, first: usize, streams: usize) -> Self {
        Channel { strip, first, streams, fold: None, playing: [(NO_WIRE, 0.0); WIRES] }
    }
    /// An app, heard in stereo: the first input stream and number of streams of each of its devices.
    pub fn app(strip: Arc<Strip>, devices: Vec<(usize, usize)>) -> Self {
        let fold = Fold { devices, stereo: vec![0.0; FOLD_FRAMES * 2].into() };
        Channel { fold: Some(fold), ..Channel::new(strip, 0, 1) }
    }

    /// Adds this channel to the outputs. Gain and wiring changes fade over the block so they do not click.
    ///
    /// # Safety
    /// `out` must return channels of buffers that are valid for this call and not borrowed elsewhere.
    pub unsafe fn mix<'a>(&mut self, input: &impl Fn(usize) -> Option<Input<'a>>, frames: usize, out: &impl Fn(usize) -> Option<Out>) {
        if frames == 0 {
            return;
        }
        if let Some(mut fold) = self.fold.take() {
            fold.run(input, frames);
            self.mix_lanes(&|_| Some(Input { data: &fold.stereo[..(frames * 2).min(FOLD_FRAMES * 2)], channels: 2 }), frames, out);
            self.fold = Some(fold);
        } else {
            self.mix_lanes(input, frames, out);
        }
    }

    /// # Safety
    /// As for `mix`.
    unsafe fn mix_lanes<'a>(&mut self, input: &impl Fn(usize) -> Option<Input<'a>>, frames: usize, out: &impl Fn(usize) -> Option<Out>) {
        if !self.strip.heard() {
            let any = (self.first..self.first + self.streams).filter_map(input).any(|s| s.data.iter().any(|v| *v != 0.0));
            self.strip.heard.store(any, Relaxed);
        }
        // Bluetooth headphones turn mono while their microphone is used, and some
        // microphones are mono. Then channel 2 stands for the only channel there is.
        let mono_out = out(1).is_none();
        let fold = mono_out && self.strip.wires.iter().any(|w| (w.load(Relaxed) & 0xff) == 1);
        let mut peak = 0f32;
        for (slot, playing) in self.strip.wires.iter().zip(&mut self.playing) {
            let wanted = slot.load(Relaxed);
            if playing.0 == NO_WIRE {
                *playing = (wanted, 0.0);
            }
            let (wire, from_gain) = *playing;
            if wire == NO_WIRE {
                continue;
            }
            let (from, to) = ((wire >> 8) as usize, (wire & 0xff) as usize);
            // A replaced wire fades out first; its slot is free for the next block.
            let share = if fold && to < 2 { 0.5 } else { 1.0 };
            let target = if wanted == wire { self.strip.target() * share } else { 0.0 };
            *playing = if wanted == wire { (wire, target) } else { (NO_WIRE, 0.0) };
            let find = |ch| lane(input, self.first, self.streams, ch);
            let Some(input) = find(from).or_else(|| if from == 1 { find(0) } else { None }) else { continue };
            let Some(output) = out(if mono_out && to == 1 { 0 } else { to }) else { continue };
            let step = (target - from_gain) / frames as f32;
            for i in 0..frames {
                let v = input.at(i) * (from_gain + step * (i + 1) as f32);
                peak = peak.max(v.abs());
                output.add(i, v);
            }
        }
        self.strip.meter(peak, decay(frames));
    }
}

/// How much a level falls in one block, the same for any block size.
fn decay(frames: usize) -> f32 {
    0.93f32.powf(frames as f32 / 512.0)
}

/// All the sources of one device.
pub struct Mixer {
    channels: Vec<Channel>,
    /// The device's volume at the end of the last block.
    volume: f32,
}

impl Mixer {
    pub fn new(channels: Vec<Channel>, sh: &Shared) -> Self {
        Mixer { channels, volume: sh.out.target() }
    }
    /// Mixes every source into `out`, then meters and records what the device delivers.
    pub fn process<'a>(&mut self, sh: &Shared, input: impl Fn(usize) -> Option<Input<'a>>, received: Option<Input>, out: &mut [f32], out_ch: usize) {
        out.fill(0.0);
        if out_ch == 0 {
            return;
        }
        let frames = out.len() / out_ch;
        if frames == 0 {
            return;
        }
        let (data, len) = (out.as_mut_ptr(), out.len());
        for c in &mut self.channels {
            // `out` is not touched by anything else until the loop ends.
            unsafe { c.mix(&input, frames, &|ch| Out::new(data, len, ch, out_ch)) };
        }
        let from = std::mem::replace(&mut self.volume, sh.out.target());
        let step = (self.volume - from) / frames as f32;
        for (i, frame) in out.chunks_exact_mut(out_ch).enumerate() {
            let v = from + step * (i + 1) as f32;
            frame.iter_mut().for_each(|s| *s *= v);
        }
        sh.out.meter(limit(out), decay(frames));

        let Some(rec) = received.filter(|r| r.channels > 0) else { return };
        let mut peaks = [0f32; CHANNELS];
        for frame in rec.data.chunks_exact(rec.channels) {
            for (p, s) in peaks.iter_mut().zip(frame) {
                *p = p.max(s.abs());
            }
        }
        for (held, p) in sh.received.iter().zip(peaks) {
            hold(held, p, decay(frames));
        }
        let pos = sh.capture_pos.load(Relaxed);
        if pos < CAPTURE_SAMPLES {
            let first = sh.capture_pair.load(Relaxed) * 2;
            let one = |_| Some(rec);
            let sides = [lane(&one, 0, 1, first), lane(&one, 0, 1, first + 1)];
            let n = frames.min((CAPTURE_SAMPLES - pos) / 2);
            for i in 0..n {
                for (side, l) in sides.iter().enumerate() {
                    sh.capture[pos + i * 2 + side].store(l.map_or(0.0, |l| l.at(i)).to_bits(), Relaxed);
                }
            }
            sh.capture_pos.store(pos + n * 2, Relaxed);
        }
    }
}

/// Keeps samples within full scale and returns the peak before that.
pub fn limit(out: &mut [f32]) -> f32 {
    let mut peak = 0f32;
    for s in out {
        peak = peak.max(s.abs());
        *s = s.clamp(-1.0, 1.0);
    }
    peak
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(wires: &[&[Wire]]) -> (Shared, Vec<Arc<Strip>>, Mixer) {
        let strips: Vec<_> = wires
            .iter()
            .map(|w| {
                let s = Strip::new();
                s.set_wires(w);
                Arc::new(s)
            })
            .collect();
        let channels = strips.iter().enumerate().map(|(i, s)| Channel::new(s.clone(), i, 1)).collect();
        let sh = Shared::new();
        let m = Mixer::new(channels, &sh);
        (sh, strips, m)
    }

    fn run(m: &mut Mixer, sh: &Shared, ins: &[(&[f32], usize)], frames: usize, ch: usize) -> Vec<f32> {
        let mut out = vec![9.0; frames * ch];
        m.process(sh, |i| ins.get(i).map(|(data, channels)| Input { data, channels: *channels }), None, &mut out, ch);
        out
    }

    fn close(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5)
    }

    #[test]
    fn mixes_single_channels_from_every_source() {
        let (sh, strips, mut m) = setup(&[&[[0, 0], [1, 1]], &[[0, 0], [0, 5]], &[[2, 3], [3, 2]]]);
        strips[2].set_gain(0.5);
        let (a, b, c) = ([0.1, 0.2].repeat(64), [0.3].repeat(64), [9.0, 9.0, 0.2, 0.4].repeat(64));
        let ins: [(&[f32], usize); 3] = [(&a, 2), (&b, 1), (&c, 4)];
        run(&mut m, &sh, &ins, 64, 8);
        for f in run(&mut m, &sh, &ins, 64, 8).chunks(8) {
            assert!(close(f, &[0.4, 0.2, 0.2, 0.1, 0.0, 0.3, 0.0, 0.0]), "{f:?}");
        }
        assert!((strips[0].peak() - 0.2).abs() < 1e-6 && (strips[1].peak() - 0.3).abs() < 1e-6);
    }

    #[test]
    fn rewiring_fades_and_leaves_other_wires_alone() {
        let (sh, strips, mut m) = setup(&[&[[0, 0], [0, 1], [1, 2]]]);
        let a = [0.5].repeat(200);
        let ins: [(&[f32], usize); 1] = [(&a, 2)];
        run(&mut m, &sh, &ins, 100, 4);
        strips[0].set_wires(&[[1, 3], [0, 1], [1, 2]]);
        let mut last = [0.5, 0.5, 0.5, 0.0];
        for block in 0..3 {
            for f in run(&mut m, &sh, &ins, 100, 4).chunks(4) {
                assert!(f[1] == 0.5 && f[2] == 0.5);
                for (l, p) in last.iter_mut().zip(f) {
                    assert!((*l - p).abs() < 0.0051, "jump in block {block}");
                    *l = *p;
                }
            }
        }
        assert!(close(&last, &[0.0, 0.5, 0.5, 0.5]));
    }

    #[test]
    fn gain_changes_ramp_without_a_jump() {
        let (sh, strips, mut m) = setup(&[&[[0, 0], [1, 1]]]);
        let a = [1.0].repeat(200);
        let ins: [(&[f32], usize); 1] = [(&a, 2)];
        run(&mut m, &sh, &ins, 100, 2);
        strips[0].on.store(false, Relaxed);
        let mut last = 1.0;
        for f in run(&mut m, &sh, &ins, 100, 2).chunks(2) {
            assert!((last - f[0]).abs() < 0.011);
            last = f[0];
        }
        assert!(last.abs() < 1e-5);
        assert!(run(&mut m, &sh, &ins, 100, 2).iter().all(|s| *s == 0.0));
    }

    #[test]
    fn device_volume_fades_and_applies_to_the_whole_mix() {
        let (sh, _s, mut m) = setup(&[&[[0, 0], [1, 1]], &[[0, 2]]]);
        let a = [0.8, 0.4].repeat(100);
        let ins: [(&[f32], usize); 2] = [(&a, 2), (&a, 2)];
        run(&mut m, &sh, &ins, 100, 3);
        sh.out.set_gain(0.5);
        let mut last = 0.8;
        for f in run(&mut m, &sh, &ins, 100, 3).chunks(3) {
            assert!((last - f[0]).abs() < 0.0051);
            last = f[0];
        }
        for f in run(&mut m, &sh, &ins, 100, 3).chunks(3) {
            assert!(close(f, &[0.4, 0.2, 0.4]), "{f:?}");
        }
    }

    #[test]
    fn hearing_a_source_does_not_depend_on_its_volume_or_cables() {
        let (sh, strips, mut m) = setup(&[&[], &[[0, 0]]]);
        strips[1].set_gain(0.0);
        let (quiet, sound) = ([0.0; 128], [0.1; 128]);
        run(&mut m, &sh, &[(&quiet, 2), (&quiet, 2)], 64, 2);
        assert!(!strips[0].heard() && !strips[1].heard());
        run(&mut m, &sh, &[(&sound, 2), (&sound, 2)], 64, 2);
        run(&mut m, &sh, &[(&quiet, 2), (&quiet, 2)], 64, 2);
        assert!(strips[0].heard() && strips[1].heard()); // and it is remembered
        strips[0].clear();
        assert!(!strips[0].heard());
    }

    #[test]
    fn output_is_limited_and_reports_being_too_loud() {
        let (sh, _s, mut m) = setup(&[&[[0, 0], [1, 1]], &[[0, 0], [1, 1]]]);
        let a = [1.0].repeat(128);
        let ins: [(&[f32], usize); 2] = [(&a, 2), (&a, 2)];
        run(&mut m, &sh, &ins, 64, 2);
        assert!(run(&mut m, &sh, &ins, 64, 2).iter().all(|s| *s == 1.0));
        assert!(sh.out.peak() > 1.9);
    }

    #[test]
    fn channels_can_span_streams_and_outputs_can_be_mono() {
        let strip = Arc::new(Strip::new());
        strip.set_wires(&[[0, 0], [1, 1], [2, 0], [3, 1]]);
        let mut c = Channel::new(strip.clone(), 1, 3);
        // A device with streams of 1, 2 and 1 channels, after another device's stream.
        let bufs = [(vec![9.0; 8], 1), (vec![0.1; 8], 1), ([0.2, 0.3].repeat(8), 2), (vec![0.4; 8], 1)];
        let input = |i: usize| bufs.get(i).map(|(d, n)| Input { data: d, channels: *n });
        let (mut l, mut r) = (vec![0.0; 8], vec![0.0; 8]);
        for _ in 0..2 {
            l.fill(0.0);
            r.fill(0.0);
            let lanes = [Out::new(l.as_mut_ptr(), 8, 0, 1), Out::new(r.as_mut_ptr(), 8, 0, 1)];
            unsafe { c.mix(&input, 8, &|i| lanes.get(i).copied().flatten()) };
        }
        assert!(close(&l, &[0.4; 8]) && close(&r, &[0.6; 8]));
        for _ in 0..2 {
            l.fill(0.0);
            let one = Out::new(l.as_mut_ptr(), 8, 0, 1);
            unsafe { c.mix(&input, 8, &|i| if i == 0 { one } else { None }) };
        }
        assert!(close(&l, &[0.5; 8])); // both sides blended at half
        strip.set_wires(&[[3, 0]]);
        for _ in 0..3 {
            l.fill(0.0);
            let one = Out::new(l.as_mut_ptr(), 8, 0, 1);
            unsafe { c.mix(&input, 8, &|i| if i == 0 { one } else { None }) };
        }
        assert!(close(&l, &[0.4; 8])); // a single wire stays at full level
    }

    #[test]
    fn apps_are_heard_in_stereo_at_full_volume_on_any_device() {
        let strip = Arc::new(Strip::new());
        strip.set_wires(&[[0, 0], [1, 1]]);
        // After another stream: a 64-channel device, one with a stream per channel, and a mono one.
        let mut wide = vec![0.0; 64 * 8];
        wide.chunks_mut(64).for_each(|f| (f[0], f[1], f[3]) = (0.5, 0.1, 0.1));
        let bufs = [(vec![9.0; 8], 1), (wide, 64), (vec![0.02; 8], 1), (vec![0.04; 8], 1), (vec![0.1; 8], 1)];
        let input = |i: usize| bufs.get(i).map(|(d, n)| Input { data: d, channels: *n });
        let run = |devices: &[(usize, usize)]| {
            let mut c = Channel::app(strip.clone(), devices.to_vec());
            let mut out = vec![0.0; 16];
            for _ in 0..2 {
                out.fill(0.0);
                let (data, len) = (out.as_mut_ptr(), out.len());
                unsafe { c.mix(&input, 8, &|ch| Out::new(data, len, ch, 2)) };
            }
            out[14..].to_vec()
        };
        assert!(close(&run(&[(1, 1)]), &[0.5, 0.2]));
        assert!(close(&run(&[(2, 2)]), &[0.02, 0.04]));
        assert!(close(&run(&[(4, 1)]), &[0.1, 0.1]));
        assert!(close(&run(&[(1, 1), (2, 2), (4, 1)]), &[0.62, 0.34]));
        assert!(close(&run(&[]), &[0.0, 0.0]) && close(&run(&[(7, 3)]), &[0.0, 0.0]));
    }

    #[test]
    fn mono_microphone_fills_both_sides() {
        let (sh, _s, mut m) = setup(&[&[[0, 0], [1, 1]]]);
        let a = [0.3].repeat(64);
        let ins: [(&[f32], usize); 1] = [(&a, 1)];
        run(&mut m, &sh, &ins, 64, 2);
        assert!(close(&run(&mut m, &sh, &ins, 64, 2), &[0.3; 128]));
    }

    #[test]
    fn meters_and_records_the_chosen_pair() {
        let (sh, _s, mut m) = setup(&[]);
        let rec = [0.0, 0.0, 0.1, 0.2, 0.0, 0.7].repeat(64);
        sh.capture_pair.store(1, Relaxed);
        sh.capture_pos.store(CAPTURE_SAMPLES - 4, Relaxed);
        m.process(&sh, |_| None, Some(Input { data: &rec, channels: 6 }), &mut [0.0; 384], 6);
        assert_eq!(sh.received()[..7], [0.0, 0.0, 0.1, 0.2, 0.0, 0.7, 0.0]);
        let got: Vec<_> = sh.capture[CAPTURE_SAMPLES - 4..].iter().map(|s| f32::from_bits(s.load(Relaxed))).collect();
        assert_eq!(got, [0.1, 0.2, 0.1, 0.2]);
    }

    #[test]
    fn missing_or_short_input_is_tolerated() {
        let (sh, strips, mut m) = setup(&[&[[0, 0]], &[[63, 0]], &[[0, 63]]]);
        run(&mut m, &sh, &[(&[0.5], 2), (&[], 0), (&[0.1], 1)], 64, 2);
        run(&mut m, &sh, &[], 64, 0);
        run(&mut m, &sh, &[], 0, 2);
        run(&mut m, &sh, &[], 0, 64);
        strips[0].set_gain(f32::NAN);
        assert_eq!(strips[0].gain(), 1.0);
        strips[0].set_wires(&(0..200).map(|i| [i, 0]).collect::<Vec<_>>());
    }
}
