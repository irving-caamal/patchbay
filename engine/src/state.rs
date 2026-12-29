//! What the threads share: the settings, the live volume controls and what the control loop last saw.
use crate::log::log;
use crate::audio::mixer::{Shared, Strip};
use crate::macos::apps;
use crate::macos::hal::driver::Virtual;
use crate::settings::{Route, Source};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// What the control loop last saw for one device.
#[derive(Serialize, Clone, Default)]
pub struct Health {
    pub active: bool,
    pub error: Option<String>,
    pub note: Option<String>,
    pub sample_rate: f64,
    /// Problems with single sources, by source id.
    #[serde(skip)]
    pub source_notes: HashMap<u32, String>,
    /// Ids of the monitors that are playing.
    #[serde(skip)]
    pub monitoring: Vec<u32>,
}

#[derive(Serialize, Clone, Default)]
pub struct Snapshot {
    /// Whether our own driver is installed. Without it BlackHole is the only device.
    pub driver: bool,
    pub apps: Vec<apps::App>,
    pub mics: Vec<Value>,
    pub outputs: Vec<Value>,
    #[serde(skip)]
    pub devices: Vec<Virtual>,
    #[serde(skip)]
    pub health: HashMap<String, Health>,
}

pub struct State {
    pub file: PathBuf,
    pub routes: Mutex<HashMap<String, Route>>,
    pub shared: Mutex<HashMap<String, Arc<Shared>>>,
    pub strips: Mutex<HashMap<(String, u32), Arc<Strip>>>,
    pub snap: Mutex<Snapshot>,
    /// Levels of the sound apps play to each device, and when a window last asked.
    pub pass_levels: Mutex<HashMap<String, Vec<f32>>>,
    pub asked_at: Mutex<Instant>,
    /// Serializes read-modify-write of the driver's device list.
    pub editing: Mutex<()>,
}

impl State {
    pub fn shared(&self, uid: &str) -> Arc<Shared> {
        self.shared.lock().unwrap().entry(uid.into()).or_insert_with(|| Arc::new(Shared::new())).clone()
    }
    /// The live controls of a source, set to its saved values when first used.
    pub fn strip(&self, uid: &str, src: &Source) -> Arc<Strip> {
        let new = || {
            let s = Strip::new();
            s.on.store(src.on, Relaxed);
            s.set_gain(src.gain);
            s.set_wires(&src.wires);
            Arc::new(s)
        };
        self.strips.lock().unwrap().entry((uid.into(), src.id)).or_insert_with(new).clone()
    }
    pub fn save(&self) {
        let json = serde_json::to_vec_pretty(&*self.routes.lock().unwrap()).unwrap();
        // Replace in one step so that a crash cannot leave half a file.
        let tmp = self.file.with_extension("tmp");
        if let Err(e) = std::fs::write(&tmp, json).and_then(|_| std::fs::rename(&tmp, &self.file)) {
            log!("could not save settings: {e}");
        }
    }
}

/// Key of a monitor's counters in `State::shared`.
pub fn monitor_key(uid: &str, id: u32) -> String {
    format!("{uid}#{id}")
}
