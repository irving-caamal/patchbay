//! What the user chose for each virtual device, and the file it is saved in.
use crate::log::log;
use crate::audio::mixer::{Wire, CHANNELS, WIRES};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;

const MAX_SOURCES: usize = 8;
const MAX_MONITORS: usize = 4;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    App,
    Mic,
    /// What other apps play to the virtual device. The driver routes it, even while audio is off here.
    Pass,
    /// An output device that plays what the virtual device delivers.
    Monitor,
}

/// One app or microphone feeding a device, or one monitor playing it.
#[derive(Serialize, Deserialize, Clone)]
pub struct Source {
    /// Never reused within a device, so it always names the same strip.
    pub id: u32,
    pub kind: Kind,
    /// App bundle path, or UID of the microphone or output.
    pub target: String,
    /// Last known name, for when the app or microphone is not there.
    pub name: String,
    pub on: bool,
    pub gain: f32,
    /// Apps only: keep the app from its normal output while this device captures it.
    #[serde(default)]
    pub mute: bool,
    /// Which channels go where. Files from before single channels have pairs in `wires` instead.
    #[serde(rename = "links", default = "stereo")]
    pub wires: Vec<Wire>,
}

fn stereo() -> Vec<Wire> {
    vec![[0, 0], [1, 1]]
}

/// Duplicates are dropped, because they would double the volume.
pub fn check_wires(wires: Vec<Wire>) -> Result<Vec<Wire>, String> {
    let mut out: Vec<Wire> = vec![];
    for w in wires {
        if w.iter().any(|p| *p as usize >= CHANNELS) {
            return Err("Those channels do not exist".into());
        }
        if !out.contains(&w) {
            out.push(w);
        }
    }
    if out.len() > WIRES {
        return Err(format!("One source or monitor can have up to {WIRES} cables"));
    }
    Ok(out)
}

/// What the user chose for one virtual device. Saved between runs.
#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Route {
    /// Restored too, so that a restart of the Mac or of this process brings the sound back.
    pub running: bool,
    pub next_id: u32,
    pub sources: Vec<Source>,
    /// Whether Pass-Thru was added once. After that it is the user's to remove.
    pub pass_added: bool,
    /// Volume of everything the device delivers, from 0 to 1. The driver applies it to Pass-Thru.
    pub volume: f32,
}

impl Default for Route {
    fn default() -> Self {
        Route { running: false, next_id: 0, sources: vec![], pass_added: false, volume: 1.0 }
    }
}

/// Every channel to the same channel.
fn straight(channels: u32) -> Vec<Wire> {
    (0..channels.min(CHANNELS as u32) as u8).map(|c| [c, c]).collect()
}

impl Route {
    /// Devices always passed sound through before it could be changed, so each starts with it.
    pub fn ensure_pass(&mut self, channels: u32) -> bool {
        if std::mem::replace(&mut self.pass_added, true) {
            return false;
        }
        if self.add(Kind::Pass, "pass".into(), "Pass-Thru".into(), channels).is_ok() {
            let s = self.sources.pop().unwrap();
            self.sources.insert(0, s);
        }
        true
    }
    /// Pass-Thru has as many channels as the device. New ones go straight across.
    pub fn resize_pass(&mut self, before: u32, now: u32) {
        for s in self.sources.iter_mut().filter(|s| s.kind == Kind::Pass) {
            s.wires.retain(|w| w.iter().all(|c| u32::from(*c) < now));
            s.wires.extend(straight(now).into_iter().skip(before as usize));
        }
    }
    /// What the driver should do with sound from apps: its wires and volume.
    pub fn thru(&self) -> (Vec<u16>, u32) {
        match self.sources.iter().find(|s| s.kind == Kind::Pass) {
            Some(s) => (s.wires.iter().map(|w| u16::from(w[0]) << 8 | u16::from(w[1])).collect(), if s.on { (s.gain * self.volume * 1000.0).round() as u32 } else { 0 }),
            None => (vec![], 0),
        }
    }
    /// `channels` is the device's channel count.
    pub fn add(&mut self, kind: Kind, target: String, name: String, channels: u32) -> Result<u32, String> {
        if target.is_empty() {
            return Err("Choose an app, microphone or output".into());
        }
        if self.sources.iter().any(|s| s.kind == kind && s.target == target) {
            return Err(format!("{name} is already in this device"));
        }
        let monitor = kind == Kind::Monitor;
        let (max, what) = if monitor { (MAX_MONITORS, "monitors") } else { (MAX_SOURCES, "apps and microphones") };
        if kind != Kind::Pass && self.sources.iter().filter(|s| s.kind != Kind::Pass && (s.kind == Kind::Monitor) == monitor).count() >= max {
            return Err(format!("A device can have up to {max} {what}"));
        }
        let id = self.next_id;
        self.next_id += 1;
        // Monitors start off: with speakers, a live microphone could feed back.
        self.sources.push(Source { id, kind, target, name, on: !monitor, gain: 1.0, mute: false, wires: if kind == Kind::Pass { straight(channels) } else { stereo() } });
        Ok(id)
    }
}

/// Reads the settings. A file that makes no sense is kept aside instead of being overwritten.
pub fn open_routes(file: &std::path::Path) -> HashMap<String, Route> {
    let Ok(bytes) = std::fs::read(file) else { return HashMap::new() };
    load_routes(&bytes).unwrap_or_else(|| {
        let aside = file.with_extension("damaged.json");
        log!("could not read the settings; keeping them as {}", aside.display());
        let _ = std::fs::rename(file, aside);
        HashMap::new()
    })
}

/// Understands every format so far, including the first, with one app and one microphone.
fn load_routes(bytes: &[u8]) -> Option<HashMap<String, Route>> {
    let saved = serde_json::from_slice::<HashMap<String, Value>>(bytes).ok()?;
    let mut routes = HashMap::new();
    for (uid, mut v) in saved {
        for s in v.get_mut("sources").and_then(Value::as_array_mut).into_iter().flatten() {
            let Ok(pairs) = serde_json::from_value::<Vec<Wire>>(s["wires"].clone()) else { continue };
            if s.get("links").is_none() {
                let links: Vec<_> = pairs.iter().filter(|p| p.iter().all(|c| *c < 32)).flat_map(|[a, b]| [[a * 2, b * 2], [a * 2 + 1, b * 2 + 1]]).collect();
                s["links"] = json!(links);
            }
        }
        let mut r: Route = serde_json::from_value(v.clone()).unwrap_or_default();
        if v.get("sources").is_none() {
            for (kind, key) in [(Kind::App, "app"), (Kind::Mic, "mic")] {
                let target = v[key].as_str().unwrap_or_default().to_string();
                let name = target.rsplit('/').next().unwrap_or_default().trim_end_matches(".app").to_string();
                if r.add(kind, target, name, 2).is_ok() {
                    let s = r.sources.last_mut().unwrap();
                    s.on = v[format!("{key}_on")].as_bool().unwrap_or(true);
                    s.gain = v[format!("{key}_gain")].as_f64().unwrap_or(1.0) as f32;
                }
            }
        }
        routes.insert(uid, r);
    }
    Some(routes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_volume_and_mute_are_kept_and_old_files_get_full_volume() {
        let old = load_routes(br#"{"d":{"next_id":1,"pass_added":true,"sources":[{"id":0,"kind":"pass","target":"pass","name":"P","on":true,"gain":2.0,"links":[[0,0]]}]}}"#).unwrap();
        assert!(old["d"].volume == 1.0 && !old["d"].sources[0].mute);
        assert_eq!(old["d"].thru().1, 2000);
        let mut r = old["d"].clone();
        r.volume = 0.25;
        r.sources[0].mute = true;
        assert_eq!(r.thru().1, 500); // the driver's part of the device volume
        let again = load_routes(&serde_json::to_vec(&HashMap::from([("d", &r)])).unwrap()).unwrap();
        assert!(again["d"].volume == 0.25 && again["d"].sources[0].mute);
    }

    #[test]
    fn damaged_settings_are_kept_aside() {
        let dir = std::env::temp_dir().join(format!("patchbay-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("routes.json");
        std::fs::write(&file, b"{\"d\": ").unwrap();
        assert!(open_routes(&file).is_empty() && !file.exists());
        assert_eq!(std::fs::read(dir.join("routes.damaged.json")).unwrap(), b"{\"d\": ");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reads_settings_from_the_single_source_version() {
        let old = br#"{"patchbay.default":{"app":"/Applications/Logic Pro.app","mic":"Mic1","app_on":false,"app_gain":0.5,"mic_on":true,"mic_gain":1.0},
            "patchbay.b":{"app":"","mic":"","app_on":true,"app_gain":1.0,"mic_on":true,"mic_gain":1.0}}"#;
        let r = load_routes(old).unwrap();
        let s = &r["patchbay.default"].sources;
        assert_eq!((s.len(), s[0].name.as_str(), s[0].on, s[0].gain, s[1].target.as_str()), (2, "Logic Pro", false, 0.5, "Mic1"));
        assert!(r["patchbay.b"].sources.is_empty());
        let again = load_routes(&serde_json::to_vec(&r).unwrap()).unwrap();
        assert_eq!(again["patchbay.default"].next_id, 2);
        assert_eq!(again["patchbay.default"].sources.len(), 2);
        let before_wires = br#"{"d":{"next_id":1,"sources":[{"id":0,"kind":"monitor","target":"x","name":"X","on":false,"gain":1.0}]}}"#;
        assert_eq!(load_routes(before_wires).unwrap()["d"].sources[0].wires, [[0, 0], [1, 1]]);
        let pairs = br#"{"d":{"next_id":1,"sources":[{"id":0,"kind":"monitor","target":"x","name":"X","on":true,"gain":1.0,"wires":[[0,0],[5,0]]}]}}"#;
        let r = load_routes(pairs).unwrap();
        assert_eq!(r["d"].sources[0].wires, [[0, 0], [1, 1], [10, 0], [11, 1]]);
        assert_eq!(load_routes(&serde_json::to_vec(&r).unwrap()).unwrap()["d"].sources[0].wires, r["d"].sources[0].wires);
        assert!(load_routes(b"broken").is_none());
    }

    #[test]
    fn a_device_left_on_is_on_again_after_a_restart() {
        let on = Route { running: true, ..Default::default() };
        let saved = serde_json::to_vec(&HashMap::from([("on", &on), ("off", &Route::default())])).unwrap();
        let again = load_routes(&saved).unwrap();
        assert!(again["on"].running && !again["off"].running);
        // Files from before this was saved start off.
        assert!(!load_routes(br#"{"d":{"next_id":0,"sources":[],"pass_added":true}}"#).unwrap()["d"].running);
    }

    #[test]
    fn the_documented_file_loads() {
        let doc = include_str!("../../docs/ENGINE.md");
        let example = doc.split("```json\n").nth(1).unwrap().split("```").next().unwrap();
        let r = load_routes(example.as_bytes()).unwrap();
        assert!(r["patchbay.default"].running && r["patchbay.default"].sources[0].kind == Kind::Monitor);
    }

    #[test]
    fn wires_are_checked() {
        assert_eq!(check_wires(vec![[0, 0], [5, 0], [0, 0]]), Ok(vec![[0, 0], [5, 0]]));
        assert!(check_wires(vec![]).is_ok() && check_wires(vec![[0, 64]]).is_err());
        assert!(check_wires((0..129).map(|i| [i % 64, i / 64]).collect()).is_err());
    }

    #[test]
    fn sources_are_unique_limited_and_ids_are_not_reused() {
        let mut r = Route::default();
        let a = r.add(Kind::App, "a".into(), "A".into(), 2).unwrap();
        assert!(r.add(Kind::App, "a".into(), "A".into(), 2).is_err());
        assert!(r.add(Kind::Mic, "".into(), "".into(), 2).is_err());
        r.sources.clear();
        assert_ne!(r.add(Kind::App, "a".into(), "A".into(), 2).unwrap(), a);
        for i in 1..MAX_SOURCES {
            r.add(Kind::Mic, i.to_string(), "M".into(), 2).unwrap();
        }
        assert!(r.add(Kind::Mic, "x".into(), "X".into(), 2).is_err());
        for i in 0..MAX_MONITORS {
            r.add(Kind::Monitor, i.to_string(), "O".into(), 2).unwrap();
        }
        assert!(r.add(Kind::Monitor, "x".into(), "X".into(), 2).is_err());
        assert!(r.sources.iter().all(|s| s.on == (s.kind != Kind::Monitor)));
    }

    #[test]
    fn pass_thru_follows_the_channel_count() {
        let mut r = Route::default();
        r.add(Kind::App, "a".into(), "A".into(), 4).unwrap();
        assert!(r.ensure_pass(4) && !r.ensure_pass(4));
        assert!(r.sources[0].kind == Kind::Pass && r.sources[0].wires == straight(4));
        assert_eq!(r.thru(), (vec![0, 0x101, 0x202, 0x303], 1000));
        // The user's own cables stay; only new channels are added, straight across.
        r.sources[0].wires = vec![[0, 3], [2, 0]];
        r.resize_pass(4, 6);
        assert_eq!(r.sources[0].wires, [[0, 3], [2, 0], [4, 4], [5, 5]]);
        r.resize_pass(6, 2);
        assert!(r.sources[0].wires.is_empty());
        r.resize_pass(2, 4);
        assert_eq!(r.sources[0].wires, [[2, 2], [3, 3]]);
        r.sources[0].gain = 0.5;
        assert_eq!(r.thru().1, 500);
        r.sources[0].on = false;
        assert_eq!(r.thru().1, 0);
        // Removing it sticks, also after a restart, and it can be added back.
        r.sources.remove(0);
        let mut again = load_routes(&serde_json::to_vec(&HashMap::from([("d", &r)])).unwrap()).unwrap().remove("d").unwrap();
        assert!(!again.ensure_pass(4) && again.thru() == (vec![], 0));
        again.add(Kind::Pass, "pass".into(), "Pass-Thru".into(), 64).unwrap();
        assert_eq!(again.thru().0.len(), 64);
        assert!(again.add(Kind::Pass, "pass".into(), "Pass-Thru".into(), 64).is_err());
    }
}
