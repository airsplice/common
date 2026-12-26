//! DMX512 on the network as bytes: Art-Net's ArtDmx packets and sACN's
//! (ANSI E1.31) data packets, built and read. Only what a receiver needs is
//! read; every other packet (polls, sync, discovery, other start codes) is
//! ignored. No sockets here: the tools bring their own.

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Art-Net's UDP port. Fixed by the protocol: desks always send to it.
pub const ARTNET_PORT: u16 = 6454;
/// sACN's UDP port, also fixed.
pub const SACN_PORT: u16 = 5568;

/// One universe's levels from a packet.
#[derive(Debug, PartialEq)]
pub struct Universe<'a> {
    /// In the protocol's own numbering: Art-Net's 15-bit port-address
    /// (from 0), or sACN's universe (from 1).
    pub number: u16,
    /// Slot 1 first. Packets may carry fewer than 512 slots; the rest are
    /// read as 0.
    pub slots: &'a [u8],
    /// sACN's source id and priority, for choosing between sources;
    /// `None` for Art-Net.
    pub source: Option<([u8; 16], u8)>,
    /// The packet's sequence number, which counts up and wraps at 255.
    pub sequence: u8,
}

/// An ArtDmx packet: 512 levels for a 15-bit port-address.
pub fn artnet(universe: u16, sequence: u8, slots: &[u8; 512]) -> Vec<u8> {
    let mut p = b"Art-Net\0".to_vec();
    // OpDmx (low byte first), protocol version 14, sequence, physical port.
    p.extend([0x00, 0x50, 0, 14, sequence, 0]);
    // The port-address: SubUni, then Net.
    p.extend([(universe & 0xff) as u8, (universe >> 8) as u8 & 0x7f]);
    p.extend(512u16.to_be_bytes());
    p.extend(slots);
    p
}

/// Who an sACN packet says it is from.
pub struct SacnSource<'a> {
    /// The sender's component id.
    pub cid: [u8; 16],
    /// The source name, up to 63 bytes.
    pub name: &'a str,
    /// 0 to 200; 100 is the default.
    pub priority: u8,
}

/// An E1.31 data packet. `terminated` tells receivers this source has
/// stopped, so they let go of it at once rather than after a timeout.
pub fn sacn(source: &SacnSource, universe: u16, sequence: u8, slots: &[u8; 512], terminated: bool) -> Vec<u8> {
    let mut p = Vec::with_capacity(638);
    // Root layer.
    p.extend([0x00, 0x10, 0x00, 0x00]);
    p.extend(ACN_ID);
    p.extend([0, 0]); // flags and length, filled in below
    p.extend(4u32.to_be_bytes());
    p.extend(source.cid);
    // Framing layer.
    p.extend([0, 0]);
    p.extend(2u32.to_be_bytes());
    let mut name = [0u8; 64];
    let n = source.name.len().min(63);
    name[..n].copy_from_slice(&source.name.as_bytes()[..n]);
    p.extend(name);
    p.push(source.priority);
    p.extend([0, 0]); // synchronization address: none
    p.push(sequence);
    p.push(if terminated { 0x40 } else { 0 });
    p.extend(universe.to_be_bytes());
    // DMP layer: set property, levels from address 0.
    p.extend([0, 0]);
    p.extend([0x02, 0xa1, 0, 0, 0, 1]);
    p.extend(513u16.to_be_bytes());
    p.push(0); // start code
    p.extend(slots);
    // Each layer's flags (0x7) and length, from its own start.
    let len = p.len();
    for at in [16, 38, 115] {
        p[at..at + 2].copy_from_slice(&(0x7000 | (len - at) as u16).to_be_bytes());
    }
    p
}

/// The levels in an Art-Net ArtDmx packet; `None` for anything else.
pub fn parse_artnet(packet: &[u8]) -> Option<Universe<'_>> {
    if packet.len() < 18 || &packet[..8] != b"Art-Net\0" {
        return None;
    }
    // OpDmx, sent low byte first.
    if u16::from_le_bytes([packet[8], packet[9]]) != 0x5000 {
        return None;
    }
    // The port-address: Net (7 bits) then SubUni (sub-net and universe).
    let number = u16::from_be_bytes([packet[15] & 0x7f, packet[14]]);
    let length = u16::from_be_bytes([packet[16], packet[17]]) as usize;
    let slots = packet.get(18..18 + length.min(512))?;
    Some(Universe { number, slots, source: None, sequence: packet[12] })
}

/// sACN's root layer packet identifier.
const ACN_ID: &[u8; 12] = b"ASC-E1.17\0\0\0";

/// The levels in an sACN data packet; `None` for anything else, and for
/// preview data (meant for visualisers, not the stage) and a source's
/// stream-terminated notice.
pub fn parse_sacn(packet: &[u8]) -> Option<Universe<'_>> {
    if packet.len() < 126 || packet[0..2] != [0x00, 0x10] || &packet[4..16] != ACN_ID {
        return None;
    }
    // Root vector: E1.31 data. Framing vector: a data packet (not sync or
    // discovery). DMP vector: set property.
    if packet[18..22] != [0, 0, 0, 4] || packet[40..44] != [0, 0, 0, 2] || packet[117] != 0x02 {
        return None;
    }
    let options = packet[112];
    if options & 0xc0 != 0 {
        return None;
    }
    // A start code other than 0 is not levels (text, test packets, RDM).
    if packet[125] != 0 {
        return None;
    }
    let number = u16::from_be_bytes([packet[113], packet[114]]);
    // The count includes the start code.
    let count = u16::from_be_bytes([packet[123], packet[124]]) as usize;
    let slots = packet.get(126..126 + count.saturating_sub(1).min(512))?;
    let mut cid = [0; 16];
    cid.copy_from_slice(&packet[22..38]);
    Some(Universe { number, slots, source: Some((cid, packet[108])), sequence: packet[111] })
}

/// How long an sACN source is heard after its last packet (the standard's
/// network data loss timeout).
const SOURCE_TIMEOUT: Duration = Duration::from_millis(2500);

/// Picks which sACN sources to follow, as the standard asks: the highest
/// priority one heard lately. A backup desk at a lower priority takes over
/// when the main one goes quiet. Sources at the same priority are not
/// merged; the latest packet wins.
#[derive(Default)]
pub struct Sources {
    heard: HashMap<[u8; 16], (u8, Instant)>,
}

impl Sources {
    /// Whether to follow a packet from `cid` at `priority`, received `now`.
    pub fn follow(&mut self, cid: [u8; 16], priority: u8, now: Instant) -> bool {
        self.heard.retain(|_, (_, at)| now.duration_since(*at) < SOURCE_TIMEOUT);
        self.heard.insert(cid, (priority, now));
        self.heard.values().all(|(p, _)| *p <= priority)
    }
}

/// The sACN multicast group for `universe`: 239.255.hi.lo.
pub fn sacn_group(universe: u16) -> std::net::Ipv4Addr {
    let [hi, lo] = universe.to_be_bytes();
    std::net::Ipv4Addr::new(239, 255, hi, lo)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A packet as a sender might lay it out, with as many slots as given.
    fn raw_artnet(port_address: u16, slots: &[u8]) -> Vec<u8> {
        let mut p = b"Art-Net\0".to_vec();
        p.extend([0x00, 0x50, 0, 14, 0, 0]);
        p.extend([(port_address & 0xff) as u8, (port_address >> 8) as u8]);
        p.extend((slots.len() as u16).to_be_bytes());
        p.extend(slots);
        p
    }

    fn raw_sacn(universe: u16, cid: u8, priority: u8, options: u8, slots: &[u8]) -> Vec<u8> {
        let mut p = vec![0x00, 0x10, 0x00, 0x00];
        p.extend(ACN_ID);
        p.extend([0x72, 0x00, 0, 0, 0, 4]);
        p.extend([cid; 16]);
        p.extend([0x72, 0x00, 0, 0, 0, 2]);
        p.extend([0u8; 64]);
        p.extend([priority, 0, 0, 0, options]);
        p.extend(universe.to_be_bytes());
        p.extend([0x72, 0x00, 0x02, 0xa1, 0, 0, 0, 1]);
        p.extend((slots.len() as u16 + 1).to_be_bytes());
        p.push(0);
        p.extend(slots);
        p
    }

    const LIGHTING: SacnSource = SacnSource { cid: *b"airsplice-light!", name: "Airsplice Lighting", priority: 100 };

    fn levels() -> [u8; 512] {
        let mut slots = [0u8; 512];
        slots[..3].copy_from_slice(&[1, 2, 3]);
        slots[511] = 9;
        slots
    }

    #[test]
    fn artnet_and_sacn_packets_are_laid_out_to_spec() {
        let slots = levels();
        let a = artnet(0x0123, 7, &slots);
        assert_eq!(a.len(), 530);
        assert_eq!(&a[..12], b"Art-Net\0\x00\x50\x00\x0e");
        assert_eq!((a[12], a[14], a[15], &a[16..18], &a[18..21]), (7, 0x23, 0x01, &[2, 0][..], &[1, 2, 3][..]));
        let s = sacn(&LIGHTING, 7, 9, &slots, false);
        assert_eq!(s.len(), 638);
        // The lengths the standard asks for, from each layer's start.
        assert_eq!((&s[16..18], &s[38..40], &s[115..117]), (&[0x72, 0x6e][..], &[0x72, 0x58][..], &[0x72, 0x0b][..]));
        assert_eq!((s[108], s[111], s[112], &s[113..115], s[125], &s[126..129]), (100, 9, 0, &[0, 7][..], 0, &[1, 2, 3][..]));
        assert_eq!((&s[22..38], &s[44..62]), (&b"airsplice-light!"[..], &b"Airsplice Lighting"[..]));
        assert_eq!(sacn(&LIGHTING, 7, 9, &slots, true)[112], 0x40, "stream terminated");
    }

    #[test]
    fn what_artnet_builds_is_read_back() {
        let slots = levels();
        for (universe, sequence) in [(0, 0), (1, 1), (0x0123, 7), (0x7fff, 255)] {
            let packet = artnet(universe, sequence, &slots);
            let u = parse_artnet(&packet).unwrap();
            assert_eq!((u.number, u.sequence, u.slots, u.source), (universe, sequence, &slots[..], None));
        }
        // The port-address is 15 bits.
        assert_eq!(parse_artnet(&artnet(0xffff, 0, &slots)).unwrap().number, 0x7fff);
    }

    #[test]
    fn what_sacn_builds_is_read_back() {
        let slots = levels();
        for (universe, sequence, priority) in [(1, 0, 0), (2, 1, 100), (0x0102, 255, 200), (63999, 7, 50)] {
            let source = SacnSource { cid: [priority; 16], name: "Test", priority };
            let packet = sacn(&source, universe, sequence, &slots, false);
            let u = parse_sacn(&packet).unwrap();
            assert_eq!((u.number, u.sequence, u.slots, u.source), (universe, sequence, &slots[..], Some(([priority; 16], priority))));
        }
        let packet = sacn(&LIGHTING, 1, 4, &slots, false);
        assert_eq!(parse_sacn(&packet).unwrap().source, Some((LIGHTING.cid, 100)));
        assert_eq!(parse_sacn(&sacn(&LIGHTING, 1, 4, &slots, true)), None, "terminated");
    }

    #[test]
    fn a_long_name_is_cut_to_leave_its_terminator() {
        let source = SacnSource { cid: [0; 16], name: &"n".repeat(100), priority: 100 };
        let p = sacn(&source, 1, 0, &[0; 512], false);
        assert_eq!((&p[44..107], p[107]), (&[b'n'; 63][..], 0));
        assert_eq!(parse_sacn(&p).unwrap().number, 1);
    }

    #[test]
    fn short_and_oversized_packets_are_read_as_far_as_they_go() {
        assert_eq!(parse_artnet(&raw_artnet(1, &[])).unwrap().slots, &[] as &[u8]);
        assert_eq!(parse_sacn(&raw_sacn(1, 1, 100, 0, &[])).unwrap().slots, &[] as &[u8]);
        // Art-Net's length field may claim more than 512 slots.
        let big = raw_artnet(1, &[5; 600]);
        assert_eq!(parse_artnet(&big).unwrap().slots.len(), 512);
        assert_eq!(parse_sacn(&raw_sacn(1, 1, 100, 0, &[5; 600])).unwrap().slots.len(), 512);
    }

    #[test]
    fn artnet_levels_and_their_port_address() {
        let packet = raw_artnet(0x0123, &[10, 20, 30, 40]);
        let u = parse_artnet(&packet).unwrap();
        assert_eq!((u.number, u.slots), (0x0123, &[10, 20, 30, 40][..]));
        assert_eq!(u.source, None);
        // Not ArtDmx (an ArtPoll), not Art-Net, cut short.
        let mut poll = packet.clone();
        poll[9] = 0x20;
        assert_eq!(parse_artnet(&poll), None);
        assert_eq!(parse_artnet(b"hello"), None);
        assert_eq!(parse_artnet(&packet[..20]), None);
    }

    #[test]
    fn sacn_levels_and_what_is_not_levels() {
        let packet = raw_sacn(7, 1, 100, 0, &[1, 2, 3]);
        let u = parse_sacn(&packet).unwrap();
        assert_eq!((u.number, u.slots, u.source), (7, &[1, 2, 3][..], Some(([1; 16], 100))));
        assert_eq!(parse_sacn(&raw_sacn(7, 1, 100, 0x80, &[1])), None, "preview data");
        assert_eq!(parse_sacn(&raw_sacn(7, 1, 100, 0x40, &[1])), None, "stream terminated");
        let mut text = packet.clone();
        text[125] = 0x17;
        assert_eq!(parse_sacn(&text), None, "another start code");
        assert_eq!(parse_sacn(&packet[..127]), None, "cut short");
    }

    #[test]
    fn the_highest_priority_sacn_source_is_followed_until_it_goes_quiet() {
        let mut sources = Sources::default();
        let t = Instant::now();
        assert!(sources.follow([1; 16], 100, t), "main desk");
        assert!(!sources.follow([2; 16], 50, t), "backup, lower");
        assert!(sources.follow([1; 16], 100, t + Duration::from_secs(1)));
        // The main desk stops sending.
        assert!(sources.follow([2; 16], 50, t + Duration::from_secs(4)), "backup takes over");
        assert!(sources.follow([1; 16], 100, t + Duration::from_secs(5)), "main is back");
        assert!(!sources.follow([2; 16], 50, t + Duration::from_secs(5)));
    }

    #[test]
    fn the_sacn_group_is_the_universe_in_the_last_two_bytes() {
        assert_eq!(sacn_group(1), std::net::Ipv4Addr::new(239, 255, 0, 1));
        assert_eq!(sacn_group(0x0203), std::net::Ipv4Addr::new(239, 255, 2, 3));
    }
}
