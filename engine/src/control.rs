//! Keeps the running audio matching the settings, as devices and apps come and go.
use crate::log::{log, log_repeating};
use crate::audio::graph::{AppPlan, Graph, Plan, Played};
use crate::audio::monitor::{MonitorGraph, MonitorPlan};
use crate::audio::Repairs;
use crate::devices::{follow_pass, virtual_devices};
use crate::macos::hal::{self, driver, MicAccess};
use crate::macos::permissions::{capture_note, mic_note};
use crate::macos::apps;
use crate::settings::{Kind, Route, Source};
use crate::state::{monitor_key, Health, Snapshot, State};
use serde_json::json;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

/// Owns the audio graphs. Re-checks once a second so that devices and apps can come and go.
pub fn control(state: Arc<State>, wake: Receiver<()>) {
    let mut graphs: HashMap<String, (Plan, Graph)> = HashMap::new();
    let mut monitors = Monitors::default();
    let mut repairs = Repairs::default();
    let mut asked = false;
    loop {
        let devices = hal::devices();
        let app_list = apps::list();
        let (driver, virtuals) = virtual_devices(&devices);
        if driver {
            follow_pass(&state, &virtuals);
        }
        let ours = |d: &hal::Device| d.aggregate || d.uid.starts_with("patchbay.") || virtuals.iter().any(|v| v.uid == d.uid);
        let outputs = devices
            .iter()
            .filter(|d| d.outputs > 0 && !ours(d))
            .map(|d| json!({"uid": d.uid, "name": d.name, "channels": d.out_channels, "virtual": d.is_virtual}))
            .collect();
        let mics = devices
            .iter()
            .filter(|d| d.inputs > 0 && !ours(d))
            .map(|d| json!({"uid": d.uid, "name": d.name, "channels": d.in_channels}))
            .collect();
        let routes = state.routes.lock().unwrap().clone();
        let mut health = HashMap::new();
        let mut captured: Vec<Vec<hal::Id>> = vec![];
        monitors.running.retain(|(uid, _), _| virtuals.iter().any(|v| v.uid == *uid));
        graphs.retain(|uid, _| virtuals.iter().any(|v| v.uid == *uid));
        for v in &virtuals {
            let route = routes.get(&v.uid).cloned().unwrap_or_default();
            let mut h = Health::default();
            let mut plan = None;
            let mut processes = vec![];
            if route.running {
                if hal::mic_access() == MicAccess::NotAsked {
                    // Starting now would make macOS hold our start, and every request to our
                    // driver, until the question is answered. Pass-Thru works meanwhile.
                    h.note = mic_note(&mut asked).map(Into::into);
                } else if let Some(out) = devices.iter().find(|d| d.uid == v.uid) {
                    let p;
                    (p, processes) = make_plan(&route, out, &devices, &app_list, &mut h.source_notes, &mut asked, |s| Capturing {
                        heard: state.strip(&v.uid, s).heard(),
                        from: graphs.get(&v.uid).and_then(|(p, _)| p.apps.iter().find(|a| a.source == s.id && a.app == s.target)).map(|a| a.devices.clone()),
                    });
                    plan = Some(p);
                } else {
                    h.note = Some("Waiting for macOS to add this device.".into());
                }
            }
            if graphs.get_mut(&v.uid).is_some_and(|(_, g)| g.pulse.broken()) && repairs.allow(&v.uid) {
                log_repeating!("{}: audio stopped or stuck, restarting", v.uid);
                graphs.remove(&v.uid);
            }
            if graphs.get(&v.uid).map(|g| &g.0) == plan.as_ref() {
                if let Some((_, g)) = graphs.get_mut(&v.uid) {
                    for (taps, (p, mute)) in g.taps.iter_mut().zip(&processes) {
                        for tap in taps {
                            if let Err(e) = tap.update(p, *mute) {
                                log_repeating!("{}: {e}", v.uid);
                                h.error = Some(e);
                            }
                        }
                    }
                }
            } else {
                // macOS gets stuck if the capture of a Bluetooth output starts while this device is
                // already playing to it. So those monitors wait: they start again below.
                let captures = |output: &str| plan.iter().flat_map(|p| &p.apps).any(|a| a.captures(output));
                monitors.running.retain(|(uid, _), (m, _)| *uid != v.uid || !captures(&m.output_uid));
                graphs.remove(&v.uid); // stop the old graph before starting its replacement
                let shared = state.shared(&v.uid);
                shared.clear_meters();
                for s in &route.sources {
                    state.strip(&v.uid, s).clear();
                }
                if let Some(p) = plan {
                    let strip = |id| route.sources.iter().find(|s| s.id == id).map(|s| state.strip(&v.uid, s));
                    let processes: Vec<_> = processes.iter().map(|p| p.0.clone()).collect();
                    {
                        // Not from `route`, which may be older than the last request.
                        let routes = state.routes.lock().unwrap();
                        shared.out.set_gain(routes.get(&v.uid).map_or(1.0, |r| r.volume));
                    }
                    match Graph::build(&p, &processes, &shared, strip) {
                        Ok(g) => {
                            log!("started {p:?}");
                            graphs.insert(v.uid.clone(), (p, g));
                        }
                        Err(e) => {
                            log_repeating!("{}: {e}", v.uid);
                            h.error = Some(e)
                        }
                    }
                }
            }
            if let Some(g) = graphs.get(&v.uid) {
                h.active = true;
                h.sample_rate = hal::sample_rate(g.1.device.id);
            }
            captured.extend(processes.into_iter().map(|p| p.0).filter(|p| !p.is_empty()));
            health.insert(v.uid.clone(), h);
        }
        // Every mix first: a Bluetooth output can take seconds to start.
        for v in &virtuals {
            if let (Some(route), Some(h)) = (routes.get(&v.uid), health.get_mut(&v.uid)) {
                update_monitors(&state, &v.uid, route, &devices, h, &mut monitors, &mut asked);
            }
        }
        {
            // The list may have been edited while graphs were being built.
            let _editing = state.editing.lock().unwrap();
            let devices = if driver { driver::list().unwrap_or(virtuals) } else { virtuals };
            *state.snap.lock().unwrap() = Snapshot { driver, apps: app_list, mics, outputs, devices, health };
        }
        // An app that moves to another output is silent in the mix until its capture follows.
        let playing_to = |c: &[Vec<hal::Id>]| c.iter().map(|p| hal::playing_to(p)).collect::<Vec<_>>();
        let were = playing_to(&captured);
        for _ in 0..10 {
            match wake.recv_timeout(Duration::from_millis(100)) {
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) if playing_to(&captured) == were => continue,
                _ => break,
            }
        }
        while wake.try_recv().is_ok() {}
    }
}

/// Most output streams to capture one app from. Each needs its own tap.
const MOST_STREAMS: usize = 8;

/// The devices to capture an app from. Empty means all of them, which always works but is slower.
/// `used` are the ones it plays to now, and `before` is the last answer, if its mix is running.
fn capture_from(used: &[String], before: Option<&[Played]>, default: Option<&str>, devices: &[hal::Device]) -> Vec<Played> {
    let played = |uid: &str| {
        let d = devices.iter().find(|d| d.uid == uid && d.outputs > 0 && !d.aggregate)?;
        Some(Played { uid: d.uid.clone(), streams: d.outputs, channels: d.out_channels, sample_rate: d.sample_rate })
    };
    // Changing anything interrupts the mix, so keep what covers the app: it may have paused, or
    // left one of its devices.
    if let Some(b) = before {
        let same = b.iter().all(|p| played(&p.uid).as_ref() == Some(p));
        if same && used.iter().all(|u| b.iter().any(|p| p.uid == *u)) {
            return b.to_vec();
        }
    }
    let now: Vec<&str> = if used.is_empty() { default.into_iter().collect() } else { used.iter().map(String::as_str).collect() };
    // Not for devices that join others or that we cannot see.
    let found: Option<Vec<Played>> = now.into_iter().map(played).collect();
    found.filter(|f| f.iter().map(|p| p.streams).sum::<usize>() <= MOST_STREAMS).unwrap_or_default()
}

/// What to say about a source whose app also reaches the device through Pass-Thru.
fn arrives_twice(used: &[String], out: &hal::Device, route: &Route) -> Option<&'static str> {
    let pass = route.sources.iter().any(|s| s.kind == Kind::Pass && s.on);
    (pass && used.contains(&out.uid)).then_some(
        "This app plays to this device, so it also arrives through Pass-Thru and you hear it twice. Switch this source or Pass-Thru off.",
    )
}

/// How an app is being captured already.
struct Capturing {
    /// Whether any sound has arrived.
    heard: bool,
    /// The devices, as in `AppPlan`. None if its mix is not running.
    from: Option<Vec<Played>>,
}

/// Returns the plan and, for each of its apps, the processes to capture and whether to mute them.
fn make_plan(
    route: &Route,
    out: &hal::Device,
    devices: &[hal::Device],
    app_list: &[apps::App],
    notes: &mut HashMap<u32, String>,
    asked: &mut bool,
    capturing: impl Fn(&Source) -> Capturing,
) -> (Plan, Vec<(Vec<hal::Id>, bool)>) {
    let mut plan = Plan { output_uid: out.uid.clone(), output_inputs: out.inputs, output_channels: out.out_channels, mics: vec![], apps: vec![] };
    let mut processes = vec![];
    for s in &route.sources {
        let note = match s.kind {
            Kind::App => {
                let found = app_list.iter().find(|a| a.key == s.target).map_or(vec![], |a| a.processes.clone());
                let used = hal::playing_to(&found);
                let closed = found.is_empty().then_some("Waiting for the app to open and play sound.");
                let waiting = capture_note(&found);
                if waiting.is_none() {
                    // A closed app keeps its place, so that opening it does not restart the mix.
                    let now = capturing(s);
                    let from = capture_from(&used, now.from.as_deref(), hal::default_output().as_deref(), devices);
                    plan.apps.push(AppPlan { source: s.id, app: s.target.clone(), devices: from });
                    // Without permission macOS captures silence. Muting then would leave the app
                    // unheard everywhere, so wait for its first sound.
                    processes.push((found, s.mute && s.on && now.heard));
                }
                closed.or(waiting).or(if s.on && !s.mute { arrives_twice(&used, out, route) } else { None })
            }
            Kind::Monitor | Kind::Pass => continue,
            Kind::Mic => match (mic_note(asked), devices.iter().find(|d| d.uid == s.target && d.inputs > 0)) {
                (Some(n), _) => Some(n),
                (_, None) => Some("Disconnected. It will rejoin when it returns."),
                (_, Some(d)) => {
                    plan.mics.push((s.id, d.uid.clone(), d.inputs, d.in_channels));
                    None
                }
            },
        };
        if let Some(n) = note {
            notes.insert(s.id, n.into());
        }
    }
    (plan, processes)
}

/// Every monitor that is playing, by device and source id.
#[derive(Default)]
struct Monitors {
    running: HashMap<(String, u32), (MonitorPlan, MonitorGraph)>,
    repairs: Repairs,
}

/// Starts, stops and repairs the monitors of one device whose mix is running.
fn update_monitors(
    state: &State,
    uid: &str,
    route: &Route,
    devices: &[hal::Device],
    h: &mut Health,
    monitors: &mut Monitors,
    asked: &mut bool,
) {
    let wanted: Vec<&Source> = route.sources.iter().filter(|s| s.kind == Kind::Monitor && s.on && h.active).collect();
    monitors.running.retain(|(u, id), _| u != uid || wanted.iter().any(|s| s.id == *id));
    for s in route.sources.iter().filter(|s| s.kind == Kind::Monitor && !wanted.iter().any(|w| w.id == s.id)) {
        state.strip(uid, s).clear();
    }
    let Some(dev) = devices.iter().find(|d| d.uid == uid) else { return };
    for s in wanted {
        let key = (uid.to_string(), s.id);
        let out = devices.iter().find(|d| d.uid == s.target && d.outputs > 0);
        let plan = match (mic_note(asked), out) {
            (Some(n), _) => Err(n),
            (None, None) => Err("Disconnected. It will play again when it returns."),
            (None, Some(o)) => Ok(MonitorPlan {
                device_uid: uid.into(),
                device_inputs: dev.inputs,
                output_uid: o.uid.clone(),
                output_inputs: o.inputs,
                output_streams: o.outputs,
                device_channels: dev.out_channels,
                output_channels: o.out_channels,
            }),
        };
        let plan = match plan {
            Ok(p) => p,
            Err(n) => {
                monitors.running.remove(&key);
                state.strip(uid, s).clear();
                h.source_notes.insert(s.id, n.into());
                continue;
            }
        };
        let Monitors { running, repairs } = &mut *monitors;
        let keep = running.get_mut(&key).is_some_and(|(p, g)| *p == plan && !(g.pulse.broken() && repairs.allow(&monitor_key(uid, s.id))));
        if !keep {
            monitors.running.remove(&key); // stop the old one first
            match MonitorGraph::build(&plan, state.shared(&monitor_key(uid, s.id)), state.strip(uid, s)) {
                Ok(g) => {
                    log!("monitoring {plan:?}");
                    monitors.running.insert(key, (plan, g));
                }
                Err(e) => {
                    log_repeating!("{uid}: monitor: {e}");
                    h.source_notes.insert(s.id, e);
                    continue;
                }
            }
        }
        h.monitoring.push(s.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(uid: &str, outputs: usize, aggregate: bool) -> hal::Device {
        let name = uid.to_string();
        hal::Device { uid: uid.into(), name, inputs: 0, outputs, in_channels: 0, out_channels: outputs * 2, aggregate, sample_rate: 48000.0, is_virtual: false }
    }

    #[test]
    fn an_app_that_arrives_twice_is_pointed_out() {
        let out = device("patchbay.a", 1, false);
        let note = |used: &str, pass: Option<bool>| {
            let mut route = Route::default();
            route.sources.retain(|s| s.kind != Kind::Pass);
            if let Some(on) = pass {
                let pass = json!({"id": 1, "kind": "pass", "target": "pass", "name": "Pass-Thru", "on": on, "gain": 1.0});
                route.sources.push(serde_json::from_value(pass).unwrap());
            }
            arrives_twice(&[used.to_string()], &out, &route).is_some()
        };
        assert!(note("patchbay.a", Some(true)));
        assert!(!note("patchbay.a", Some(false)) && !note("patchbay.a", None) && !note("speakers", Some(true)));
    }

    #[test]
    fn apps_are_captured_from_the_devices_they_play_to() {
        let mut devices = vec![device("speakers", 1, false), device("phones", 1, false), device("both", 1, true), device("studio", 9, false)];
        let from = |used: &[&str], before: Option<&[Played]>, devices: &[hal::Device]| {
            let used: Vec<String> = used.iter().map(|u| u.to_string()).collect();
            capture_from(&used, before, Some("speakers"), devices)
        };
        let names = |p: &[Played]| p.iter().map(|p| p.uid.clone()).collect::<Vec<_>>().join(" ");

        let idle = from(&[], None, &devices);
        assert_eq!(names(&idle), "speakers", "an app that is not playing yet will probably use the default");
        assert_eq!(from(&["speakers"], Some(&idle), &devices), idle);
        let moved = from(&["phones"], Some(&idle), &devices);
        assert_eq!(names(&moved), "phones");
        assert_eq!(from(&[], Some(&moved), &devices), moved, "a pause must not interrupt the mix");
        let two = from(&["phones", "speakers"], Some(&moved), &devices);
        assert_eq!(names(&two), "phones speakers");
        assert_eq!(from(&["phones"], Some(&two), &devices), two);

        // Everywhere, when a single device cannot be captured, and back again.
        for odd in ["both", "hidden", "studio"] {
            assert!(from(&[odd], Some(&idle), &devices).is_empty(), "{odd}");
            assert!(from(&["speakers", odd], None, &devices).is_empty(), "{odd}");
        }
        assert_eq!(from(&["speakers"], Some(&[]), &devices), idle);
        assert!(from(&[""], None, &devices).is_empty(), "a device without a name we can read");
        assert!(from(&[], Some(&[]), &devices).is_empty(), "a pause must not interrupt the mix");

        devices[1].sample_rate = 24000.0;
        assert_ne!(from(&[], Some(&moved), &devices), moved, "a device that changed needs a new capture");
        devices.remove(1);
        assert_eq!(from(&[], Some(&moved), &devices), idle);
    }
}
