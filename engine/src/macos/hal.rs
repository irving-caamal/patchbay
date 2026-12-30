//! Thin wrapper over the Core Audio hardware API.
use objc2::rc::{Allocated, Retained};
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSArray, NSData, NSError, NSNumber, NSString};
use std::ffi::c_void;
use std::ptr::{null, null_mut};

/// A Core Audio object: a device, stream, process or tap.
pub type Id = u32;
type Status = i32;

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}

/// One stream's samples, interleaved, as Core Audio lays them out.
#[repr(C)]
pub struct Buffer {
    pub channels: u32,
    pub bytes: u32,
    pub data: *mut f32,
}

#[repr(C)]
pub struct BufferList {
    pub count: u32,
    pub first: [Buffer; 1],
}

impl BufferList {
    /// # Safety
    /// `list` must be null or a valid Core Audio buffer list.
    pub unsafe fn get<'a>(list: *const BufferList, i: usize) -> Option<&'a Buffer> {
        if list.is_null() || i >= (*list).count as usize {
            return None;
        }
        let b = &*(&raw const (*list).first).cast::<Buffer>().add(i);
        (!b.data.is_null()).then_some(b)
    }
}

pub type IoProc = unsafe extern "C" fn(Id, *const c_void, *const BufferList, *const f64, *mut BufferList, *const c_void, *mut c_void) -> Status;
pub type IoProcId = *mut c_void;

#[link(name = "CoreAudio", kind = "framework")]
extern "C" {
    fn AudioObjectGetPropertyDataSize(id: Id, a: *const Address, qs: u32, q: *const c_void, size: *mut u32) -> Status;
    fn AudioObjectGetPropertyData(id: Id, a: *const Address, qs: u32, q: *const c_void, size: *mut u32, data: *mut c_void) -> Status;
    fn AudioObjectSetPropertyData(id: Id, a: *const Address, qs: u32, q: *const c_void, size: u32, data: *const c_void) -> Status;
    fn AudioHardwareCreateAggregateDevice(desc: *const AnyObject, out: *mut Id) -> Status;
    fn AudioHardwareDestroyAggregateDevice(id: Id) -> Status;
    fn AudioHardwareCreateProcessTap(desc: *const AnyObject, out: *mut Id) -> Status;
    fn AudioHardwareDestroyProcessTap(id: Id) -> Status;
    fn AudioDeviceCreateIOProcID(id: Id, f: IoProc, client: *mut c_void, out: *mut IoProcId) -> Status;
    fn AudioDeviceDestroyIOProcID(id: Id, p: IoProcId) -> Status;
    fn AudioDeviceStart(id: Id, p: IoProcId) -> Status;
    fn AudioDeviceStop(id: Id, p: IoProcId) -> Status;
}
#[link(name = "AVFoundation", kind = "framework")]
extern "C" {}

const fn cc(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}
const GLOBAL: u32 = cc(b"glob");
const INPUT: u32 = cc(b"inpt");
const OUTPUT: u32 = cc(b"outp");
const SYSTEM: Id = 1;

fn check(s: Status, what: &str) -> Result<(), String> {
    if s == 0 {
        return Ok(());
    }
    let b = s.to_be_bytes();
    let code = if b.iter().all(|c| c.is_ascii_graphic() || *c == b' ') { String::from_utf8_lossy(&b).into_owned() } else { s.to_string() };
    Err(format!("{what} failed ({code})"))
}

fn ids(id: Id, selector: &[u8; 4], scope: u32) -> Vec<Id> {
    let a = Address { selector: cc(selector), scope, element: 0 };
    unsafe {
        let mut size = 0;
        if AudioObjectGetPropertyDataSize(id, &a, 0, null(), &mut size) != 0 {
            return vec![];
        }
        let mut v = vec![0 as Id; size as usize / 4];
        if AudioObjectGetPropertyData(id, &a, 0, null(), &mut size, v.as_mut_ptr().cast()) != 0 {
            return vec![];
        }
        v.truncate(size as usize / 4);
        v
    }
}

/// `T` must be plain data for which all-zero bytes are valid.
fn value<T: Copy + Default>(id: Id, selector: &[u8; 4]) -> Option<T> {
    let a = Address { selector: cc(selector), scope: GLOBAL, element: 0 };
    let (mut v, mut size) = (T::default(), size_of::<T>() as u32);
    (unsafe { AudioObjectGetPropertyData(id, &a, 0, null(), &mut size, (&raw mut v).cast()) } == 0).then_some(v)
}

fn string(id: Id, selector: &[u8; 4]) -> Option<String> {
    let p = value::<usize>(id, selector)? as *mut NSString;
    // The caller owns the returned CFString, which is toll-free bridged.
    unsafe { Retained::from_raw(p) }.map(|s| s.to_string())
}

#[derive(Clone)]
pub struct Device {
    pub uid: String,
    pub name: String,
    pub inputs: usize,
    pub outputs: usize,
    pub in_channels: usize,
    pub out_channels: usize,
    pub aggregate: bool,
    pub sample_rate: f64,
    /// Made by software, such as BlackHole: what is played to it can be recorded from it.
    pub is_virtual: bool,
}

/// Every audio device macOS has now, including ours.
pub fn devices() -> Vec<Device> {
    ids(SYSTEM, b"dev#", GLOBAL)
        .into_iter()
        .filter_map(|id| {
            let transport = value::<u32>(id, b"tran");
            Some(Device {
                uid: string(id, b"uid ")?,
                name: string(id, b"lnam")?,
                inputs: input_streams(id),
                outputs: ids(id, b"stm#", OUTPUT).len(),
                in_channels: channels(id, INPUT),
                out_channels: channels(id, OUTPUT),
                aggregate: transport == Some(cc(b"grup")),
                sample_rate: sample_rate(id),
                is_virtual: transport == Some(cc(b"virt")),
            })
        })
        .collect()
}

/// How many input streams a device has. A new aggregate has none until it is ready.
pub fn input_streams(id: Id) -> usize {
    ids(id, b"stm#", INPUT).len()
}

/// Channels over all streams in one direction.
fn channels(id: Id, scope: u32) -> usize {
    // The property is a BufferList, read here as the 32-bit words it is made of.
    let words = ids(id, b"slay", scope);
    let count = words.first().map_or(0, |n| *n as usize);
    let (header, each) = (std::mem::offset_of!(BufferList, first) / 4, size_of::<Buffer>() / 4);
    (0..count).filter_map(|i| words.get(header + i * each)).map(|n| *n as usize).sum()
}

/// In Hz, or 0 if the device is gone.
pub fn sample_rate(id: Id) -> f64 {
    value(id, b"nsrt").unwrap_or(0.0)
}

/// A process that uses, or has used, audio.
pub struct AudioProcess {
    pub id: Id,
    pub pid: i32,
    pub playing: bool,
}

pub fn processes() -> Vec<AudioProcess> {
    ids(SYSTEM, b"prs#", GLOBAL)
        .into_iter()
        .filter_map(|id| Some(AudioProcess { id, pid: value(id, b"ppid")?, playing: value::<u32>(id, b"piro") == Some(1) }))
        .collect()
}

/// UIDs of the devices these processes are playing to now, sorted. Empty for one we cannot identify.
pub fn playing_to(processes: &[Id]) -> Vec<String> {
    let mut uids: Vec<String> = processes.iter().flat_map(|p| ids(*p, b"pdv#", OUTPUT)).map(|d| string(d, b"uid ").unwrap_or_default()).collect();
    uids.sort_unstable();
    uids.dedup();
    uids
}

/// UID of the output macOS gives to apps that do not choose one.
pub fn default_output() -> Option<String> {
    string(value(SYSTEM, b"dOut")?, b"uid ")
}

/// Asks for smaller blocks of sound, for less delay. A device that cannot keeps its own size.
pub fn set_block_size(id: Id, frames: u32) {
    let a = Address { selector: cc(b"fsiz"), scope: GLOBAL, element: 0 };
    unsafe { AudioObjectSetPropertyData(id, &a, 0, null(), 4, (&raw const frames).cast()) };
}

/// The process IDs behind Core Audio's numbers. Core Audio numbers the same process differently
/// for each program that asks, so never hand its numbers to another program.
pub fn pids(processes: &[Id]) -> Vec<i32> {
    processes.iter().filter_map(|id| value(*id, b"ppid")).collect()
}

/// Captures the sound of a set of processes, which may be empty and can change.
pub struct Tap {
    id: Id,
    pub uid: String,
    desc: Retained<AnyObject>,
    processes: Vec<Id>,
    muted: bool,
}

/// CATapMutedWhenTapped: macOS keeps the app from its normal output only while we read the
/// capture. If we stop or crash, the app is heard again by itself.
const MUTED_WHILE_READ: isize = 2;
const UNMUTED: isize = 0;

fn numbers(ids: &[Id]) -> Retained<NSArray<NSNumber>> {
    let nums: Vec<_> = ids.iter().map(|p| NSNumber::new_u32(*p)).collect();
    NSArray::from_retained_slice(&nums)
}

/// Where a tap listens.
#[derive(Clone, PartialEq, Debug)]
pub enum Place {
    /// One output stream of a device, with all its channels: no added delay, and at full volume.
    Stream { device: String, index: usize },
    /// Every device at once, as stereo. macOS adds about 45 ms, and averages the channels, so an
    /// app that uses 2 of 64 is 32 times quieter.
    Everywhere,
}

impl Tap {
    pub fn new(processes: &[Id], place: &Place) -> Result<Tap, String> {
        let mut id = 0;
        let desc = unsafe {
            let raw: Allocated<AnyObject> = msg_send![class!(CATapDescription), alloc];
            let desc: Retained<AnyObject> = match place {
                Place::Stream { device, index } => {
                    msg_send![raw, initWithProcesses: &*numbers(processes), andDeviceUID: &*NSString::from_str(device), withStream: *index as isize]
                }
                Place::Everywhere => msg_send![raw, initStereoMixdownOfProcesses: &*numbers(processes)],
            };
            let _: () = msg_send![&*desc, setPrivate: true];
            let _: () = msg_send![&*desc, setName: &*NSString::from_str("Patchbay app capture")];
            check(AudioHardwareCreateProcessTap(&*desc, &mut id), "Capturing the app")?;
            desc
        };
        let mut tap = Tap { id, uid: String::new(), desc, processes: processes.to_vec(), muted: false };
        tap.uid = string(id, b"tuid").ok_or("Could not identify the app capture")?;
        Ok(tap)
    }

    /// Follows an app's processes, and mutes its normal output or not. The mix keeps running, but
    /// macOS skips a moment of it.
    pub fn update(&mut self, processes: &[Id], muted: bool) -> Result<(), String> {
        if self.processes == processes && self.muted == muted {
            return Ok(());
        }
        let a = Address { selector: cc(b"tdsc"), scope: GLOBAL, element: 0 };
        let p: *const AnyObject = &*self.desc;
        unsafe {
            let _: () = msg_send![&*self.desc, setProcesses: &*numbers(processes)];
            let _: () = msg_send![&*self.desc, setMuteBehavior: if muted { MUTED_WHILE_READ } else { UNMUTED }];
            check(AudioObjectSetPropertyData(self.id, &a, 0, null(), size_of_val(&p) as u32, (&raw const p).cast()), "Updating the app capture")?;
        }
        self.processes = processes.to_vec();
        self.muted = muted;
        Ok(())
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        unsafe { AudioHardwareDestroyProcessTap(self.id) };
    }
}

/// Several devices and taps joined into one, private to this process. Removed when dropped.
pub struct Aggregate {
    pub id: Id,
}

/// JSON to the matching Foundation objects.
fn foundation(v: &serde_json::Value) -> Result<Retained<AnyObject>, String> {
    let data = NSData::with_bytes(v.to_string().as_bytes());
    let o: Option<Retained<AnyObject>> =
        unsafe { msg_send![class!(NSJSONSerialization), JSONObjectWithData: &*data, options: 0usize, error: null_mut::<*mut NSError>()] };
    o.ok_or_else(|| "Invalid device description".into())
}

impl Aggregate {
    pub fn new(desc: &serde_json::Value) -> Result<Aggregate, String> {
        let dict = foundation(desc)?;
        let mut id = 0;
        check(unsafe { AudioHardwareCreateAggregateDevice(&*dict, &mut id) }, "Creating the mix device")?;
        Ok(Aggregate { id })
    }
}

/// Our own driver's list of virtual devices, kept by the driver itself.
pub mod driver {
    use super::*;

    #[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Default)]
    pub struct Virtual {
        pub uid: String,
        pub name: String,
        /// Missing from drivers that only make stereo devices.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub channels: Option<u32>,
        /// Where sound that apps play to the device goes: from channel << 8 | to channel.
        /// Missing from drivers that always send it straight across.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub thru: Option<Vec<u16>>,
        /// Volume of that sound, in thousandths.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub gain: Option<u32>,
        /// The process whose sound is left alone: ours, which is already routed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub own: Option<u32>,
    }

    const LEVELS: Address = Address { selector: cc(b"pbpk"), scope: GLOBAL, element: 0 };
    const LIST: Address = Address { selector: cc(b"pbdv"), scope: GLOBAL, element: 0 };

    fn plugin() -> Option<Id> {
        let bundle = NSString::from_str("io.github.irving-caamal.patchbay.driver");
        let q: *const NSString = &*bundle;
        let a = Address { selector: cc(b"bidp"), scope: GLOBAL, element: 0 };
        let (mut id, mut size) = (0 as Id, 4u32);
        let s = unsafe { AudioObjectGetPropertyData(SYSTEM, &a, size_of_val(&q) as u32, (&raw const q).cast(), &mut size, (&raw mut id).cast()) };
        (s == 0 && id != 0).then_some(id)
    }

    /// None when the driver is not installed.
    pub fn list() -> Option<Vec<Virtual>> {
        read(&LIST)
    }

    /// The loudest sound from apps since the last call, by device and channel, in thousandths.
    pub fn levels() -> Option<std::collections::HashMap<String, Vec<u32>>> {
        read(&LEVELS)
    }

    fn read<T: serde::de::DeserializeOwned>(what: &Address) -> Option<T> {
        let mut raw: *mut AnyObject = null_mut();
        let mut size = size_of_val(&raw) as u32;
        let s = unsafe { AudioObjectGetPropertyData(plugin()?, what, 0, null(), &mut size, (&raw mut raw).cast()) };
        if s != 0 {
            return None;
        }
        let list = unsafe { Retained::from_raw(raw) }?;
        let json: Option<Retained<NSData>> =
            unsafe { msg_send![class!(NSJSONSerialization), dataWithJSONObject: &*list, options: 0usize, error: null_mut::<*mut NSError>()] };
        serde_json::from_slice(&json?.to_vec()).ok()
    }

    pub fn set(list: &[Virtual]) -> Result<(), String> {
        let id = plugin().ok_or("The Patchbay driver is not installed")?;
        let value = foundation(&serde_json::json!(list))?;
        let p: *const AnyObject = &*value;
        check(unsafe { AudioObjectSetPropertyData(id, &LIST, 0, null(), size_of_val(&p) as u32, (&raw const p).cast()) }, "Changing devices")
    }
}

impl Drop for Aggregate {
    fn drop(&mut self) {
        unsafe { AudioHardwareDestroyAggregateDevice(self.id) };
    }
}

/// A running IO callback. Owns the callback's context until IO has stopped.
pub struct Io<C> {
    device: Id,
    proc_id: IoProcId,
    ctx: *mut C,
}

impl<C> Io<C> {
    /// # Safety
    /// `f` must treat its client pointer as a `*mut C`.
    pub unsafe fn start(device: Id, f: IoProc, ctx: C) -> Result<Io<C>, String> {
        let mut io = Io { device, proc_id: null_mut(), ctx: Box::into_raw(Box::new(ctx)) };
        check(AudioDeviceCreateIOProcID(device, f, io.ctx.cast(), &mut io.proc_id), "Preparing audio")?;
        check(AudioDeviceStart(device, io.proc_id), "Starting audio")?;
        Ok(io)
    }
}

impl<C> Drop for Io<C> {
    fn drop(&mut self) {
        unsafe {
            if !self.proc_id.is_null() {
                AudioDeviceStop(self.device, self.proc_id);
                AudioDeviceDestroyIOProcID(self.device, self.proc_id);
            }
            drop(Box::from_raw(self.ctx));
        }
    }
}

/// Whether the user lets Patchbay use the microphone.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum MicAccess {
    NotAsked,
    Denied,
    Allowed,
}

pub fn mic_access() -> MicAccess {
    let s: isize = unsafe { msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: &*NSString::from_str("soun")] };
    match s {
        3 => MicAccess::Allowed,
        0 => MicAccess::NotAsked,
        _ => MicAccess::Denied,
    }
}

/// Shows macOS's question. Returns at once; check `mic_access` for the answer.
pub fn request_mic_access() {
    let done = block2::RcBlock::new(|_ok: objc2::runtime::Bool| {});
    unsafe {
        let _: () = msg_send![class!(AVCaptureDevice), requestAccessForMediaType: &*NSString::from_str("soun"), completionHandler: &*done];
    }
}
