//! Starts the engine again if it crashes, so that sound comes back without the window.
//!
//! The process people start is this one. It touches no audio itself; it runs the
//! same program with `--run` and waits for it.
use crate::log::log;
use std::io;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitStatus};
use std::time::{Duration, Instant};

pub const RUN: &str = "--run";

/// Give up after this many crashes within `WINDOW`, instead of failing forever.
const CRASHES: usize = 5;
const WINDOW: Duration = Duration::from_secs(60);
const PAUSE: Duration = Duration::from_secs(1);

/// Returns the exit code for this process.
pub fn supervise() -> i32 {
    keep_running(|| Command::new(std::env::current_exe()?).arg(RUN).status(), PAUSE)
}

fn keep_running(mut run: impl FnMut() -> io::Result<ExitStatus>, pause: Duration) -> i32 {
    let mut crashes: Vec<Instant> = vec![];
    loop {
        match run() {
            // It was asked to stop, by the window or by macOS.
            Ok(s) if s.success() || s.signal() == Some(libc::SIGTERM) => return 0,
            Ok(s) => log!("the audio process stopped unexpectedly ({s})"),
            Err(e) => log!("could not run the audio process: {e}"),
        }
        crashes.retain(|at| at.elapsed() < WINDOW);
        crashes.push(Instant::now());
        if crashes.len() >= CRASHES {
            log!("giving up after {CRASHES} crashes; open Patchbay to try again");
            return 1;
        }
        std::thread::sleep(pause);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs each script in turn. Returns the exit code and how many ran.
    fn run(scripts: &[&str]) -> (i32, usize) {
        let mut n = 0;
        let code = keep_running(
            || {
                n += 1;
                Command::new("sh").args(["-c", scripts[(n - 1).min(scripts.len() - 1)]]).status()
            },
            Duration::ZERO,
        );
        (code, n)
    }

    #[test]
    fn crashes_are_restarted_and_requests_to_stop_are_not() {
        assert_eq!(run(&["exit 0"]), (0, 1));
        assert_eq!(run(&["kill -TERM $$"]), (0, 1));
        assert_eq!(run(&["kill -ABRT $$", "exit 1", "exit 0"]), (0, 3));
    }

    #[test]
    fn gives_up_when_it_keeps_crashing() {
        assert_eq!(run(&["exit 1"]), (1, CRASHES));
    }
}
