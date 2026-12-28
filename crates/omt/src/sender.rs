//! Sending: listens for receivers, announces itself by DNS-SD, and sends
//! each picture (encoded once, to every receiver that asked for video) and
//! sound to the receivers that asked for it.
//!
//! A receiver opens two connections, one for video and one for sound, and
//! says what each wants with exact XML strings: video, audio, metadata, or
//! a preview (just the DC part of each VMX frame, flagged). Nothing is sent
//! on a connection until it asks. Each connection writes from its own
//! thread behind a short queue; one that falls behind loses pictures and
//! holds up nothing else.
//!
//! A picture that stays up is sent again every second, with the time it
//! is sent at. Apps hand over a picture only when it changes, and without
//! this a still would be silence: a receiver that joined during it would
//! have nothing to show, and one already there would take the sender for
//! gone (ours gives up after ten seconds of nothing).

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};

use crate::wire::{self, ALPHA_FLAG, METADATA, PREVIEW_FLAG};
use crate::{SERVICE, vmx};

/// What a connection asked for.
#[derive(Default)]
struct Wants {
    video: AtomicBool,
    audio: AtomicBool,
    metadata: AtomicBool,
    preview: AtomicBool,
}

impl Wants {
    fn anything(&self) -> bool {
        [&self.video, &self.audio, &self.metadata].iter().any(|w| w.load(Ordering::Relaxed))
    }
}

struct Connection {
    wants: Arc<Wants>,
    tx: SyncSender<Arc<Vec<u8>>>,
    closed: Arc<AtomicBool>,
}

/// What one sender allows the network.
#[derive(Clone, Copy)]
struct Limits {
    /// Connections at once. A receiver opens two, so this is 32 receivers:
    /// far more than a show has, and few enough that a peer opening
    /// connections in a loop costs a known number of threads.
    connections: usize,
    /// How long a connection may stay without asking for anything. A
    /// receiver asks as soon as it connects.
    subscribe_within: Duration,
    /// How long a frame may take to arrive once its first byte has.
    /// Receivers send only short commands, each in one write.
    frame_within: Duration,
    /// How long one write may wait for a receiver to take data. One that
    /// takes nothing for this long is cut off; a receiver that is alive
    /// connects again (ours within a second).
    write_within: Duration,
}

const LIMITS: Limits = Limits { connections: 64, subscribe_within: Duration::from_secs(10), frame_within: Duration::from_secs(5), write_within: Duration::from_secs(5) };

/// How often a connection's reader, waiting for a receiver that has
/// nothing to say (most never speak again after subscribing), looks up.
const IDLE_POLL: Duration = Duration::from_secs(1);

/// How long a picture stays up before it is sent again.
const REPEAT: Duration = Duration::from_secs(1);

/// The last picture sent, as it went: whole, and as a preview.
struct Still {
    full: Arc<Vec<u8>>,
    preview: Arc<Vec<u8>>,
    sent: Instant,
}

/// `frame` to every open connection that `wants` it.
fn deliver(connections: &Mutex<Vec<Connection>>, frame: &Arc<Vec<u8>>, wants: impl Fn(&Wants) -> bool) {
    let mut conns = connections.lock().unwrap();
    conns.retain(|c| !c.closed.load(Ordering::Relaxed));
    for c in conns.iter().filter(|c| wants(&c.wants)) {
        if let Err(TrySendError::Full(_)) = c.tx.try_send(frame.clone()) {
            log::debug!("OMT: a receiver is behind; dropped a frame");
        }
    }
}

fn whole(c: &Wants) -> bool {
    c.video.load(Ordering::Relaxed) && !c.preview.load(Ordering::Relaxed)
}

fn preview(c: &Wants) -> bool {
    c.video.load(Ordering::Relaxed) && c.preview.load(Ordering::Relaxed)
}

/// `frame` again, as if made at `ticks`.
fn restamped(frame: &[u8], ticks: i64) -> Arc<Vec<u8>> {
    let mut again = frame.to_vec();
    // After the header's version and kind.
    if let Some(stamp) = again.get_mut(2..10) {
        stamp.copy_from_slice(&ticks.to_le_bytes());
    }
    Arc::new(again)
}

/// Until `stop`: send the last picture again whenever it has been up for
/// `REPEAT` with nothing sent since.
fn repeat(connections: &Mutex<Vec<Connection>>, last: &Mutex<Option<Still>>, epoch: Instant, stop: &AtomicBool) {
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(100));
        let due = {
            let mut last = last.lock().unwrap();
            match last.as_mut() {
                Some(still) if still.sent.elapsed() >= REPEAT => {
                    still.sent = Instant::now();
                    Some((still.full.clone(), still.preview.clone()))
                }
                _ => None,
            }
        };
        let Some((full, small)) = due else { continue };
        let ticks = (epoch.elapsed().as_nanos() / 100) as i64;
        for (frame, wants) in [(full, whole as fn(&Wants) -> bool), (small, preview)] {
            let wanted = connections.lock().unwrap().iter().any(|c| !c.closed.load(Ordering::Relaxed) && wants(&c.wants));
            if wanted {
                deliver(connections, &restamped(&frame, ticks), wants);
            }
        }
    }
}

/// A picture to send: BGRA, rows `stride` bytes apart, with its alpha when
/// `alpha`.
#[derive(Clone, Copy)]
pub struct Image<'a> {
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    pub bgra: &'a [u8],
    pub alpha: bool,
}

impl<'a> Image<'a> {
    /// Opaque, rows packed.
    pub fn opaque(width: usize, height: usize, bgra: &'a [u8]) -> Image<'a> {
        Image { width, height, stride: width * 4, bgra, alpha: false }
    }
}

pub struct Sender {
    connections: Arc<Mutex<Vec<Connection>>>,
    port: u16,
    /// The address the listener is bound to, which says how to reach it
    /// from this computer to wake its thread.
    bound: SocketAddr,
    stop: Arc<AtomicBool>,
    accept: Option<JoinHandle<()>>,
    /// The last picture sent, and the thread that sends it again.
    last: Arc<Mutex<Option<Still>>>,
    repeat: Option<JoinHandle<()>>,
    mdns: Option<(mdns_sd::ServiceDaemon, String)>,
    encoder: Option<vmx::Encoder>,
    epoch: Instant,
}

/// A listener on every address of this computer at `port`, IPv6 and IPv4
/// together where it has IPv6.
#[cfg(not(windows))]
fn listen(port: u16) -> std::io::Result<TcpListener> {
    TcpListener::bind(SocketAddr::from((Ipv6Addr::UNSPECIFIED, port))).or_else(|_| TcpListener::bind(("0.0.0.0", port)))
}

/// A listener on every address of this computer at `port`, IPv6 and IPv4
/// together where it has IPv6. Windows makes an IPv6 listener IPv6 only
/// unless it is asked not to, and then lets a second sender take the same
/// port for IPv4: two senders on one port, each reached by half of the
/// receivers. So the listener is made for both, and a port in use is not
/// tried again for IPv4 alone.
#[cfg(windows)]
fn listen(port: u16) -> std::io::Result<TcpListener> {
    use socket2::{Domain, Socket, Type};
    let both = Socket::new(Domain::IPV6, Type::STREAM, None).and_then(|socket| {
        socket.set_only_v6(false)?;
        Ok(socket)
    });
    match both {
        Ok(socket) => {
            socket.bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)).into())?;
            socket.listen(128)?;
            Ok(socket.into())
        }
        // No IPv6 on this computer.
        Err(_) => TcpListener::bind(("0.0.0.0", port)),
    }
}

impl Sender {
    /// Listen on the first free port in `ports` as `name` (receivers list
    /// `HOSTNAME (name)`); announce it by DNS-SD when `announce`.
    pub fn start(name: &str, ports: std::ops::RangeInclusive<u16>, announce: bool) -> Result<Sender> {
        Sender::start_with(name, ports, announce, LIMITS)
    }

    fn start_with(name: &str, ports: std::ops::RangeInclusive<u16>, announce: bool, limits: Limits) -> Result<Sender> {
        let listener = ports
            .clone()
            .find_map(|p| listen(p).ok())
            .with_context(|| format!("No free port from {} to {}", ports.start(), ports.end()))?;
        Sender::on(listener, name, announce, limits)
    }

    /// A sender on a listener already bound.
    fn on(listener: TcpListener, name: &str, announce: bool, limits: Limits) -> Result<Sender> {
        let bound = listener.local_addr()?;
        let port = bound.port();
        let connections = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (conns, stopping) = (connections.clone(), stop.clone());
        let accept = std::thread::Builder::new().name("omt-accept".into()).spawn(move || {
            for stream in listener.incoming() {
                if stopping.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(stream) = stream else {
                    // Out of sockets, say: do not spin on it.
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                };
                let open = {
                    let mut list = conns.lock().unwrap();
                    list.retain(|c: &Connection| !c.closed.load(Ordering::Relaxed));
                    list.len()
                };
                if open >= limits.connections {
                    // Dropped, which closes it. Only this thread adds
                    // connections, so the count cannot have grown since.
                    log::warn!("OMT: {open} connections already; one more was refused");
                    continue;
                }
                if let Some(c) = connect(stream, &conns, limits) {
                    // Its reader may have ended already; it takes this lock
                    // to remove the connection only after saying so.
                    let mut list = conns.lock().unwrap();
                    if !c.closed.load(Ordering::Relaxed) {
                        list.push(c);
                    }
                }
            }
        })?;
        let mdns = if announce {
            match register(name, port) {
                Ok(m) => Some(m),
                Err(e) => {
                    // Receivers can still connect by address.
                    log::warn!("OMT: not announced on the network ({e:#})");
                    None
                }
            }
        } else {
            None
        };
        log::info!("OMT: sending on port {port}");
        let (last, epoch) = (Arc::new(Mutex::new(None)), Instant::now());
        let (conns, still, stopping) = (connections.clone(), last.clone(), stop.clone());
        let repeat = std::thread::Builder::new().name("omt-repeat".into()).spawn(move || repeat(&conns, &still, epoch, &stopping))?;
        Ok(Sender { connections, port, bound, stop, accept: Some(accept), last, repeat: Some(repeat), mdns, encoder: None, epoch })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// 100 ns ticks since the sender started.
    fn ticks(&self, at: Instant) -> i64 {
        (at.saturating_duration_since(self.epoch).as_nanos() / 100) as i64
    }

    fn send(&self, frame: Arc<Vec<u8>>, wants: impl Fn(&Wants) -> bool) {
        deliver(&self.connections, &frame, wants);
    }

    fn wanted(&self, wants: impl Fn(&Wants) -> bool) -> bool {
        self.connections.lock().unwrap().iter().any(|c| !c.closed.load(Ordering::Relaxed) && wants(&c.wants))
    }

    /// Whether any receiver wants video now, asked from any thread: no
    /// receiver, no need to make pictures to send.
    pub fn video_wanted(&self) -> impl Fn() -> bool + Send + Sync + 'static {
        let connections = self.connections.clone();
        move || connections.lock().unwrap().iter().any(|c| !c.closed.load(Ordering::Relaxed) && c.wants.video.load(Ordering::Relaxed))
    }

    /// Send `image`, shown at `at`. An odd width loses its last column.
    pub fn picture(&mut self, image: Image, fps: f64, at: Instant) {
        let Image { width, height, stride, bgra, alpha } = image;
        if !self.wanted(|w| w.video.load(Ordering::Relaxed)) {
            return;
        }
        let w = width & !1;
        if w < 16 || height < 16 || bgra.len() < stride * (height - 1) + width * 4 {
            return;
        }
        let packed;
        let bgra = if stride == w * 4 {
            &bgra[..w * 4 * height]
        } else {
            packed = (0..height).flat_map(|y| bgra[y * stride..y * stride + w * 4].iter().copied()).collect::<Vec<u8>>();
            &packed
        };
        let planes = vmx::planes_from_bgra_alpha(bgra, w, height, alpha);
        self.encode_and_send(planes.view(), fps, at);
    }

    /// Send a picture already in VMX's planes (BT.709 limited range,
    /// 4:2:2, with alpha if it has a fourth), shown at `at`: nothing is
    /// converted. The width must be even, and the picture at least 16 by
    /// 16; anything else is not sent.
    pub fn planes(&mut self, planes: vmx::View, fps: f64, at: Instant) {
        let vmx::View { width: w, height: h, y, cb, cr, a } = planes;
        let whole = y.len() >= w * h && cb.len() >= w / 2 * h && cr.len() >= w / 2 * h && a.is_none_or(|a| a.len() >= w * h);
        if !w.is_multiple_of(2) || w < 16 || h < 16 || !whole || !self.wanted(|w| w.video.load(Ordering::Relaxed)) {
            return;
        }
        self.encode_and_send(planes, fps, at);
    }

    fn encode_and_send(&mut self, planes: vmx::View, fps: f64, at: Instant) {
        let (w, height, alpha) = (planes.width, planes.height, planes.a.is_some());
        if self.encoder.as_ref().is_none_or(|e| e.size() != (w, height)) {
            self.encoder = Some(vmx::Encoder::new(w, height));
        }
        let frame = self.encoder.as_mut().unwrap().encode_view(planes);
        if frame.bytes.len() > vmx::MAX_FRAME {
            log::debug!("OMT: a {} byte frame is too large to send", frame.bytes.len());
            return;
        }
        let ticks = self.ticks(at);
        let flags = if alpha { ALPHA_FLAG } else { 0 };
        let full = Arc::new(wire::video_frame(ticks, (w, height), fps, flags, &frame.bytes));
        let small = Arc::new(wire::video_frame(ticks, (w, height), fps, flags | PREVIEW_FLAG, &frame.bytes[..frame.preview]));
        self.send(full.clone(), whole);
        self.send(small.clone(), preview);
        // Kept, to send again if nothing follows it.
        *self.last.lock().unwrap() = Some(Still { full, preview: small, sent: Instant::now() });
    }

    /// Send interleaved stereo at `rate`, its first sample heard at `at`.
    pub fn sound(&mut self, rate: u32, stereo: &[f32], at: Instant) {
        if stereo.len() < 2 || !self.wanted(|w| w.audio.load(Ordering::Relaxed)) {
            return;
        }
        let ticks = self.ticks(at);
        self.send(Arc::new(wire::audio_frame(ticks, rate, stereo)), |c| c.audio.load(Ordering::Relaxed));
    }
}

fn register(name: &str, port: u16) -> Result<(mdns_sd::ServiceDaemon, String)> {
    let daemon = mdns_sd::ServiceDaemon::new()?;
    let host = format!("{}.local.", crate::host().to_lowercase());
    let info = mdns_sd::ServiceInfo::new(SERVICE, &crate::source_name(name), &host, "", port, None::<HashMap<String, String>>)?.enable_addr_auto();
    let full = info.get_fullname().to_string();
    daemon.register(info)?;
    Ok((daemon, full))
}

/// A connection read with a time limit: reads fail once `until` has passed.
struct Within<'a> {
    stream: &'a TcpStream,
    until: Instant,
}

impl Read for Within<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(left))?;
        let mut stream = self.stream;
        stream.read(buf)
    }
}

/// Read a receiver's commands until it goes, sends something that is not
/// OMT, or runs out of time: `subscribe_within` to ask for something, and
/// `frame_within` for each frame once it has begun. A receiver that has
/// asked for something may then say nothing for as long as it likes.
fn receive(stream: &TcpStream, wants: &Wants, limits: Limits) {
    let joined = Instant::now();
    loop {
        // Wait for a frame to begin, looking up now and then.
        if stream.set_read_timeout(Some(IDLE_POLL.min(limits.subscribe_within))).is_err() {
            return;
        }
        match stream.peek(&mut [0u8; 1]) {
            Ok(0) => return,
            Ok(_) => {}
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {
                if !wants.anything() && joined.elapsed() >= limits.subscribe_within {
                    log::debug!("OMT: a connection asked for nothing; closed");
                    return;
                }
                continue;
            }
            Err(_) => return,
        }
        let mut until = Instant::now() + limits.frame_within;
        if !wants.anything() {
            until = until.min(joined + limits.subscribe_within);
        }
        let Some(f) = wire::read_frame(&mut Within { stream, until }) else { return };
        if f.kind == METADATA {
            command(wants, &f.data);
        }
    }
}

/// The addresses on this computer that reach a listener bound to `bound`,
/// most likely first. A listener on every address of a family is reached
/// through that family's loopback. One on every IPv6 address may or may
/// not take IPv4 too (Windows: not unless asked), so IPv4 is only the
/// second try for it.
fn ways_in(bound: SocketAddr) -> Vec<SocketAddr> {
    let port = bound.port();
    match bound.ip() {
        IpAddr::V6(ip) if ip.is_unspecified() => vec![(Ipv6Addr::LOCALHOST, port).into(), (Ipv4Addr::LOCALHOST, port).into()],
        IpAddr::V4(ip) if ip.is_unspecified() => vec![(Ipv4Addr::LOCALHOST, port).into()],
        _ => vec![bound],
    }
}

/// Connect to the listener bound to `bound`, so its thread comes out of
/// `accept`. False if no connection could be made.
fn wake(bound: SocketAddr) -> bool {
    ways_in(bound).iter().any(|a| TcpStream::connect_timeout(a, Duration::from_millis(200)).is_ok())
}

/// Start a connection's reader and writer.
fn connect(stream: TcpStream, list: &Arc<Mutex<Vec<Connection>>>, limits: Limits) -> Option<Connection> {
    let _ = stream.set_nodelay(true);
    let wants = Arc::new(Wants::default());
    let closed = Arc::new(AtomicBool::new(false));
    // A few frames: a receiver that falls further behind loses pictures.
    let (tx, rx) = sync_channel::<Arc<Vec<u8>>>(4);
    let mut writer = stream.try_clone().ok()?;
    // Without this a receiver that stops reading holds the writer in one
    // write for ever, even after the sender has gone.
    let _ = writer.set_write_timeout(Some(limits.write_within));
    let done = closed.clone();
    std::thread::Builder::new()
        .name("omt-send".into())
        .spawn(move || {
            while let Ok(frame) = rx.recv() {
                if writer.write_all(&frame).is_err() {
                    break;
                }
            }
            done.store(true, Ordering::Relaxed);
            let _ = writer.shutdown(std::net::Shutdown::Both);
        })
        .ok()?;
    let (w, done, list) = (wants.clone(), closed.clone(), Arc::downgrade(list));
    std::thread::Builder::new()
        .name("omt-receive".into())
        .spawn(move || {
            let reader = stream;
            receive(&reader, &w, limits);
            done.store(true, Ordering::Relaxed);
            // The receiver has gone: let go of its queue now, not at the
            // next picture or connection, so its writer ends (and the
            // socket closes) even when nothing else is happening.
            let _ = reader.shutdown(std::net::Shutdown::Both);
            if let Some(list) = list.upgrade() {
                let gone: Vec<Connection> = {
                    let mut list = list.lock().unwrap_or_else(|e| e.into_inner());
                    let (gone, kept) = std::mem::take(&mut *list).into_iter().partition(|c| Arc::ptr_eq(&c.closed, &done));
                    *list = kept;
                    gone
                };
                drop(gone);
            }
        })
        .ok()?;
    Some(Connection { wants, tx, closed })
}

/// Act on a receiver's command (exact strings; any trailing NUL dropped).
fn command(wants: &Wants, data: &[u8]) {
    let text = String::from_utf8_lossy(data);
    match text.trim_end_matches('\0') {
        wire::SUBSCRIBE_VIDEO => wants.video.store(true, Ordering::Relaxed),
        wire::SUBSCRIBE_AUDIO => wants.audio.store(true, Ordering::Relaxed),
        wire::SUBSCRIBE_METADATA => wants.metadata.store(true, Ordering::Relaxed),
        wire::PREVIEW_ON => wants.preview.store(true, Ordering::Relaxed),
        wire::PREVIEW_OFF => wants.preview.store(false, Ordering::Relaxed),
        // Tally and quality suggestions are not acted on.
        _ => {}
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        if let Some((daemon, name)) = self.mdns.take() {
            let _ = daemon.unregister(&name).map(|rx| rx.recv_timeout(Duration::from_secs(1)));
            let _ = daemon.shutdown();
        }
        self.stop.store(true, Ordering::Relaxed);
        // Wake the accept thread so it sees the stop. It is joined only if
        // it was woken: one that could not be reached is left to end at
        // the next connection (or with the process) and holds up nothing.
        let woken = wake(self.bound);
        if let Some(t) = self.accept.take() {
            if woken {
                let _ = t.join();
            } else {
                log::warn!("OMT: the listener on port {} could not be reached to stop it; left behind", self.port);
            }
        }
        if let Some(t) = self.repeat.take() {
            let _ = t.join();
        }
        // Closing the queues ends each connection's writer.
        self.connections.lock().unwrap().clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn next_frame(sender: &mut Sender, rx: &mut TcpStream, bgra: &[u8]) -> wire::Frame {
        rx.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            sender.picture(Image::opaque(64, 32, bgra), 29.97, Instant::now());
            let mut first = [0u8; 1];
            if rx.peek(&mut first).is_ok_and(|n| n > 0) {
                rx.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                return wire::read_frame(rx).unwrap();
            }
            assert!(Instant::now() < deadline, "no frame arrived");
        }
    }

    #[test]
    fn a_receiver_gets_what_it_subscribes_to() {
        let mut sender = Sender::start("Test", 46530..=46630, false).unwrap();
        let mut video = TcpStream::connect(("127.0.0.1", sender.port())).unwrap();
        let mut audio = TcpStream::connect(("127.0.0.1", sender.port())).unwrap();
        let bgra = [10u8, 80, 160, 255].repeat(64 * 32);
        // Nothing until asked.
        sender.picture(Image::opaque(64, 32, &bgra), 30.0, Instant::now());
        video.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        assert!(video.read(&mut [0u8; 1]).is_err(), "nothing sent before a subscribe");

        video.write_all(&wire::command(wire::SUBSCRIBE_METADATA)).unwrap();
        video.write_all(&wire::command(wire::SUBSCRIBE_VIDEO)).unwrap();
        audio.write_all(&wire::command(&format!("{}\0", wire::SUBSCRIBE_AUDIO))).unwrap();
        let f = next_frame(&mut sender, &mut video, &bgra);
        let v = wire::parse_video(&f).unwrap();
        assert_eq!((v.width, v.height, v.rate, v.flags, v.color_space), (64, 32, (30000, 1001), 0, 709));
        assert!(vmx::decode(v.vmx, 64, 32).is_some());

        // Sound on the audio connection only.
        sender.sound(48000, &[0.25, -0.5], Instant::now());
        audio.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let (rate, stereo) = wire::parse_audio(&wire::read_frame(&mut audio).unwrap()).unwrap();
        assert_eq!((rate, stereo), (48000, vec![0.25, -0.5]));

        // A preview receiver gets the DC part, flagged.
        video.write_all(&wire::command(wire::PREVIEW_ON)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let f = next_frame(&mut sender, &mut video, &bgra);
            let v = wire::parse_video(&f).unwrap();
            if v.flags & PREVIEW_FLAG != 0 {
                assert!(v.vmx.len() < 300, "just the DC streams");
                break;
            }
            assert!(Instant::now() < deadline);
        }
    }

    #[test]
    fn receivers_that_leave_are_let_go() {
        let sender = Sender::start("Test", 46640..=46700, false).unwrap();
        for i in 0..20 {
            let mut rx = TcpStream::connect(("127.0.0.1", sender.port())).unwrap();
            if i % 2 == 0 {
                rx.write_all(&wire::command(wire::SUBSCRIBE_VIDEO)).unwrap();
            }
        }
        // No picture is sent and no one else connects: the sender must
        // notice by itself, so each one's queue and writer thread end.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !sender.connections.lock().unwrap().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(sender.connections.lock().unwrap().len(), 0, "connections kept");
    }

    #[test]
    fn a_picture_that_stays_up_is_sent_again_and_to_a_receiver_that_joins_late() {
        let mut sender = Sender::start("Test", 46770..=46830, false).unwrap();
        let mut first = TcpStream::connect(("127.0.0.1", sender.port())).unwrap();
        first.write_all(&wire::command(wire::SUBSCRIBE_VIDEO)).unwrap();
        let bgra = [10u8, 80, 160, 255].repeat(64 * 32);
        let sent = next_frame(&mut sender, &mut first, &bgra);
        // Whatever else `next_frame` sent while it waited.
        first.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
        let mut sent = sent;
        while let Some(f) = wire::read_frame(&mut first) {
            sent = f;
        }

        // Nothing more is handed over. A second receiver joins.
        let mut late = TcpStream::connect(("127.0.0.1", sender.port())).unwrap();
        late.write_all(&wire::command(wire::SUBSCRIBE_VIDEO)).unwrap();
        for rx in [&mut first, &mut late] {
            rx.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let again = wire::read_frame(rx).expect("the still, again");
            assert_eq!(again.kind, wire::VIDEO);
            assert_eq!(again.data, sent.data, "the same picture");
            assert!(again.ticks > sent.ticks, "at the time it was sent again");
        }
        // And again, for as long as it stays up.
        let third = wire::read_frame(&mut first).expect("the still, a third time");
        assert_eq!(third.data, sent.data);
    }

    const QUICK: Limits = Limits { connections: 4, subscribe_within: Duration::from_millis(300), frame_within: Duration::from_millis(300), write_within: Duration::from_millis(300) };

    fn open_connections(sender: &Sender) -> usize {
        sender.connections.lock().unwrap().iter().filter(|c| !c.closed.load(Ordering::Relaxed)).count()
    }

    fn wait_for(what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Whether the sender closed `rx` within `within`: the end of the
    /// stream or a reset, not just silence.
    fn closed_within(rx: &mut TcpStream, within: Duration) -> bool {
        rx.set_read_timeout(Some(within)).unwrap();
        match rx.read(&mut [0u8; 1]) {
            Ok(0) => true,
            Ok(_) => false,
            Err(e) => !matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
        }
    }

    #[test]
    fn connections_past_the_limit_are_refused() {
        let sender = Sender::start_with("Test", 46840..=46859, false, QUICK).unwrap();
        let mut kept: Vec<TcpStream> = (0..QUICK.connections)
            .map(|_| {
                let mut rx = TcpStream::connect(("127.0.0.1", sender.port())).unwrap();
                rx.write_all(&wire::command(wire::SUBSCRIBE_AUDIO)).unwrap();
                rx
            })
            .collect();
        wait_for("the first four are taken", || open_connections(&sender) == QUICK.connections);
        for _ in 0..3 {
            let mut extra = TcpStream::connect(("127.0.0.1", sender.port())).unwrap();
            let _ = extra.write_all(&wire::command(wire::SUBSCRIBE_AUDIO));
            assert!(closed_within(&mut extra, Duration::from_secs(5)), "one past the limit was kept");
        }
        assert_eq!(open_connections(&sender), QUICK.connections);
        // Those inside the limit were not touched.
        assert!(!closed_within(&mut kept[0], Duration::from_millis(100)));
        // When one leaves there is room again.
        drop(kept.pop());
        wait_for("the one that left is let go", || open_connections(&sender) == QUICK.connections - 1);
        let mut next = TcpStream::connect(("127.0.0.1", sender.port())).unwrap();
        next.write_all(&wire::command(wire::SUBSCRIBE_AUDIO)).unwrap();
        wait_for("room for another", || open_connections(&sender) == QUICK.connections);
        assert!(!closed_within(&mut next, Duration::from_millis(100)));
    }

    #[test]
    fn a_connection_that_asks_for_nothing_is_closed_and_a_quiet_receiver_is_not() {
        let sender = Sender::start_with("Test", 46860..=46879, false, QUICK).unwrap();
        let mut silent = TcpStream::connect(("127.0.0.1", sender.port())).unwrap();
        // A receiver whose source has no sound: it subscribes and then
        // neither side has anything to say.
        let mut quiet = TcpStream::connect(("127.0.0.1", sender.port())).unwrap();
        quiet.write_all(&wire::command(wire::SUBSCRIBE_AUDIO)).unwrap();
        // Something that is not a subscription does not count as asking.
        let mut chatty = TcpStream::connect(("127.0.0.1", sender.port())).unwrap();
        chatty.write_all(&wire::command(wire::PREVIEW_OFF)).unwrap();
        let begun = Instant::now();
        assert!(closed_within(&mut silent, Duration::from_secs(5)), "a silent connection was kept");
        assert!(begun.elapsed() >= QUICK.subscribe_within - Duration::from_millis(50), "closed before its time was up");
        assert!(closed_within(&mut chatty, Duration::from_secs(5)), "a connection that never subscribed was kept");
        // Several times the limit later the receiver is still connected.
        assert!(!closed_within(&mut quiet, QUICK.subscribe_within * 4), "a subscribed receiver was closed for saying nothing");
        wait_for("only the receiver is left", || sender.connections.lock().unwrap().len() == 1);
    }

    #[test]
    fn a_frame_that_stops_half_way_closes_its_connection() {
        let sender = Sender::start_with("Test", 46880..=46899, false, QUICK).unwrap();
        let mut rx = TcpStream::connect(("127.0.0.1", sender.port())).unwrap();
        rx.write_all(&wire::command(wire::SUBSCRIBE_AUDIO)).unwrap();
        wait_for("it is taken", || open_connections(&sender) == 1);
        // A header that promises the largest frame there is, and no more.
        let mut header = Vec::new();
        wire::header(&mut header, METADATA, 0, wire::MAX_DATA);
        rx.write_all(&header).unwrap();
        assert!(closed_within(&mut rx, Duration::from_secs(5)), "kept waiting for the rest of a frame");
        wait_for("it is let go", || sender.connections.lock().unwrap().is_empty());
    }

    #[test]
    fn a_receiver_that_stops_reading_is_cut_off() {
        let mut sender = Sender::start_with("Test", 46900..=46919, false, QUICK).unwrap();
        let mut rx = TcpStream::connect(("127.0.0.1", sender.port())).unwrap();
        rx.write_all(&wire::command(wire::SUBSCRIBE_VIDEO)).unwrap();
        wait_for("it is taken", || sender.wanted(whole));
        // Noise, so frames are large and the socket's buffers fill.
        let mut seed = 1u32;
        let bgra: Vec<u8> = (0..640 * 360 * 4)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed >> 24) as u8
            })
            .collect();
        let deadline = Instant::now() + Duration::from_secs(20);
        while !sender.connections.lock().unwrap().is_empty() {
            sender.picture(Image::opaque(640, 360, &bgra), 30.0, Instant::now());
            assert!(Instant::now() < deadline, "a receiver that reads nothing was kept");
        }
        drop(rx);
    }

    /// Start a sender on `listener` and drop it, on another thread so a
    /// drop that hangs fails the test instead of the whole run.
    fn stops(listener: TcpListener) -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(Sender::on(listener, "Test", false, QUICK).unwrap());
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(5)).is_ok()
    }

    #[test]
    fn a_port_is_one_senders_for_ipv4_and_ipv6_alike() {
        let free = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap().local_addr().unwrap().port();
        let first = listen(free).unwrap();
        assert!(listen(free).is_err(), "a second listener took a port in use");
        assert!(TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, free).into(), Duration::from_secs(2)).is_ok(), "IPv4 did not reach the listener");
        drop(first);
    }

    #[test]
    fn a_sender_stops_whichever_family_it_listens_on() {
        // IPv4 only.
        assert!(stops(TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap()), "an IPv4 listener never stopped");
        assert!(stops(TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap()), "a listener on every IPv4 address never stopped");
        // IPv6 only, as a listener on every IPv6 address is on Windows:
        // 127.0.0.1 does not reach it. Not every machine has IPv6.
        match TcpListener::bind((Ipv6Addr::LOCALHOST, 0)) {
            Ok(listener) => {
                let port = listener.local_addr().unwrap().port();
                assert!(TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_millis(200)).is_err(), "IPv4 reached an IPv6 listener");
                assert!(stops(listener), "an IPv6 listener never stopped");
            }
            Err(e) => eprintln!("no IPv6 here ({e}); the IPv6 half was not run"),
        }
        if let Ok(listener) = TcpListener::bind((Ipv6Addr::UNSPECIFIED, 0)) {
            assert!(stops(listener), "a listener on every IPv6 address never stopped");
        }
    }

    #[test]
    fn a_listener_is_woken_through_its_own_family() {
        assert_eq!(ways_in("[::]:6400".parse().unwrap()), ["[::1]:6400".parse::<SocketAddr>().unwrap(), "127.0.0.1:6400".parse().unwrap()]);
        assert_eq!(ways_in("0.0.0.0:6400".parse().unwrap()), ["127.0.0.1:6400".parse::<SocketAddr>().unwrap()]);
        assert_eq!(ways_in("[::1]:6400".parse().unwrap()), ["[::1]:6400".parse::<SocketAddr>().unwrap()]);
        assert_eq!(ways_in("192.168.1.9:6400".parse().unwrap()), ["192.168.1.9:6400".parse::<SocketAddr>().unwrap()]);
    }

    #[test]
    fn a_sender_whose_listener_cannot_be_reached_still_stops() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut sender = Sender::on(listener, "Test", false, QUICK).unwrap();
        // As if the wake-up had nowhere to go: a port nothing listens on.
        let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap();
        let real = std::mem::replace(&mut sender.bound, free);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(sender);
            let _ = tx.send(());
        });
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok(), "waited for a thread it could not wake");
        // The thread left behind ends at the next connection.
        let _ = TcpStream::connect(real);
    }
}
