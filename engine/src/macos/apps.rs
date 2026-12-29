//! Groups Core Audio processes (including browser helpers) by the app that owns them.
use super::hal::{self, Id};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct App {
    /// Path of the outermost .app bundle.
    pub key: String,
    pub name: String,
    pub playing: bool,
    #[serde(skip)]
    pub processes: Vec<Id>,
}

/// The process macOS holds responsible for another, such as the browser for its helpers.
fn responsible_pid(pid: i32) -> i32 {
    type F = unsafe extern "C" fn(i32) -> i32;
    // Not in the public headers, so look it up and fall back to the process itself.
    let p = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"responsibility_get_pid_responsible_for_pid".as_ptr()) };
    if p.is_null() {
        return pid;
    }
    let owner = unsafe { std::mem::transmute::<*mut libc::c_void, F>(p)(pid) };
    if owner > 0 { owner } else { pid }
}

fn path_of(pid: i32) -> Option<String> {
    let mut buf = vec![0u8; 4096];
    let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (n > 0).then(|| String::from_utf8_lossy(&buf[..n as usize]).into_owned())
}

/// `/A/Foo.app/Contents/Bar.app/x` -> (`/A/Foo.app`, `Foo`)
fn bundle(path: &str) -> Option<(String, String)> {
    let end = path.find(".app/")? + 4;
    let key = &path[..end];
    let name = key.rsplit('/').next()?.strip_suffix(".app")?;
    Some((key.to_string(), name.to_string()))
}

/// Apps that use audio, by name, without Patchbay itself.
pub fn list() -> Vec<App> {
    let own = std::env::current_exe().ok().and_then(|p| bundle(&p.to_string_lossy()));
    let mut apps = BTreeMap::<String, App>::new();
    for p in hal::processes() {
        let owner = path_of(responsible_pid(p.pid)).and_then(|s| bundle(&s));
        let Some((key, name)) = owner.or_else(|| path_of(p.pid).and_then(|s| bundle(&s))) else { continue };
        if own.as_ref().is_some_and(|o| o.0 == key) {
            continue;
        }
        let app = apps.entry(key.clone()).or_insert(App { key, name, playing: false, processes: vec![] });
        app.playing |= p.playing;
        app.processes.push(p.id);
    }
    let mut v: Vec<App> = apps.into_values().collect();
    for a in &mut v {
        a.processes.sort_unstable();
    }
    v.sort_by_key(|a| a.name.to_lowercase());
    v
}

#[cfg(test)]
mod tests {
    #[test]
    fn helpers_belong_to_the_outer_app() {
        let b = super::bundle("/Applications/Google Chrome.app/Contents/Frameworks/X Helper.app/Contents/MacOS/X").unwrap();
        assert_eq!(b, ("/Applications/Google Chrome.app".into(), "Google Chrome".into()));
        assert!(super::bundle("/usr/bin/afplay").is_none());
    }
}
