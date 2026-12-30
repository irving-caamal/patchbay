//! Asks macOS for microphone and app-capture access without freezing our own audio.
use crate::log::log_repeating;
use super::hal::{self, Aggregate, BufferList, Io, MicAccess, Place, Tap};
use serde_json::json;
use std::ffi::c_void;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Reading a virtual device counts as using a microphone, so monitors need this too.
pub fn mic_note(asked: &mut bool) -> Option<&'static str> {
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
    /// The last try failed without an answer. Try again.
    Failed,
    Asking {
        again: bool,
    },
    Settled,
}

static CAPTURE_ACCESS: Mutex<CaptureAccess> = Mutex::new(CaptureAccess::NotAsked);

/// macOS cannot tell us whether app capture is allowed; it asks when a capture first starts, and
/// holds that start until answered. Any other request about the held device waits too, even
/// listing the devices, so the first capture is made by a separate process.
pub fn capture_note(processes: &[hal::Id]) -> Option<&'static str> {
    let mut access = CAPTURE_ACCESS.lock().unwrap();
    if matches!(*access, CaptureAccess::NotAsked | CaptureAccess::Failed) && !processes.is_empty() {
        *access = CaptureAccess::Asking { again: *access == CaptureAccess::Failed };
        let pids: Vec<String> = hal::pids(processes).iter().map(|p| p.to_string()).collect();
        std::thread::spawn(move || {
            let done = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg(ASK).args(pids).output());
            let problem = match done {
                Ok(o) if o.status.success() => None,
                Ok(o) => Some(String::from_utf8_lossy(&o.stderr).trim().to_string()),
                Err(e) => Some(e.to_string()),
            };
            if let Some(p) = &problem {
                // The app may just have closed: ask again with the next one, but not at once.
                log_repeating!("could not capture an app yet: {p}");
                std::thread::sleep(Duration::from_secs(5));
            }
            *CAPTURE_ACCESS.lock().unwrap() = if problem.is_none() { CaptureAccess::Settled } else { CaptureAccess::Failed };
        });
    }
    match *access {
        CaptureAccess::Settled => None,
        CaptureAccess::Failed | CaptureAccess::Asking { again: true } => Some("Could not capture this app yet. Trying again. If macOS asks for permission, allow it."),
        CaptureAccess::NotAsked | CaptureAccess::Asking { again: false } => Some("Waiting for you to allow audio capture."),
    }
}

/// Tells this program to make one capture, so that macOS asks about it, and exit.
pub const ASK: &str = "--ask-for-app-capture";
/// The separate process of `capture_note`. Never outlives the engine that started it.
pub fn ask_for_capture(pids: &[i32]) -> i32 {
    let parent = std::os::unix::process::parent_id();
    std::thread::spawn(move || loop {
        if std::os::unix::process::parent_id() != parent {
            std::process::exit(1);
        }
        std::thread::sleep(Duration::from_millis(200));
    });
    let processes: Vec<hal::Id> = hal::processes().iter().filter(|p| pids.contains(&p.pid)).map(|p| p.id).collect();
    let done = if processes.is_empty() { Err("The app has closed".into()) } else { try_capture(&processes) };
    match done {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}"); // for the engine, which logs it
            1
        }
    }
}

/// Captures from the processes and throws the sound away.
fn try_capture(processes: &[hal::Id]) -> Result<(), String> {
    unsafe extern "C" fn ignore(_: hal::Id, _: *const c_void, _: *const BufferList, _: *const f64, _: *mut BufferList, _: *const c_void, _: *mut c_void) -> i32 {
        0
    }
    let tap = Tap::new(processes, &Place::Everywhere)?;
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
