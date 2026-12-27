//! Syphon: the picture shared with other apps on this Mac.
//!
//! A Syphon server written against the protocol, with no Syphon framework:
//! only the system's CoreFoundation, IOSurface and Foundation. The wire
//! protocol has not changed since 2010 (Syphon's own source, BSD licensed,
//! is the reference):
//!
//! - The server is named `info.v002.Syphon.<UUID>`. It posts the
//!   distributed notification `info.v002.Syphon.ServerAnnounce` with a
//!   description of itself, and posts it again whenever anyone posts
//!   `ServerAnnounceRequest` (a client that hears nothing for 6 seconds
//!   after a request drops the server). `ServerRetire` when it stops.
//! - It listens on a CFMessagePort with that name. A client sends its own
//!   port's name with message 0 (add me for the surface) and 1 (add me for
//!   frames), 2 and 3 to leave. The server answers on the client's port
//!   with 2 (the IOSurface ID) and 1 (a new frame), and 3 when it retires.
//!   Payloads are NSKeyedArchiver archives of an NSString or NSNumber.
//! - The picture is one global IOSurface, BGRA, written for every frame
//!   and replaced only when the size changes. Clients find it with
//!   `IOSurfaceLookup`. Its first row is the bottom of the picture, the
//!   OpenGL convention the clients follow.
//!
//! Messages to clients go from a thread per client, newest of each kind
//! only: a client that is slow to take them (the send waits) holds up
//! neither the picture nor the other clients. A send waits one second at
//! most (`ffi::SEND_TIMEOUT`). A client that misses that skips the frame
//! and stays a client; a new surface is offered to it again until it takes
//! it. Only a client whose port is gone is forgotten. Stopping the server
//! can therefore take up to two seconds for each client that is stuck: one
//! for the send under way and one for telling it the server has retired.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::ptr::{self, null, null_mut};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use anyhow::{Result, bail};

use crate::ffi::*;

/// A message to a client: its ID and payload.
type Message = (i32, Option<Vec<u8>>);

/// A client's messages, newest of each kind only, sent from its own thread;
/// and whether it is closing.
struct Outbox {
    queue: Mutex<(VecDeque<Message>, bool)>,
    ready: Condvar,
}

struct Client {
    info: bool,
    frames: bool,
    outbox: Arc<Outbox>,
    thread: Option<JoinHandle<()>>,
}

impl Client {
    fn new(name: String, shared: Arc<Mutex<Clients>>) -> Client {
        let outbox = Arc::new(Outbox { queue: Mutex::new((VecDeque::new(), false)), ready: Condvar::new() });
        let ob = outbox.clone();
        let thread = std::thread::Builder::new()
            .name("syphon-client".into())
            .spawn(move || loop {
                let next = {
                    let mut q = ob.queue.lock().unwrap();
                    while q.0.is_empty() && !q.1 {
                        q = ob.ready.wait(q).unwrap();
                    }
                    // Closing: what is still waiting is for a client that
                    // has left or a server that is stopping.
                    if q.1 {
                        return;
                    }
                    match q.0.pop_front() {
                        Some(m) => m,
                        None => return,
                    }
                };
                match send(&name, next.0, next.1.as_deref()) {
                    Sent::Yes => {}
                    // A frame it did not take is a frame it skips: the next
                    // one says the same thing. The surface it must hear of,
                    // or it would go on reading the old one, so that is
                    // tried again unless a newer one is waiting or the
                    // client is being dropped.
                    Sent::TimedOut => {
                        let mut q = ob.queue.lock().unwrap();
                        if next.0 == SURFACE_ID && !q.1 && !q.0.iter().any(|(id, _)| *id == SURFACE_ID) {
                            q.0.push_front(next);
                        }
                    }
                    Sent::Gone => {
                        // Forget it (its thread ends when dropped).
                        let gone = shared.lock().unwrap().map.remove(&name);
                        if let Some(mut c) = gone {
                            c.thread = None;
                        }
                        return;
                    }
                }
            })
            .expect("starting a Syphon client thread");
        Client { info: false, frames: false, outbox, thread: Some(thread) }
    }

    fn post(&self, msgid: i32, payload: Option<Vec<u8>>) {
        let mut q = self.outbox.queue.lock().unwrap();
        q.0.retain(|(id, _)| *id != msgid);
        q.0.push_back((msgid, payload));
        self.outbox.ready.notify_one();
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.outbox.queue.lock().unwrap().1 = true;
        self.outbox.ready.notify_one();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[derive(Default)]
struct Clients {
    map: HashMap<String, Client>,
    /// The surface clients are told about, once there is one.
    surface: Option<u32>,
}

/// What the run-loop thread's callbacks reach.
struct Shared {
    uuid: String,
    description: Owned,
    clients: Arc<Mutex<Clients>>,
}

pub struct Server {
    shared: Arc<Shared>,
    surface: Option<(Owned, u32, u32)>,
    run_loop: Arc<Mutex<Option<Owned>>>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// The name clients know it by.
    pub fn uuid(&self) -> &str {
        &self.shared.uuid
    }

    /// A server listed under `app_name` in clients.
    pub fn start(app_name: &str) -> Result<Server> {
        let uuid = unsafe {
            let u = Owned::new(CFUUIDCreate(null()));
            let s = Owned::new(CFUUIDCreateString(null(), u.raw()));
            format!("info.v002.Syphon.{}", string(s.raw()).unwrap_or_default())
        };
        let surfaces = {
            let kind = cfdict(&[(&cfstr("SyphonSurfaceType"), &cfstr("SyphonSurfaceTypeIOSurface"))]);
            if kind.is_null() {
                bail!("Could not describe the Syphon server");
            }
            // SAFETY: an array of one live object, which the array retains;
            // the result is a new immutable CFArray we own.
            unsafe { Owned::new(CFArrayCreate(null(), &kind.raw(), 1, &kCFTypeArrayCallBacks)) }
        };
        let description = cfdict(&[
            (&cfstr(VERSION_KEY), &cfnum(0)),
            (&cfstr(NAME_KEY), &cfstr("")),
            (&cfstr(UUID_KEY), &cfstr(&uuid)),
            (&cfstr(APP_NAME_KEY), &cfstr(app_name)),
            (&cfstr(SURFACES_KEY), &surfaces),
        ]);
        let shared = Arc::new(Shared { uuid, description, clients: Arc::new(Mutex::new(Clients::default())) });
        // The run loop that receives clients' messages and announce
        // requests runs on a thread of its own.
        let run_loop = Arc::new(Mutex::new(None::<Owned>));
        let (started_tx, started_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let given_up = Arc::new(Mutex::new(false));
        let (sh, rl, gu) = (shared.clone(), run_loop.clone(), given_up.clone());
        let thread = std::thread::Builder::new().name("syphon".into()).spawn(move || serve(sh, rl, started_tx, gu))?;
        // Opening the port and announcing are calls to system services. If
        // one of them hangs, the caller (an output being opened) gets an
        // error instead of hanging with it.
        let started = match started_rx.recv_timeout(START_TIMEOUT) {
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                // The thread reports under this lock, so either it has
                // reported by now or it will see that nobody is waiting,
                // undo what it did and end by itself.
                let mut given_up = given_up.lock().unwrap();
                match started_rx.try_recv() {
                    Ok(r) => Ok(r),
                    Err(_) => {
                        *given_up = true;
                        bail!("Syphon did not start within {} seconds", START_TIMEOUT.as_secs());
                    }
                }
            }
            other => other.map_err(|_| ()),
        };
        match started {
            Ok(Ok(())) => Ok(Server { shared, surface: None, run_loop, thread: Some(thread) }),
            Ok(Err(e)) => {
                let _ = thread.join();
                bail!(e)
            }
            Err(_) => bail!("Syphon stopped"),
        }
    }
}

/// How long [`Server::start`] waits for the server's thread to open its
/// port and announce itself. Both normally take a few milliseconds.
const START_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// Post one of Syphon's notifications with this server's description.
fn notify(shared: &Shared, name: &str) {
    let (name, object) = (cfstr(name), cfstr(&shared.uuid));
    // SAFETY: live objects (the description may be null, which posts none).
    unsafe { CFNotificationCenterPostNotificationWithOptions(CFNotificationCenterGetDistributedCenter(), name.raw(), object.raw(), shared.description.raw(), DELIVER_IMMEDIATELY_OPTION) }
}

fn serve(shared: Arc<Shared>, run_loop: Arc<Mutex<Option<Owned>>>, started: std::sync::mpsc::Sender<Result<(), String>>, given_up: Arc<Mutex<bool>>) {
    let info = Arc::as_ptr(&shared) as *mut c_void;
    let name = cfstr(&shared.uuid);
    let mut ctx = MessagePortContext { version: 0, info, retain: None, release: None, copy_description: None };
    // SAFETY: `name` is a live CFString and `ctx` is copied by the call.
    // `info` points into `shared`, which this thread holds until it returns,
    // after the port is invalidated.
    let port = unsafe { Owned::new(CFMessagePortCreateLocal(null(), name.raw(), on_message, &mut ctx, null_mut())) };
    if port.is_null() {
        let _ = started.send(Err("Could not open Syphon's message port".into()));
        return;
    }
    let center = unsafe { CFNotificationCenterGetDistributedCenter() };
    unsafe {
        let source = Owned::new(CFMessagePortCreateRunLoopSource(null(), port.raw(), 0));
        let rl = CFRunLoopGetCurrent();
        CFRunLoopAddSource(rl, source.raw(), kCFRunLoopDefaultMode);
        // The run loop is borrowed: retain it to own a reference.
        CFRetain(rl);
        *run_loop.lock().unwrap() = Some(Owned::new(rl));
        // Distributed notifications arrive on the main thread's run loop
        // (the app's), whichever thread asks for them.
        let request = cfstr(ANNOUNCE_REQUEST);
        CFNotificationCenterAddObserver(center, info, on_announce_request, request.raw(), null(), SUSPENSION_DELIVER_IMMEDIATELY);
    }
    notify(&shared, ANNOUNCE);
    // Run only if `start` is still waiting: a server nobody holds could
    // never be stopped.
    let wanted = {
        let given_up = given_up.lock().unwrap();
        !*given_up && started.send(Ok(())).is_ok()
    };
    if wanted {
        unsafe { CFRunLoopRun() };
    } else {
        notify(&shared, RETIRE);
    }
    unsafe {
        CFNotificationCenterRemoveEveryObserver(center, info);
        CFMessagePortInvalidate(port.raw());
    }
}

extern "C" fn on_announce_request(_: CFRef, observer: *mut c_void, _: CFRef, _: CFRef, _: CFRef) {
    // SAFETY: `observer` points into the `Arc<Shared>` the serve thread
    // holds until after it has removed this observer.
    let shared = unsafe { &*(observer as *const Shared) };
    notify(shared, ANNOUNCE);
}

extern "C" fn on_message(_: CFRef, msgid: i32, data: CFRef, info: *mut c_void) -> CFRef {
    // SAFETY: `info` points into the `Arc<Shared>` the serve thread holds
    // until after it has invalidated this port.
    let shared = unsafe { &*(info as *const Shared) };
    let Some(client) = (unsafe { unarchive(data) }) else { return null() };
    let mut clients = shared.clients.lock().unwrap();
    let surface = clients.surface;
    match msgid {
        ADD_FOR_INFO | ADD_FOR_FRAMES => {
            let all = shared.clients.clone();
            let c = clients.map.entry(client.clone()).or_insert_with(|| Client::new(client, all));
            if msgid == ADD_FOR_INFO {
                c.info = true;
                if let Some(id) = surface {
                    c.post(SURFACE_ID, archive_number(id));
                }
            } else {
                c.frames = true;
                if surface.is_some() {
                    c.post(NEW_FRAME, None);
                }
            }
        }
        REMOVE_FOR_INFO | REMOVE_FOR_FRAMES => {
            if let Some(c) = clients.map.get_mut(&client) {
                if msgid == REMOVE_FOR_INFO {
                    c.info = false;
                } else {
                    c.frames = false;
                }
                if !c.info && !c.frames {
                    // Dropped (its thread joined) once the lock is let go.
                    let gone = clients.map.remove(&client);
                    drop(clients);
                    drop(gone);
                    return null();
                }
            }
        }
        _ => {}
    }
    null()
}

impl Server {
    /// Publish a `w` by `h` BGRA picture (rows packed).
    pub fn publish(&mut self, w: u32, h: u32, src: &[u8]) {
        if w == 0 || h == 0 || src.len() < w as usize * h as usize * 4 {
            return;
        }
        let mut changed = false;
        if self.surface.as_ref().is_none_or(|(_, sw, sh)| (*sw, *sh) != (w, h)) {
 let (width, height, format, bytes) = (cfnum(w as i64), cfnum(h as i64), cfnum(BGRA as i64), cfnum(4));
            // The keys and `true` are the frameworks' own constants.
            let props = unsafe {
                cfdict_raw(&[
                    (kIOSurfaceIsGlobal, kCFBooleanTrue),
                    (kIOSurfaceWidth, width.raw()),
                    (kIOSurfaceHeight, height.raw()),
                    (kIOSurfacePixelFormat, format.raw()),
                    (kIOSurfaceBytesPerElement, bytes.raw()),
                ])
            };
            // SAFETY: `props` is a live dictionary, or null if it could not
            // be made, which is checked first.
            let s = if props.is_null() { props } else { unsafe { Owned::new(IOSurfaceCreate(props.raw())) } };
            if s.is_null() {
                log::warn!("Syphon: could not make a {w}x{h} surface");
                return;
            }
            self.surface = Some((s, w, h));
            changed = true;
        }
        let Some((surface, _, _)) = &self.surface else { return };
        let surface = surface.raw();
        // SAFETY: `surface` is a live IOSurface this server made `w` by `h`.
        // Rows are written only between the lock and the unlock, each `row`
        // bytes from `src` (long enough, checked above) to a row of the
        // surface, whose rows are at least `row` long (checked below).
        unsafe {
            if IOSurfaceLock(surface, 0, null_mut()) != 0 {
                return;
            }
            let base = IOSurfaceGetBaseAddress(surface);
            let stride = IOSurfaceGetBytesPerRow(surface);
            let row = w as usize * 4;
            if base.is_null() || stride < row {
                IOSurfaceUnlock(surface, 0, null_mut());
                return;
            }
            // First row in memory is the bottom of the picture.
            for y in 0..h as usize {
                let from = &src[(h as usize - 1 - y) * row..][..row];
                ptr::copy_nonoverlapping(from.as_ptr(), base.add(y * stride), row);
            }
            IOSurfaceUnlock(surface, 0, null_mut());
        }
        // SAFETY: a live IOSurface.
        let id = unsafe { IOSurfaceGetID(surface) };
        let mut clients = self.shared.clients.lock().unwrap();
        clients.surface = Some(id);
        for c in clients.map.values() {
            if changed && c.info {
                c.post(SURFACE_ID, archive_number(id));
            }
            if c.frames {
                c.post(NEW_FRAME, None);
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let clients = std::mem::take(&mut self.shared.clients.lock().unwrap().map);
        for (name, c) in &clients {
            if c.info {
                // One try each: a client that does not take it still hears
                // the retire notification below.
                send(name, RETIRE_SERVER, None);
            }
        }
        drop(clients);
        notify(&self.shared, RETIRE);
        if let Some(rl) = self.run_loop.lock().unwrap().as_ref() {
            // SAFETY: a live CFRunLoop; stopping it is safe from any thread.
            unsafe { CFRunLoopStop(rl.raw()) };
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

