//! MIDI input from every port the OS has. Ports plugged in later (or a
//! network MIDI session started) are picked up by [`Inputs::refresh`].
//! Whole messages are passed on, one at a time: SysEx (put back together
//! per port) and, if asked for, channel messages (with running status
//! filled in).

use std::sync::Arc;
use std::time::Duration;

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
use crate::parser::Parser;

/// Called with each whole message from any port, on a MIDI thread.
pub type Handler = Arc<dyn Fn(&[u8]) + Send + Sync>;

/// How a tool shows itself to other MIDI software.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Names {
    /// The client, such as "Airsplice Player" (CoreMIDI and ALSA; WinMM
    /// has none).
    pub client: &'static str,
    /// Our port, such as "MIDI Show Control" (ALSA only, where every
    /// input is connected to it).
    pub port: &'static str,
}

/// Which messages are passed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Messages {
    /// SysEx only, such as MIDI Show Control.
    SysEx,
    /// SysEx and channel messages (notes, controllers and the rest).
    All,
}

impl Messages {
    /// Whether to pass on a whole message.
    fn wanted(self, message: &[u8]) -> bool {
        self == Messages::All || message.first() == Some(&0xf0)
    }
}

/// Listening on every MIDI input.
pub struct Inputs(imp::Inputs);

impl Inputs {
    pub fn new(names: Names, messages: Messages, on_message: Handler) -> Result<Self, String> {
        imp::Inputs::new(names, messages, on_message).map(Self)
    }

    /// Connect the ports that have appeared, let go of those that have
    /// gone; the names of those connected, sorted.
    pub fn refresh(&mut self) -> Vec<String> {
        let mut names = self.0.refresh();
        names.sort();
        names
    }

    /// Wait up to `time`, receiving meanwhile.
    pub fn wait(&mut self, time: Duration) {
        self.0.wait(time)
    }

    /// Let go of every input, until the next refresh.
    pub fn close(&mut self) {
        self.0.close()
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::collections::HashMap;
    use std::time::Duration;

    use core_foundation_sys::runloop::{CFRunLoopRunInMode, kCFRunLoopDefaultMode};
    use coremidi::{Client, InputPort, PacketList, Sources};

    use super::{Handler, Messages, Names, Parser};

    pub struct Inputs {
        client: Client,
        /// By source id: its name and the port listening to it. A port
        /// each, so each source's stream is parsed on its own.
        ports: HashMap<u32, (String, InputPort)>,
        messages: Messages,
        on: Handler,
    }

    impl Inputs {
        pub fn new(names: Names, messages: Messages, on: Handler) -> Result<Self, String> {
            let client = Client::new(names.client).map_err(|s| format!("CoreMIDI error {s}"))?;
            Ok(Self { client, ports: HashMap::new(), messages, on })
        }

        pub fn refresh(&mut self) -> Vec<String> {
            let now: Vec<_> = Sources.into_iter().filter_map(|s| Some((s.unique_id()?, s))).collect();
            self.ports.retain(|id, _| now.iter().any(|(i, _)| i == id));
            for (id, source) in now {
                if self.ports.contains_key(&id) {
                    continue;
                }
                let name = source.display_name().unwrap_or_else(|| "MIDI input".into());
                let on = self.on.clone();
                let messages = self.messages;
                let mut parser = Parser::default();
                let port = self.client.input_port(&name, move |packets: &PacketList| {
                    for packet in packets.iter() {
                        for m in parser.push(packet.data()) {
                            if messages.wanted(&m) {
                                on(&m);
                            }
                        }
                    }
                });
                match port.and_then(|p| p.connect_source(&source).map(|_| p)) {
                    Ok(port) => {
                        self.ports.insert(id, (name, port));
                    }
                    Err(s) => log::warn!("MIDI input {name}: CoreMIDI error {s}"),
                }
            }
            self.ports.values().map(|(name, _)| name.clone()).collect()
        }

        pub fn close(&mut self) {
            self.ports.clear();
        }

        pub fn wait(&mut self, time: Duration) {
            // CoreMIDI updates its list of sources through this thread's
            // run loop.
            unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, time.as_secs_f64(), 0) };
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::collections::HashMap;
    use std::ffi::CString;
    use std::time::{Duration, Instant};

    use alsa::seq::{Addr, ClientIter, EvCtrl, EvNote, EventType, PortCap, PortIter, PortSubscribe, PortType, Seq};
    use alsa::{Direction, PollDescriptors};

    use super::{Handler, Messages, Names, Parser};

    pub struct Inputs {
        seq: Seq,
        /// Our port, that every input is connected to.
        port: i32,
        /// The inputs connected, by address, and their names.
        connected: HashMap<Addr, String>,
        sysex: HashMap<Addr, Parser>,
        messages: Messages,
        on: Handler,
    }

    fn error(e: alsa::Error) -> String {
        format!("ALSA sequencer: {e}")
    }

    impl Inputs {
        pub fn new(names: Names, messages: Messages, on: Handler) -> Result<Self, String> {
            let seq = Seq::open(None, Some(Direction::Capture), true).map_err(error)?;
            let name = CString::new(names.client).unwrap_or_default();
            seq.set_client_name(&name).map_err(error)?;
            let port_name = CString::new(names.port).unwrap_or_default();
            let port = seq
                .create_simple_port(&port_name, PortCap::WRITE | PortCap::SUBS_WRITE, PortType::MIDI_GENERIC | PortType::APPLICATION)
                .map_err(error)?;
            Ok(Self { seq, port, connected: HashMap::new(), sysex: HashMap::new(), messages, on })
        }

        pub fn refresh(&mut self) -> Vec<String> {
            let Ok(me) = self.seq.client_id() else { return Vec::new() };
            let mut now = Vec::new();
            for client in ClientIter::new(&self.seq) {
                // Not the system's ports (timer, announcements), not ours.
                let id = client.get_client();
                if id == 0 || id == me {
                    continue;
                }
                for port in PortIter::new(&self.seq, id) {
                    let caps = port.get_capability();
                    if caps.contains(PortCap::READ | PortCap::SUBS_READ) && !caps.contains(PortCap::NO_EXPORT) {
                        now.push((port.addr(), port.get_name().unwrap_or("MIDI input").to_string()));
                    }
                }
            }
            // ALSA drops a subscription itself when its port goes.
            self.connected.retain(|addr, _| now.iter().any(|(a, _)| a == addr));
            self.sysex.retain(|addr, _| now.iter().any(|(a, _)| a == addr));
            for (addr, name) in now {
                if self.connected.contains_key(&addr) {
                    continue;
                }
                let subscribe = PortSubscribe::empty().and_then(|s| {
                    s.set_sender(addr);
                    s.set_dest(Addr { client: me, port: self.port });
                    self.seq.subscribe_port(&s)
                });
                match subscribe {
                    Ok(()) => {
                        self.connected.insert(addr, name);
                    }
                    Err(e) => log::warn!("MIDI input {name}: {}", error(e)),
                }
            }
            self.connected.values().cloned().collect()
        }

        pub fn close(&mut self) {
            if let Ok(me) = self.seq.client_id() {
                for addr in self.connected.keys() {
                    let _ = self.seq.unsubscribe_port(*addr, Addr { client: me, port: self.port });
                }
            }
            self.connected.clear();
            self.sysex.clear();
        }

        pub fn wait(&mut self, time: Duration) {
            let until = Instant::now() + time;
            let channel = self.messages == Messages::All;
            loop {
                let mut input = self.seq.input();
                while let Ok(event) = input.event_input() {
                    // The sequencer delivers channel messages decoded:
                    // they are put back as bytes, 7 bits each.
                    let short = |status: u8, channel: u8, a: u32, b: i64| [status | (channel & 0x0f), (a & 0x7f) as u8, (b & 0x7f) as u8];
                    match event.get_type() {
                        EventType::Sysex => {
                            if let Some(data) = event.get_ext() {
                                for m in self.sysex.entry(event.get_source()).or_default().push(data) {
                                    if self.messages.wanted(&m) {
                                        (self.on)(&m);
                                    }
                                }
                            }
                        }
                        EventType::Noteon | EventType::Noteoff if channel => {
                            if let Some(n) = event.get_data::<EvNote>() {
                                let status = if event.get_type() == EventType::Noteon { 0x90 } else { 0x80 };
                                (self.on)(&short(status, n.channel, n.note.into(), n.velocity.into()));
                            }
                        }
                        EventType::Controller if channel => {
                            if let Some(c) = event.get_data::<EvCtrl>() {
                                (self.on)(&short(0xb0, c.channel, c.param, c.value.into()));
                            }
                        }
                        _ => {}
                    }
                }
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return;
                }
                match (&self.seq, Some(Direction::Capture)).get() {
                    Ok(mut fds) => {
                        let _ = alsa::poll::poll(&mut fds, left.as_millis().max(1) as i32);
                    }
                    Err(_) => std::thread::sleep(left),
                }
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use windows_sys::Win32::Media::Audio::{
        CALLBACK_FUNCTION, HMIDIIN, MIDIHDR, MIDIINCAPSW, midiInAddBuffer, midiInClose, midiInGetDevCapsW, midiInGetNumDevs, midiInOpen,
        midiInPrepareHeader, midiInReset, midiInStart, midiInStop, midiInUnprepareHeader,
    };
    use windows_sys::Win32::Media::{MM_MIM_DATA, MM_MIM_LONGDATA, MMSYSERR_NOERROR};

    use super::{Handler, Messages, Names, Parser};
    use crate::parser::data_len;

    /// SysEx buffers handed to the driver per device, and their size.
    const BUFFERS: usize = 4;
    const BUFFER_SIZE: usize = 1024;

    struct Shared {
        on: Handler,
        messages: Messages,
        sysex: Mutex<Parser>,
        /// While closing, buffers coming back are not handed out again.
        closing: AtomicBool,
    }

    struct Device {
        handle: HMIDIIN,
        // Boxed: the driver holds each header's address while the Vec grows.
        #[allow(clippy::vec_box)]
        headers: Vec<Box<MIDIHDR>>,
        _buffers: Vec<Vec<u8>>,
        shared: Box<Shared>,
    }

    // SAFETY: what keeps `Device` from being `Send` by itself is raw
    // pointers: the `HMIDIIN` and each header's `lpData`. Neither ties it
    // to a thread. A WinMM input handle belongs to the process, and the
    // `midiIn` calls made with it here (stop, reset, unprepare, close) may
    // come from any thread; none is made from the driver's callback, which
    // is the one place WinMM forbids them. `lpData` points into a buffer in
    // `_buffers`, a heap allocation that moves with the `Device` without
    // changing address, as do the boxed headers and `shared` the driver
    // holds addresses of. `Shared` is reached from the driver's thread
    // through a shared reference only, and is `Sync` (an `Arc` of a `Send +
    // Sync` closure, a `Mutex`, an atomic). So a `Device` may be moved to,
    // and dropped on, another thread. It is not `Sync`, and need not be.
    unsafe impl Send for Device {}

    impl Drop for Device {
        fn drop(&mut self) {
            self.shared.closing.store(true, Ordering::SeqCst);
            unsafe {
                midiInStop(self.handle);
                // Hands every buffer back.
                midiInReset(self.handle);
                for h in &mut self.headers {
                    midiInUnprepareHeader(self.handle, &mut **h, size_of::<MIDIHDR>() as u32);
                }
                midiInClose(self.handle);
            }
        }
    }

    extern "system" fn callback(handle: HMIDIIN, msg: u32, instance: usize, param1: usize, _: usize) {
        let shared = unsafe { &*(instance as *const Shared) };
        match msg {
            // A short message, packed: status in the low byte, then the
            // data bytes. WinMM fills in running status.
            MM_MIM_DATA if shared.messages == Messages::All => {
                let [status, a, b, _] = (param1 as u32).to_le_bytes();
                if (0x80..=0xef).contains(&status) {
                    let m = [status, a & 0x7f, b & 0x7f];
                    (shared.on)(&m[..1 + data_len(status)]);
                }
            }
            MM_MIM_LONGDATA => {
                let header = param1 as *mut MIDIHDR;
                let (data, recorded) = unsafe { ((*header).lpData, (*header).dwBytesRecorded as usize) };
                if recorded > 0 {
                    let bytes = unsafe { std::slice::from_raw_parts(data, recorded) };
                    let done = shared.sysex.lock().map(|mut p| p.push(bytes)).unwrap_or_default();
                    for m in done {
                        if shared.messages.wanted(&m) {
                            (shared.on)(&m);
                        }
                    }
                }
                if !shared.closing.load(Ordering::SeqCst) {
                    unsafe { midiInAddBuffer(handle, header, size_of::<MIDIHDR>() as u32) };
                }
            }
            _ => {}
        }
    }

    fn open(index: u32, messages: Messages, on: &Handler) -> Option<Device> {
        let shared = Box::new(Shared { on: on.clone(), messages, sysex: Mutex::new(Parser::default()), closing: AtomicBool::new(false) });
        let mut handle: HMIDIIN = std::ptr::null_mut();
        let instance = &*shared as *const Shared as usize;
        if unsafe { midiInOpen(&mut handle, index, callback as *const () as usize, instance, CALLBACK_FUNCTION) } != MMSYSERR_NOERROR {
            return None;
        }
        let mut device = Device { handle, headers: Vec::new(), _buffers: Vec::new(), shared };
        for _ in 0..BUFFERS {
            let mut buffer = vec![0u8; BUFFER_SIZE];
            let mut header = Box::new(MIDIHDR { lpData: buffer.as_mut_ptr(), dwBufferLength: BUFFER_SIZE as u32, ..Default::default() });
            unsafe {
                midiInPrepareHeader(handle, &mut *header, size_of::<MIDIHDR>() as u32);
                midiInAddBuffer(handle, &mut *header, size_of::<MIDIHDR>() as u32);
            }
            device.headers.push(header);
            device._buffers.push(buffer);
        }
        (unsafe { midiInStart(handle) } == MMSYSERR_NOERROR).then_some(device)
    }

    fn name(index: u32) -> Option<String> {
        let mut caps = MIDIINCAPSW::default();
        if unsafe { midiInGetDevCapsW(index as usize, &mut caps, size_of::<MIDIINCAPSW>() as u32) } != MMSYSERR_NOERROR {
            return None;
        }
        let name = caps.szPname;
        let len = name.iter().position(|c| *c == 0).unwrap_or(name.len());
        Some(String::from_utf16_lossy(&name[..len]))
    }

    pub struct Inputs {
        /// By name: devices are numbered afresh when one is plugged in.
        devices: HashMap<String, Device>,
        messages: Messages,
        on: Handler,
    }

    // `Inputs` is `Send` because its fields are: asserted, so that a field
    // added later that is not cannot go unnoticed behind a blanket impl.
    const _: fn() = || {
        fn is_send<T: Send>() {}
        is_send::<Inputs>();
    };


    impl Inputs {
        pub fn new(_: Names, messages: Messages, on: Handler) -> Result<Self, String> {
            Ok(Self { devices: HashMap::new(), messages, on })
        }

        pub fn refresh(&mut self) -> Vec<String> {
            let now: Vec<(u32, String)> = (0..unsafe { midiInGetNumDevs() }).filter_map(|i| Some((i, name(i)?))).collect();
            self.devices.retain(|n, _| now.iter().any(|(_, m)| m == n));
            for (index, name) in now {
                if !self.devices.contains_key(&name) {
                    match open(index, self.messages, &self.on) {
                        Some(device) => {
                            self.devices.insert(name, device);
                        }
                        None => log::warn!("MIDI input {name}: could not be opened"),
                    }
                }
            }
            self.devices.keys().cloned().collect()
        }

        pub fn close(&mut self) {
            self.devices.clear();
        }

        pub fn wait(&mut self, time: Duration) {
            std::thread::sleep(time);
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
mod imp {
    use std::time::Duration;

    use super::{Handler, Messages, Names};

    pub struct Inputs;

    impl Inputs {
        pub fn new(_: Names, _: Messages, _: Handler) -> Result<Self, String> {
            Err("MIDI is not supported on this system".into())
        }

        pub fn refresh(&mut self) -> Vec<String> {
            Vec::new()
        }

        pub fn close(&mut self) {}

        pub fn wait(&mut self, time: Duration) {
            std::thread::sleep(time);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sysex_alone_or_every_message() {
        assert!(Messages::SysEx.wanted(&[0xf0, 0x7f, 0xf7]));
        assert!(!Messages::SysEx.wanted(&[0x90, 60, 100]));
        assert!(Messages::All.wanted(&[0x90, 60, 100]));
        assert!(Messages::All.wanted(&[0xf0, 0x7f, 0xf7]));
    }
}
