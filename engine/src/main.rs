//! Patchbay's audio process. It outlives the window and is controlled with one
//! JSON object per line over a Unix socket; every request returns the status.
//!
//! From the top down: `server` and `control` use `devices`, `state` and `settings`,
//! which use `audio`, which uses `macos`. Nothing uses a layer above its own.
//! `log` is for everyone, and `supervise` runs all of it. docs/ARCHITECTURE.md has the whole picture.
mod audio;
mod control;
mod devices;
mod log;
mod macos;
mod server;
mod settings;
mod state;
mod supervise;

use macos::permissions;
use state::State;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == permissions::ASK) {
        let pids: Vec<i32> = args[1..].iter().filter_map(|a| a.parse().ok()).collect();
        std::process::exit(permissions::ask_for_capture(&pids));
    }
    if args.first().is_none_or(|a| a != supervise::RUN) {
        std::process::exit(supervise::supervise());
    }
    let home = std::env::var("HOME").expect("HOME is set");
    let dir = std::path::Path::new(&home).join("Library/Application Support/Patchbay");
    std::fs::create_dir_all(&dir).expect("create support folder");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("protect support folder");
    let sock = dir.join("engine.sock");
    if UnixStream::connect(&sock).is_ok() {
        return; // already running
    }
    let _ = std::fs::remove_file(&sock);
    let listener = UnixListener::bind(&sock).expect("open control socket");

    let file = dir.join("routes.json");
    let routes = settings::open_routes(&file);
    let state = Arc::new(State {
        file,
        routes: Mutex::new(routes),
        shared: Default::default(),
        strips: Default::default(),
        snap: Default::default(),
        pass_levels: Default::default(),
        asked_at: Mutex::new(Instant::now()),
        editing: Default::default(),
    });
    let (tx, rx) = channel();
    let s = state.clone();
    std::thread::spawn(move || devices::watch_levels(s));
    let s = state.clone();
    std::thread::spawn(move || {
        control::control(s, rx);
        std::process::exit(1);
    });
    for stream in listener.incoming().flatten() {
        let (s, tx) = (state.clone(), tx.clone());
        std::thread::spawn(move || server::serve(stream, s, tx));
    }
}
