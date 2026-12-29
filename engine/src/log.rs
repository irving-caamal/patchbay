//! Lines in engine.log, with the time. The window's shell opens the file as our error output.
//! Never call these from an audio thread.
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Writes a line.
macro_rules! log {
    ($($a:tt)*) => { $crate::log::write(&format!($($a)*)) };
}

/// Writes a line that may come back every second, at most once a minute.
macro_rules! log_repeating {
    ($($a:tt)*) => {{
        let line = format!($($a)*);
        if $crate::log::is_due(&line) {
            $crate::log::write(&line);
        }
    }};
}
pub(crate) use {log, log_repeating};

const QUIET: Duration = Duration::from_secs(60);

pub fn write(line: &str) {
    eprintln!("{} {line}", now());
}

pub fn is_due(line: &str) -> bool {
    static SEEN: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
    due(SEEN.lock().unwrap().get_or_insert_default(), line, Instant::now())
}

fn due(seen: &mut HashMap<String, Instant>, line: &str, now: Instant) -> bool {
    seen.retain(|_, at| now.duration_since(*at) < QUIET);
    if seen.contains_key(line) {
        return false;
    }
    seen.insert(line.into(), now);
    true
}

/// Local time, such as `2026-01-31 20:15:09`.
fn now() -> String {
    let mut buf = [0u8; 32];
    let n = unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        libc::strftime(buf.as_mut_ptr().cast(), buf.len(), c"%Y-%m-%d %H:%M:%S".as_ptr(), &tm)
    };
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repeated_line_is_written_once_a_minute() {
        let (mut seen, start) = (HashMap::new(), Instant::now());
        let at = |s| start + Duration::from_secs(s);
        assert!(due(&mut seen, "a", at(0)) && due(&mut seen, "b", at(1)));
        assert!(!due(&mut seen, "a", at(1)) && !due(&mut seen, "a", at(59)));
        assert!(due(&mut seen, "a", at(60)));
        assert_eq!(due(&mut seen, "c", at(500)).then_some(seen.len()), Some(1)); // old lines are forgotten
    }

    #[test]
    fn lines_start_with_the_time() {
        let t = now();
        assert!(t.len() == 19 && t.starts_with("20") && t.as_bytes()[10] == b' ', "{t}");
    }
}
