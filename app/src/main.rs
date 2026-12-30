//! The window. It only sends settings to the audio process and shows its status.
//! With `--login` it opens no window and only starts the audio process.
use objc2::encode::{Encoding, RefEncode};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSData, NSDataBase64EncodingOptions, NSDictionary, NSPoint, NSRect, NSSize, NSString};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

static STARTING: Mutex<()> = Mutex::new(());

/// macOS runs the file at this path when the user logs in.
const LOGIN_ITEM: &str = "Library/LaunchAgents/io.github.irving-caamal.patchbay.login.plist";
const LOGIN: &str = "--login";

/// Pixels across an app icon.
const ICON: f64 = 64.0;
/// NSBitmapImageFileTypePNG
const PNG: usize = 4;

#[repr(C)]
struct CGImage([u8; 0]);
unsafe impl RefEncode for CGImage {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

fn dir() -> PathBuf {
    home().join("Library/Application Support/Patchbay")
}

/// Sends one request to the audio process and waits for its reply.
fn send(req: &Value) -> Result<Value, String> {
    let e = |e: std::io::Error| e.to_string();
    let mut s = UnixStream::connect(dir().join("engine.sock")).map_err(e)?;
    s.set_read_timeout(Some(Duration::from_secs(5))).map_err(e)?;
    writeln!(s, "{req}").map_err(e)?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).map_err(e)?;
    serde_json::from_str(&line).map_err(|e| e.to_string())
}

/// Returns the audio process if it had to be started.
fn start_engine() -> Result<Option<Child>, String> {
    let _one = STARTING.lock().unwrap_or_else(|p| p.into_inner());
    if let Ok(status) = send(&json!({})) {
        if status["version"] == json!(env!("CARGO_PKG_VERSION")) {
            return Ok(None);
        }
        // Left running by another version of Patchbay. It does not reply to this.
        let _ = send(&json!({"quit": true}));
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(40));
            if send(&json!({})).is_err() {
                break;
            }
        }
    }
    let e = |e: std::io::Error| format!("Could not start the audio process: {e}");
    std::fs::create_dir_all(dir()).map_err(e)?;
    // Keep the last log: it says why the audio process had to be started again.
    let log = dir().join("engine.log");
    let _ = std::fs::rename(&log, dir().join("engine.previous.log"));
    let log = std::fs::File::create(log).map_err(e)?;
    let exe = std::env::current_exe().map_err(e)?.with_file_name("patchbay-engine");
    let mut cmd = Command::new(exe);
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(log);
    // Its own session, so it keeps running after this window closes.
    unsafe {
        cmd.pre_exec(|| if libc::setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
    }
    let child = cmd.spawn().map_err(e)?;
    for _ in 0..50 {
        std::thread::sleep(Duration::from_millis(40));
        if send(&json!({})).is_ok() {
            return Ok(Some(child));
        }
    }
    Err("The audio process did not respond".into())
}

#[tauri::command(async)]
fn engine(req: Value) -> Result<Value, String> {
    send(&req).or_else(|_| {
        start_engine()?;
        send(&req)
    })
}

/// The icon Finder shows for an app, as an image the page can use.
#[tauri::command(async)]
fn icon(path: String) -> Option<String> {
    if !std::path::Path::new(&path).exists() {
        return None; // macOS would answer with a blank page
    }
    objc2::rc::autoreleasepool(|_| unsafe {
        let workspace: Retained<AnyObject> = msg_send![class!(NSWorkspace), sharedWorkspace];
        let image: Option<Retained<AnyObject>> = msg_send![&*workspace, iconForFile: &*NSString::from_str(&path)];
        // Twice the size on screen, for Retina displays.
        let mut size = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(ICON, ICON));
        let none = std::ptr::null::<AnyObject>();
        let cg: *const CGImage = msg_send![&*image?, CGImageForProposedRect: &mut size, context: none, hints: none];
        if cg.is_null() {
            return None;
        }
        let rep: Allocated<AnyObject> = msg_send![class!(NSBitmapImageRep), alloc];
        let rep: Option<Retained<AnyObject>> = msg_send![rep, initWithCGImage: cg];
        let png: Option<Retained<NSData>> = msg_send![&*rep?, representationUsingType: PNG, properties: &*NSDictionary::<NSString, AnyObject>::new()];
        Some(format!("data:image/png;base64,{}", png?.base64EncodedStringWithOptions(NSDataBase64EncodingOptions(0))))
    })
}

/// The file that makes macOS run this app with `--login`.
fn login_item(exe: &str) -> String {
    let exe = exe.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>io.github.irving-caamal.patchbay.login</string>
<key>AssociatedBundleIdentifiers</key><string>io.github.irving-caamal.patchbay</string>
<key>ProgramArguments</key><array><string>{exe}</string><string>{LOGIN}</string></array>
<key>LimitLoadToSessionType</key><string>Aqua</string>
<key>ProcessType</key><string>Interactive</string>
<key>RunAtLoad</key><true/>
</dict></plist>
"#
    )
}

/// Turns starting at login on or off, or only says whether it is on for this copy of the app.
#[tauri::command(async)]
fn at_login(set: Option<bool>) -> Result<bool, String> {
    let e = |e: std::io::Error| format!("Could not change what starts at login: {e}");
    let file = home().join(LOGIN_ITEM);
    let exe = std::env::current_exe().map_err(e)?;
    let item = login_item(&exe.to_string_lossy());
    match set {
        Some(true) => {
            std::fs::create_dir_all(file.parent().unwrap()).map_err(e)?;
            std::fs::write(&file, &item).map_err(e)?;
        }
        Some(false) if file.exists() => std::fs::remove_file(&file).map_err(e)?,
        _ => {}
    }
    Ok(std::fs::read_to_string(&file).is_ok_and(|now| now == item))
}

/// Whether any device was left on. Without one there is nothing to start.
fn left_on(settings: &[u8]) -> bool {
    serde_json::from_slice::<Value>(settings).is_ok_and(|v| v.as_object().is_some_and(|d| d.values().any(|r| r["running"] == json!(true))))
}

fn start_at_login() {
    if !std::fs::read(dir().join("routes.json")).is_ok_and(|s| left_on(&s)) {
        return;
    }
    match start_engine() {
        // Stay: macOS looks up microphone permission through the program that started the audio.
        Ok(Some(mut engine)) => drop(engine.wait()),
        Ok(None) => {}
        Err(e) => eprintln!("{e}"),
    }
}

fn main() {
    if std::env::args().nth(1).is_some_and(|a| a == LOGIN) {
        return start_at_login();
    }
    // The window shows any error itself when it asks for the status.
    let _ = start_engine();
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![engine, at_login, icon])
        .build(tauri::generate_context!())
        .expect("start Patchbay")
        .run(|_, event| {
            if let tauri::RunEvent::Exit = event {
                // Leave audio running if it is on; otherwise do not linger.
                if send(&json!({})).is_ok_and(|s| s["devices"].as_array().is_some_and(|d| d.iter().all(|d| d["running"] == json!(false)))) {
                    let _ = send(&json!({"quit": true}));
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_have_an_icon() {
        let image = icon("/System/Applications/Calculator.app".into()).unwrap();
        // Every PNG starts like this.
        assert!(image.starts_with("data:image/png;base64,iVBORw0KGgo") && image.len() > 1000);
        assert!(image.len() < 60_000, "{} bytes", image.len());
        assert_eq!(icon("/Not here.app".into()), None);
    }

    #[test]
    fn login_starts_audio_only_if_a_device_was_left_on() {
        assert!(left_on(br#"{"a":{"running":false},"b":{"running":true}}"#));
        assert!(!left_on(br#"{"a":{"running":false},"b":{}}"#));
        assert!(!left_on(b"{}") && !left_on(b"broken"));
    }

    #[test]
    fn login_item_is_valid_and_escapes_the_path() {
        let mut lint = Command::new("plutil").args(["-lint", "-"]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
        write!(lint.stdin.take().unwrap(), "{}", login_item("/A & B/<x>")).unwrap();
        assert!(lint.wait().unwrap().success());
        assert!(login_item("/A & B/<x>").contains("<string>/A &amp; B/&lt;x&gt;</string><string>--login</string>"));
    }
}
