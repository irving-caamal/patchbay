//! The window. It only sends settings to the audio process and shows its status.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

static STARTING: Mutex<()> = Mutex::new(());

fn dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Library/Application Support/Patchbay")
}

fn send(req: &Value) -> Result<Value, String> {
    let e = |e: std::io::Error| e.to_string();
    let mut s = UnixStream::connect(dir().join("engine.sock")).map_err(e)?;
    s.set_read_timeout(Some(Duration::from_secs(5))).map_err(e)?;
    writeln!(s, "{req}").map_err(e)?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).map_err(e)?;
    serde_json::from_str(&line).map_err(|e| e.to_string())
}

fn start_engine() -> Result<(), String> {
    let _one = STARTING.lock().unwrap_or_else(|p| p.into_inner());
    if let Ok(status) = send(&json!({})) {
        if status["version"] == json!(env!("CARGO_PKG_VERSION")) {
            return Ok(());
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
    let log = std::fs::File::create(dir().join("engine.log")).map_err(e)?;
    let exe = std::env::current_exe().map_err(e)?.with_file_name("patchbay-engine");
    let mut cmd = Command::new(exe);
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(log);
    // Its own session, so it keeps running after this window closes.
    unsafe {
        cmd.pre_exec(|| if libc::setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
    }
    cmd.spawn().map_err(e)?;
    for _ in 0..50 {
        std::thread::sleep(Duration::from_millis(40));
        if send(&json!({})).is_ok() {
            return Ok(());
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

fn main() {
    // The window shows any error itself when it asks for the status.
    let _ = start_engine();
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![engine])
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
