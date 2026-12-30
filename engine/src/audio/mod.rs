//! Everything that runs on, or feeds, macOS's audio threads. Knows nothing about settings files
//! or the window.
pub mod graph;
pub mod mixer;
pub mod monitor;

use crate::macos::hal::BufferList;
use mixer::{Input, Shared};
use std::collections::HashMap;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Rebuild audio whose device has stopped asking for sound for this long.
const STALLED: Duration = Duration::from_secs(5);

/// Notices when audio breaks down: its callbacks stop, for example because macOS restarted its
/// audio system, or most of them skip time, which macOS can do forever without an error.
pub struct Pulse {
    shared: Arc<Shared>,
    /// Callback count when it last changed, and when that was.
    seen: (u64, Instant),
    /// Callbacks and jumps in time when this check began, and when that was.
    since: (u64, u64, Instant),
}

impl Pulse {
    pub fn new(shared: Arc<Shared>) -> Pulse {
        let (n, jumps, now) = (shared.callbacks.load(Relaxed), shared.discontinuities.load(Relaxed), Instant::now());
        Pulse { shared, seen: (n, now), since: (n, jumps, now) }
    }
    /// Whether to rebuild. Ask about once a second.
    pub fn broken(&mut self) -> bool {
        self.broken_at(Instant::now())
    }
    fn broken_at(&mut self, now: Instant) -> bool {
        let (n, jumps) = (self.shared.callbacks.load(Relaxed), self.shared.discontinuities.load(Relaxed));
        if n != self.seen.0 {
            self.seen = (n, now);
        }
        let mut skipping = false;
        if now - self.since.2 > STALLED {
            skipping = (jumps - self.since.1) * 2 > n - self.since.0;
            self.since = (n, jumps, now);
        }
        skipping || now - self.seen.1 > STALLED
    }
}

/// Spaces out the rebuilds of broken audio. One is worth trying at once, but if it doesn't help,
/// each further one only adds another interruption.
#[derive(Default)]
pub struct Repairs(HashMap<String, (u32, Instant)>);

impl Repairs {
    /// Whether to rebuild `what` now that it is broken.
    pub fn allow(&mut self, what: &str) -> bool {
        self.allow_at(what, Instant::now())
    }
    fn allow_at(&mut self, what: &str, now: Instant) -> bool {
        let tries = match self.0.get(what) {
            Some((tries, last)) => {
                let wait = STALLED * 2u32.pow(*tries);
                if now - *last < wait {
                    return false;
                }
                // It worked for a good while, so this is a new problem.
                if now - *last > wait * 4 { 0 } else { (tries + 1).min(MOST_WAITS) }
            }
            None => 0,
        };
        self.0.insert(what.into(), (tries, now));
        true
    }
}

/// How often the wait between two rebuilds doubles: up to 80 seconds.
const MOST_WAITS: u32 = 4;

/// One input stream as a slice.
///
/// # Safety
/// `list` must be null or valid for the current callback, and `'a` must not outlive it.
unsafe fn input<'a>(list: *const BufferList, i: usize) -> Option<Input<'a>> {
    let b = BufferList::get(list, i)?;
    Some(Input { data: std::slice::from_raw_parts(b.data, b.bytes as usize / 4), channels: b.channels as usize })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repairs_that_do_not_help_get_rarer() {
        let start = Instant::now();
        let mut repairs = Repairs::default();
        let mut at = |second: u64| repairs.allow_at("a", start + Duration::from_secs(second));
        let when: Vec<u64> = (0..400).filter(|s| at(*s)).collect();
        assert_eq!(when, [0, 5, 15, 35, 75, 155, 235, 315, 395]);
        assert!(at(395 + 321) && at(395 + 326), "quick again after a long time without trouble");
        assert!(repairs.allow_at("b", start), "each on its own");
    }

    #[test]
    fn audio_that_stops_or_keeps_skipping_is_broken() {
        // Callbacks and jumps in time in each second, for 12 seconds.
        let breaks = |callbacks: u64, jumps: u64| {
            let shared = Arc::new(Shared::new());
            let mut pulse = Pulse::new(shared.clone());
            let start = Instant::now();
            (1..=12).any(|second| {
                shared.callbacks.fetch_add(callbacks, Relaxed);
                shared.discontinuities.fetch_add(jumps, Relaxed);
                pulse.broken_at(start + Duration::from_secs(second))
            })
        };
        assert!(!breaks(190, 0));
        assert!(!breaks(190, 3), "a few gaps are no reason to interrupt everything");
        assert!(breaks(6, 6), "what a stuck Bluetooth capture does");
        assert!(breaks(0, 0));
    }
}
