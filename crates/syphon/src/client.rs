//! The client side: the servers there are, and receiving one's frames.
//!
//! The directory listens for servers' announcements (and asks for them
//! when it starts). Distributed notifications arrive on the main thread's
//! run loop, which a GUI app runs. A client joins a server with its own
//! message port, on a thread of its own: it is told the server's surface,
//! then each new frame, which it copies out top row first.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use anyhow::{Result, bail};

use crate::ffi::*;

pub const UPDATE: &str = "info.v002.Syphon.ServerUpdate";

/// A server as it describes itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Description {
    pub uuid: String,
    pub name: String,
    pub app_name: String,
}

impl Description {
    /// How clients list it: the app, then the server's name if it has one.
    pub fn label(&self) -> String {
        match (self.app_name.is_empty(), self.name.is_empty()) {
            (_, true) => self.app_name.clone(),
            (true, false) => self.name.clone(),
            (false, false) => format!("{} - {}", self.app_name, self.name),
        }
    }
}

type Servers = Arc<Mutex<BTreeMap<String, Description>>>;

/// The servers announced, kept up to date while it lives.
pub struct Directory {
    servers: Servers,
    observer: *mut Servers,
}

// SAFETY: `servers` is an `Arc<Mutex<_>>`, which is `Send`. `observer`
// points to a boxed clone of that same `Arc`; nothing in `Directory` reads
// or writes through it except `drop`, and the notification callback only
// takes a shared reference to the `Arc` (which is `Sync`) on the main
// thread. The notification centre's calls are safe from any thread. The one
// hazard of moving a `Directory` is dropping it off the main thread while
// the callback runs there: `drop` does not free the box in that case.
unsafe impl Send for Directory {}

unsafe extern "C" {
    /// Nonzero on the process's main thread.
    fn pthread_main_np() -> i32;
}

/// The string under `key` in a notification's dictionary, or nothing.
///
/// # Safety
/// `dict` is a live CFDictionary.
unsafe fn value(dict: CFRef, key: &str) -> String {
    let k = cfstr(key);
    if k.is_null() {
        return String::new();
    }
    // SAFETY: `dict` is live by the contract and `k` is a live CFString.
    // Syphon's description holds strings under these keys; the value is
    // borrowed from the dictionary and read before this returns.
    unsafe { string(CFDictionaryGetValue(dict, k.raw())) }.unwrap_or_default()
}

extern "C" fn on_notification(_: CFRef, observer: *mut c_void, name: CFRef, _: CFRef, info: CFRef) {
    if info.is_null() {
        return;
    }
    // SAFETY: `observer` is the box `Directory::start` registered, which
    // `drop` frees only where this callback cannot be running (see there).
    let servers = unsafe { &*(observer as *const Servers) };
    // SAFETY: `info` is the notification's dictionary, not null (checked
    // above) and alive for the length of the callback.
    let d = unsafe { Description { uuid: value(info, UUID_KEY), name: value(info, NAME_KEY), app_name: value(info, APP_NAME_KEY) } };
    if d.uuid.is_empty() {
        return;
    }
    let mut list = servers.lock().unwrap();
    match unsafe { string(name) }.as_deref() {
        Some(ANNOUNCE) | Some(UPDATE) => {
            list.insert(d.uuid.clone(), d);
        }
        Some(RETIRE) => {
            list.remove(&d.uuid);
        }
        _ => {}
    }
}

impl Directory {
    pub fn start() -> Directory {
        let servers: Servers = Arc::default();
        let observer = Box::into_raw(Box::new(servers.clone()));
        unsafe {
            let center = CFNotificationCenterGetDistributedCenter();
            for n in [ANNOUNCE, UPDATE, RETIRE] {
                let n = cfstr(n);
                CFNotificationCenterAddObserver(center, observer as *const c_void, on_notification, n.raw(), null(), SUSPENSION_DELIVER_IMMEDIATELY);
            }
            let request = cfstr(ANNOUNCE_REQUEST);
            CFNotificationCenterPostNotificationWithOptions(center, request.raw(), null(), null(), DELIVER_IMMEDIATELY_OPTION);
        }
        Directory { servers, observer }
    }

    /// The servers there are, by UUID.
    pub fn servers(&self) -> Vec<Description> {
        self.servers.lock().unwrap().values().cloned().collect()
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        // SAFETY: `observer` is the pointer registered in `start`. After
        // the removal no new callback starts. Callbacks run on the main
        // thread only, so on the main thread none is running now and the
        // box can be freed. On any other thread one may be in the middle of
        // reading it, so the box (one `Arc`) is left allocated.
        unsafe {
            CFNotificationCenterRemoveEveryObserver(CFNotificationCenterGetDistributedCenter(), self.observer as *const c_void);
            if pthread_main_np() != 0 {
                drop(Box::from_raw(self.observer));
            }
        }
    }
}

/// Where a client's frames go: width, height and BGRA.
type OnFrame = Box<dyn FnMut(u32, u32, &[u8]) + Send>;

/// What a client's message port reaches.
struct State {
    surface: Option<Owned>,
    frame: Vec<u8>,
    on_frame: OnFrame,
    retired: bool,
}

/// The most a side of a picture may be: far beyond any real one, and small
/// enough that the sizes below cannot overflow.
const MAX_SIDE: usize = 32768;

/// Whether a surface of this format, size, row length and allocation can be
/// read as `h` rows of `w` BGRA pixels.
fn readable(format: u32, w: usize, h: usize, stride: usize, allocated: usize) -> bool {
    if format != BGRA || w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return false;
    }
    let row = w * 4;
    // The last row read starts at (h - 1) * stride and is `row` long.
    stride >= row && (h - 1).checked_mul(stride).and_then(|n| n.checked_add(row)).is_some_and(|end| end <= allocated)
}

extern "C" fn on_message(_: CFRef, msgid: i32, data: CFRef, info: *mut c_void) -> CFRef {
    // SAFETY: `info` is the `State` its thread boxed for this port, freed
    // only after the port is invalidated; the port's callbacks run on that
    // one thread, so nothing else holds a reference.
    let state = unsafe { &mut *(info as *mut State) };
    match msgid {
        SURFACE_ID => {
            let id = unsafe { unarchive(data) }.and_then(|s| s.parse::<u32>().ok());
            // SAFETY: any ID may be looked up; the result is an IOSurface we
            // own, or null when there is none.
            state.surface = id.map(|id| unsafe { Owned::new(IOSurfaceLookup(id)) }).filter(|s| !s.is_null());
        }
        NEW_FRAME => {
            let Some(surface) = &state.surface else { return null() };
            let surface = surface.raw();
            // SAFETY: `surface` is a live IOSurface, kept by `state` for the
            // length of this call. Its memory is read only between the lock
            // and the unlock, and only as far as `readable` allows.
            unsafe {
                if IOSurfaceLock(surface, 1, null_mut()) != 0 {
                    return null();
                }
                let (w, h) = (IOSurfaceGetWidth(surface), IOSurfaceGetHeight(surface));
                let stride = IOSurfaceGetBytesPerRow(surface);
                let base = IOSurfaceGetBaseAddress(surface);
                // The surface is another process's: read it only if it is
                // what Syphon says it is and every row lies inside it.
                let ok = !base.is_null() && readable(IOSurfaceGetPixelFormat(surface), w, h, stride, IOSurfaceGetAllocSize(surface));
                if ok {
                    let row = w * 4;
                    state.frame.resize(row * h, 0);
                    // The surface's first row is the bottom of the picture.
                    for y in 0..h {
                        let from = std::slice::from_raw_parts(base.add((h - 1 - y) * stride), row);
                        state.frame[y * row..(y + 1) * row].copy_from_slice(from);
                    }
                }
                IOSurfaceUnlock(surface, 1, null_mut());
                if ok {
                    (state.on_frame)(w as u32, h as u32, &state.frame);
                }
            }
        }
        RETIRE_SERVER => state.retired = true,
        _ => {}
    }
    null()
}

/// Receiving one server's frames.
pub struct Client {
    server: String,
    port_name: String,
    run_loop: Arc<Mutex<Option<Owned>>>,
    thread: Option<JoinHandle<()>>,
}

impl Client {
    /// Join the server with `uuid`; each new frame (BGRA, rows packed, top
    /// first) goes to `on_frame`, from the client's thread.
    pub fn connect(uuid: &str, on_frame: impl FnMut(u32, u32, &[u8]) + Send + 'static) -> Result<Client> {
        let port_name = unsafe {
            let u = Owned::new(CFUUIDCreate(null()));
            let s = Owned::new(CFUUIDCreateString(null(), u.raw()));
            format!("info.v002.Syphon.{}", string(s.raw()).unwrap_or_default())
        };
        let run_loop = Arc::new(Mutex::new(None::<Owned>));
        let (started_tx, started_rx) = channel::<bool>();
        let (name, rl, server) = (port_name.clone(), run_loop.clone(), uuid.to_string());
        let on_frame: OnFrame = Box::new(on_frame);
        let thread = std::thread::Builder::new().name("syphon-client".into()).spawn(move || {
            let state = Box::into_raw(Box::new(State { surface: None, frame: Vec::new(), on_frame, retired: false }));
            let n = cfstr(&name);
            let mut ctx = MessagePortContext { version: 0, info: state as *mut c_void, retain: None, release: None, copy_description: None };
            // SAFETY: `n` is a live CFString and `ctx` is copied by the call.
            // `state` outlives the port: it is freed after the invalidate.
            let port = unsafe { Owned::new(CFMessagePortCreateLocal(null(), n.raw(), on_message, &mut ctx, null_mut())) };
            if port.is_null() {
                let _ = started_tx.send(false);
                drop(unsafe { Box::from_raw(state) });
                return;
            }
            unsafe {
                let source = Owned::new(CFMessagePortCreateRunLoopSource(null(), port.raw(), 0));
                let current = CFRunLoopGetCurrent();
                CFRunLoopAddSource(current, source.raw(), kCFRunLoopDefaultMode);
                // The run loop is borrowed: retain it to own a reference.
                CFRetain(current);
                *rl.lock().unwrap() = Some(Owned::new(current));
            }
            // A server that does not take the request in time has not added
            // us, so that is a failure too.
            let joined = send(&server, ADD_FOR_INFO, archive_string(&name).as_deref()) == Sent::Yes && send(&server, ADD_FOR_FRAMES, archive_string(&name).as_deref()) == Sent::Yes;
            let _ = started_tx.send(joined);
            if joined {
                unsafe { CFRunLoopRun() };
            }
            unsafe { CFMessagePortInvalidate(port.raw()) };
            drop(port);
            drop(unsafe { Box::from_raw(state) });
        })?;
        if !started_rx.recv().unwrap_or(false) {
            let _ = thread.join();
            bail!("The Syphon server is gone or not answering");
        }
        Ok(Client { server: uuid.to_string(), port_name, run_loop, thread: Some(thread) })
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let me = archive_string(&self.port_name);
        send(&self.server, REMOVE_FOR_FRAMES, me.as_deref());
        send(&self.server, REMOVE_FOR_INFO, me.as_deref());
        if let Some(rl) = self.run_loop.lock().unwrap().as_ref() {
            // SAFETY: a live CFRunLoop; stopping it is safe from any thread.
            unsafe { CFRunLoopStop(rl.raw()) };
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_bgra_surface_with_whole_rows_is_read() {
        // 8 by 4, rows of 32 bytes, 128 allocated: exactly enough.
        assert!(readable(BGRA, 8, 4, 32, 128));
        // Padded rows are fine as long as the last row fits.
        assert!(readable(BGRA, 8, 4, 64, 3 * 64 + 32));
        // Another pixel format (two bytes a pixel) is not read as BGRA.
        assert!(!readable(0x3276_7579, 8, 4, 32, 128));
        // Rows shorter than the width says would run into the next row and
        // past the end.
        assert!(!readable(BGRA, 8, 4, 16, 128));
        // Less memory than the rows need.
        assert!(!readable(BGRA, 8, 4, 32, 127));
        assert!(!readable(BGRA, 8, 4, 64, 3 * 64 + 31));
        // No picture, and sizes whose byte counts would overflow.
        assert!(!readable(BGRA, 0, 4, 0, 0));
        assert!(!readable(BGRA, usize::MAX / 2, 4, usize::MAX, usize::MAX));
        assert!(!readable(BGRA, 8, MAX_SIDE + 1, 32, usize::MAX));
    }
}
