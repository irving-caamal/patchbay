//! Requests from the window: one JSON object per line, answered with the status.
//! docs/PROTOCOL.md describes every field; change both together.
use crate::audio::mixer::{Wire, CHANNELS};
#[cfg(feature = "test-recording")]
use crate::audio::mixer::{Shared, CAPTURE_SAMPLES};
use crate::devices::{clean_name, edit_devices, new_uid};
use crate::macos::hal::{self, driver::Virtual};
use crate::settings::{check_wires, Kind, Source};
use crate::state::{monitor_key, State};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

const MAX_DEVICES: usize = 16;
const MAX_CHANNELS: u32 = 64;

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Request {
    /// The virtual device that the settings below apply to.
    device: Option<String>,
    running: Option<bool>,
    /// Volume of all of `device`, from 0 to 1.
    volume: Option<f32>,
    /// Add a source to `device`.
    add: Option<NewSource>,
    /// The source that `on`, `gain`, `mute` and `remove_source` apply to.
    source: Option<u32>,
    on: Option<bool>,
    gain: Option<f32>,
    /// Apps only: keep the app from its normal output while it is captured.
    mute: Option<bool>,
    wires: Option<Vec<Wire>>,
    remove_source: bool,
    /// Tests only: record this many seconds of what the virtual device delivers.
    #[cfg(feature = "test-recording")]
    capture: Option<Capture>,
    /// Name of a new device.
    create: Option<String>,
    /// New name for `device`.
    rename: Option<String>,
    /// New channel count for `device`.
    channels: Option<u32>,
    /// Remove `device`.
    remove: bool,
    quit: bool,
}

#[derive(Deserialize)]
struct NewSource {
    kind: Kind,
    target: String,
}

#[cfg(feature = "test-recording")]
#[derive(Deserialize)]
struct Capture {
    path: String,
    seconds: f64,
    /// Channel pair to record.
    #[serde(default)]
    pair: usize,
}

/// Answers one connection until it closes.
pub fn serve(stream: UnixStream, state: Arc<State>, wake: Sender<()>) {
    let Ok(mut writer) = stream.try_clone() else { return };
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new();
        match reader.by_ref().take(64 * 1024).read_line(&mut line) {
            Ok(n) if n > 0 => {}
            _ => return,
        }
        let mut quit = false;
        let result = serde_json::from_str::<Request>(&line).map_err(|e| e.to_string()).and_then(|r| {
            quit = r.quit;
            handle(r, &state, &wake)
        });
        let mut reply = status(&state);
        match result {
            Ok(Some(uid)) => reply["created"] = json!(uid),
            Ok(None) => {}
            Err(e) => reply["request_error"] = json!(e),
        }
        if writeln!(writer, "{reply}").is_err() {
            return;
        }
        if quit {
            std::process::exit(0); // Core Audio removes our private device and tap
        }
    }
}

/// Carries out one request. Returns the UID of a device it created, or what to tell the user.
fn handle(r: Request, state: &State, wake: &Sender<()>) -> Result<Option<String>, String> {
    let mut created = None;
    if let Some(name) = r.create {
        let (uid, name) = (new_uid()?, clean_name(&name)?);
        edit_devices(state, |l| {
            if l.len() >= MAX_DEVICES {
                return Err(format!("You can have up to {MAX_DEVICES} devices"));
            }
            // An older driver reports no channel counts and ignores them.
            l.push(Virtual { uid: uid.clone(), name, channels: Some(2), ..Default::default() });
            state.routes.lock().unwrap().entry(uid.clone()).or_default().ensure_pass(2);
            Ok(())
        })?;
        state.save();
        created = Some(uid);
        let _ = wake.send(());
    }
    let Some(uid) = r.device else { return Ok(created) };
    if !state.snap.lock().unwrap().devices.iter().any(|d| d.uid == uid) {
        return Err("That device no longer exists".into());
    }
    if let Some(name) = r.rename {
        let name = clean_name(&name)?;
        edit_devices(state, |l| {
            l.iter_mut().find(|d| d.uid == uid).ok_or("That device no longer exists")?.name = name;
            Ok(())
        })?;
    }
    if let Some(n) = r.channels {
        if !(2..=MAX_CHANNELS).contains(&n) || n % 2 != 0 {
            return Err(format!("Choose an even number of channels, from 2 to {MAX_CHANNELS}"));
        }
        edit_devices(state, |l| {
            let d = l.iter_mut().find(|d| d.uid == uid).ok_or("That device no longer exists")?;
            let count = d.channels.as_mut().ok_or("Update the Patchbay driver to use more than 2 channels")?;
            let before = std::mem::replace(count, n);
            state.routes.lock().unwrap().entry(uid.clone()).or_default().resize_pass(before, n);
            Ok(())
        })?;
        state.save();
        // The driver changes the device a moment later; the mix then has to follow.
        for _ in 0..50 {
            if hal::devices().iter().any(|d| d.uid == uid && d.out_channels == n as usize) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = wake.send(());
    }
    if r.remove {
        // Stop our own audio first, then take the device away.
        if let Some(route) = state.routes.lock().unwrap().get_mut(&uid) {
            route.running = false;
        }
        let _ = wake.send(());
        for _ in 0..100 {
            if !state.snap.lock().unwrap().health.get(&uid).is_some_and(|h| h.active) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        edit_devices(state, |l| {
            l.retain(|d| d.uid != uid);
            Ok(())
        })?;
        state.routes.lock().unwrap().remove(&uid);
        let own = format!("{uid}#");
        state.shared.lock().unwrap().retain(|k, _| *k != uid && !k.starts_with(&own));
        state.strips.lock().unwrap().retain(|k, _| k.0 != uid);
        state.save();
        let _ = wake.send(());
        return Ok(created);
    }
    // Look the name up before taking the routes lock.
    let add = r.add.map(|a| {
        let snap = state.snap.lock().unwrap();
        let name = match a.kind {
            Kind::App => snap.apps.iter().find(|x| x.key == a.target).map(|x| x.name.clone()),
            Kind::Mic | Kind::Monitor => {
                let list = if a.kind == Kind::Mic { &snap.mics } else { &snap.outputs };
                list.iter().find(|x| x["uid"] == json!(a.target)).and_then(|x| x["name"].as_str().map(String::from))
            }
            Kind::Pass => snap.driver.then(|| "Pass-Thru".into()),
        };
        // Whatever is played to a virtual output comes straight back from it.
        let echoes = snap.outputs.iter().any(|x| x["uid"] == json!(a.target) && x["virtual"] == json!(true));
        let channels = snap.devices.iter().find(|d| d.uid == uid).and_then(|d| d.channels).unwrap_or(2);
        let target = if a.kind == Kind::Pass { "pass".into() } else { a.target };
        (a.kind, target, name, echoes, channels)
    });
    if r.running.is_some() || r.volume.is_some() || add.is_some() || r.source.is_some() {
        let mut rebuild = r.running.is_some();
        let mut pass = false;
        {
            let mut routes = state.routes.lock().unwrap();
            let route = routes.entry(uid.clone()).or_default();
            route.running = r.running.unwrap_or(route.running);
            if let Some(v) = r.volume.filter(|v| v.is_finite()) {
                route.volume = v.clamp(0.0, 1.0);
                state.shared(&uid).out.set_gain(route.volume);
                pass = route.sources.iter().any(|s| s.kind == Kind::Pass);
            }
            if let Some((kind, target, name, echoes, channels)) = add {
                let name = name.ok_or("That app, microphone or output is no longer available")?;
                if echoes && route.sources.iter().any(|s| s.target == target && s.kind != kind) {
                    return Err(format!("{name} can't be both a source and a monitor here. It would feed back into itself."));
                }
                route.add(kind, target, name, channels)?;
                pass |= kind == Kind::Pass;
                rebuild = true;
            }
            if let Some(id) = r.source {
                let i = route.sources.iter().position(|s| s.id == id).ok_or("That source was already removed")?;
                pass |= route.sources[i].kind == Kind::Pass;
                if r.remove_source {
                    route.sources.remove(i);
                    state.strips.lock().unwrap().remove(&(uid.clone(), id));
                    state.shared.lock().unwrap().remove(&monitor_key(&uid, id));
                    rebuild = true;
                } else {
                    let s = &mut route.sources[i];
                    let strip = state.strip(&uid, s);
                    let on = r.on.unwrap_or(s.on);
                    let mute = r.mute.unwrap_or(s.mute);
                    if mute && s.kind != Kind::App {
                        return Err("Only apps can be muted".into());
                    }
                    // Control starts and stops monitors, and mutes apps.
                    rebuild |= mute != s.mute || (s.kind == Kind::Monitor || mute) && on != s.on;
                    s.mute = mute;
                    s.on = on;
                    strip.on.store(s.on, Relaxed);
                    if let Some(w) = r.wires {
                        s.wires = check_wires(w)?;
                        strip.set_wires(&s.wires);
                    }
                    if let Some(g) = r.gain {
                        strip.set_gain(g);
                        s.gain = strip.gain();
                    }
                }
            }
        }
        state.save();
        if pass {
            edit_devices(state, |_| Ok(()))?;
        }
        if rebuild {
            let _ = wake.send(());
        }
    }
    #[cfg(feature = "test-recording")]
    if let Some(c) = r.capture {
        let shared = state.shared(&uid);
        let rate = state.snap.lock().unwrap().health.get(&uid).map_or(0.0, |h| h.sample_rate);
        capture(&c, &shared, rate)?;
    }
    Ok(created)
}

/// Everything the window shows.
fn status(state: &State) -> Value {
    *state.asked_at.lock().unwrap() = Instant::now();
    let pass_levels = state.pass_levels.lock().unwrap().clone();
    let snap = state.snap.lock().unwrap().clone();
    let routes = state.routes.lock().unwrap().clone();
    let mut v = serde_json::to_value(&snap).unwrap();
    v["pid"] = json!(std::process::id());
    v["version"] = json!(env!("CARGO_PKG_VERSION"));
    v["devices"] = snap
        .devices
        .iter()
        .map(|d| {
            let r = routes.get(&d.uid).cloned().unwrap_or_default();
            let sh = state.shared(&d.uid);
            let health = snap.health.get(&d.uid).cloned().unwrap_or_default();
            let mut o = serde_json::to_value(&health).unwrap();
            o["uid"] = json!(d.uid);
            o["name"] = json!(d.name);
            o["running"] = json!(r.running);
            o["volume"] = json!(r.volume);
            o["channels"] = json!(d.channels.unwrap_or(2));
            o["resizable"] = json!(snap.driver && d.channels.is_some());
            let list = |monitors: bool| -> Value {
                let picked = r.sources.iter().filter(|s| (s.kind == Kind::Monitor) == monitors);
                let show = |s: &Source| {
                    let strip = state.strip(&d.uid, s);
                    let mut o = json!({"id": s.id, "kind": s.kind, "target": s.target, "name": s.name, "note": health.source_notes.get(&s.id),
                        "on": strip.on.load(Relaxed), "gain": strip.gain(), "mute": s.mute, "peak": strip.peak(), "wires": s.wires});
                    if s.kind == Kind::Pass {
                        let levels = pass_levels.get(&d.uid).cloned().unwrap_or_default();
                        o["peak"] = json!(levels.iter().fold(0f32, |a, b| a.max(*b)));
                        o["peaks"] = json!(levels);
                        if d.thru.is_none() {
                            o["note"] = json!("Update the Patchbay driver to change this. Until then, sound from apps always goes straight across.");
                        }
                    }
                    if monitors {
                        o["active"] = json!(health.monitoring.contains(&s.id));
                        o["discontinuities"] = json!(state.shared(&monitor_key(&d.uid, s.id)).discontinuities.load(Relaxed));
                    }
                    o
                };
                picked.map(show).collect()
            };
            o["sources"] = list(false);
            o["monitors"] = list(true);
            o["out_peak"] = json!(sh.out.peak());
            let received = sh.received();
            o["received_peak"] = json!(received.iter().fold(0f32, |a, b| a.max(*b)));
            o["received_peaks"] = json!(&received[..(d.channels.unwrap_or(2) as usize).clamp(1, CHANNELS)]);
            o["callbacks"] = json!(sh.callbacks.load(Relaxed));
            o["discontinuities"] = json!(sh.discontinuities.load(Relaxed));
            o
        })
        .collect();
    v
}

#[cfg(feature = "test-recording")]
fn capture(c: &Capture, shared: &Shared, rate: f64) -> Result<(), String> {
    let samples = ((c.seconds.clamp(0.1, 3.9) * rate) as usize * 2).min(CAPTURE_SAMPLES);
    if samples == 0 {
        return Err("Audio is not running".into());
    }
    let start = CAPTURE_SAMPLES - samples;
    shared.capture_pair.store(c.pair, Relaxed);
    shared.capture_pos.store(start, Relaxed);
    let deadline = Instant::now() + Duration::from_secs(12);
    while shared.capture_pos.load(Relaxed) < CAPTURE_SAMPLES {
        if Instant::now() > deadline {
            return Err("Capture timed out".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let bytes: Vec<u8> = shared.capture[start..].iter().flat_map(|s| s.load(Relaxed).to_le_bytes()).collect();
    std::fs::write(&c.path, bytes).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documented_requests_are_understood() {
        let doc = include_str!("../../docs/PROTOCOL.md");
        let examples: Vec<&str> = doc.split("```json request\n").skip(1).flat_map(|b| b.split("```").next().unwrap().lines()).collect();
        assert!(examples.len() > 10);
        for e in examples {
            assert!(serde_json::from_str::<Request>(e).is_ok(), "{e}");
        }
    }

    #[test]
    #[cfg(not(feature = "test-recording"))]
    fn normal_builds_cannot_record_to_a_file() {
        assert!(serde_json::from_str::<Request>(r#"{"capture":{"path":"/tmp/x","seconds":1}}"#).is_err());
    }
}
