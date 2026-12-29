//! Everything that runs on, or feeds, macOS's audio threads. Knows nothing about settings files
//! or the window.
pub mod graph;
pub mod mixer;
pub mod monitor;

use crate::macos::hal::BufferList;
use mixer::{Input, Shared};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Rebuild audio whose device has stopped asking for sound for this long.
const STALLED: Duration = Duration::from_secs(5);

/// Notices when audio callbacks stop, for example because macOS restarted its audio system.
pub struct Pulse {
    shared: Arc<Shared>,
    /// Callback count when it last changed, and when that was.
    seen: (u64, Instant),
}

impl Pulse {
    pub fn new(shared: Arc<Shared>) -> Pulse {
        let seen = (shared.callbacks.load(Relaxed), Instant::now());
        Pulse { shared, seen }
    }
    pub fn stopped(&mut self) -> bool {
        let n = self.shared.callbacks.load(Relaxed);
        if n != self.seen.0 {
            self.seen = (n, Instant::now());
        }
        self.seen.1.elapsed() > STALLED
    }
}

/// One input stream as a slice.
///
/// # Safety
/// `list` must be null or valid for the current callback, and `'a` must not outlive it.
unsafe fn input<'a>(list: *const BufferList, i: usize) -> Option<Input<'a>> {
    let b = BufferList::get(list, i)?;
    Some(Input { data: std::slice::from_raw_parts(b.data, b.bytes as usize / 4), channels: b.channels as usize })
}
