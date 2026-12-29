//! The virtual devices themselves: which exist, and what the driver should do with each.
use crate::log::log_repeating;
use crate::macos::hal::{self, driver::{self, Virtual}};
use crate::settings::Route;
use crate::state::State;
use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

const FALLBACK_PREFIX: &str = "BlackHole";

/// Devices to offer: ours if the driver is installed, otherwise BlackHole.
pub fn virtual_devices(devices: &[hal::Device]) -> (bool, Vec<Virtual>) {
    match driver::list() {
        Some(v) => (true, v),
        None => (
            false,
            devices
                .iter()
                .filter(|d| d.name.starts_with(FALLBACK_PREFIX) && !d.aggregate)
                .map(|d| Virtual { uid: d.uid.clone(), name: d.name.clone(), channels: Some(d.out_channels as u32), ..Default::default() })
                .collect(),
        ),
    }
}

/// Gives new devices their Pass-Thru, and repeats the routing if the driver lost or never had it.
pub fn follow_pass(state: &State, virtuals: &[Virtual]) {
    let (mut added, mut wrong) = (false, false);
    {
        let mut routes = state.routes.lock().unwrap();
        for v in virtuals {
            let r = routes.entry(v.uid.clone()).or_default();
            added |= r.ensure_pass(v.channels.unwrap_or(2));
            wrong |= with_thru(v, r) != *v;
        }
    }
    if added {
        state.save();
    }
    if wrong {
        if let Err(e) = edit_devices(state, |_| Ok(())) {
            log_repeating!("pass-thru: {e}");
        }
    }
}

/// The driver's entry for a device with the routing it should have. Older drivers have none.
fn with_thru(v: &Virtual, r: &Route) -> Virtual {
    if v.thru.is_none() {
        return v.clone();
    }
    let (thru, gain) = r.thru();
    Virtual { thru: Some(thru), gain: Some(gain), own: Some(std::process::id()), ..v.clone() }
}

/// Changes the driver's device list and shows it without waiting for the next check.
pub fn edit_devices(state: &State, f: impl FnOnce(&mut Vec<Virtual>) -> Result<(), String>) -> Result<(), String> {
    let _one = state.editing.lock().unwrap();
    let mut list = driver::list().ok_or("Install the Patchbay driver to manage devices")?;
    let before = list.clone();
    f(&mut list)?;
    {
        let routes = state.routes.lock().unwrap();
        for v in &mut list {
            if let Some(r) = routes.get(&v.uid) {
                *v = with_thru(v, r);
            }
        }
    }
    if list != before {
        driver::set(&list)?;
        list = driver::list().unwrap_or(list); // with what the driver fills in
    }
    state.snap.lock().unwrap().devices = list;
    Ok(())
}

/// Reads the levels of sound from apps, only while a window shows them.
pub fn watch_levels(state: Arc<State>) {
    loop {
        std::thread::sleep(Duration::from_millis(100));
        let routed = state.snap.lock().unwrap().devices.iter().any(|d| d.thru.is_some());
        if !routed || state.asked_at.lock().unwrap().elapsed() > Duration::from_secs(1) {
            state.pass_levels.lock().unwrap().clear();
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        let now = driver::levels().unwrap_or_default();
        let mut shown = state.pass_levels.lock().unwrap();
        shown.retain(|uid, _| now.contains_key(uid));
        for (uid, levels) in now {
            let old = shown.entry(uid).or_default();
            old.resize(levels.len(), 0.0);
            for (o, l) in old.iter_mut().zip(levels) {
                *o = (l as f32 / 1000.0).max(*o * 0.75);
            }
        }
    }
}

/// Without control characters, and at most 60 characters.
pub fn clean_name(name: &str) -> Result<String, String> {
    let n: String = name.trim().chars().filter(|c| !c.is_control()).take(60).collect();
    if n.is_empty() { Err("Enter a name for the device".into()) } else { Ok(n) }
}

/// The prefix is how the driver and engine recognise our devices.
pub fn new_uid() -> Result<String, String> {
    let mut b = [0u8; 8];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).map_err(|e| e.to_string())?;
    Ok(format!("patchbay.{:016x}", u64::from_be_bytes(b)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_drivers_are_left_alone() {
        let mut r = Route::default();
        r.ensure_pass(2);
        let old = Virtual { uid: "u".into(), channels: Some(2), ..Default::default() };
        assert!(with_thru(&old, &r) == old);
        assert_eq!(with_thru(&Virtual { thru: Some(vec![]), ..old }, &r).thru, Some(vec![0, 0x101]));
    }
}
