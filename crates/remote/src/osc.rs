//! OSC packets: written as Lighting sends them, read as every tool hears
//! them. Messages and their arguments are `rosc`'s types, so a tool maps
//! an address and its arguments to its own commands.
//!
//! [`messages`] reads a packet as the tools always have, whichever of them
//! it came from:
//!
//! - Bundles are opened, bundles in them too (8 deep at most), and their
//!   messages come out in order. Time tags are not waited for.
//! - An element of a bundle that cannot be read is skipped, and the rest
//!   still run. One that runs past the end of the packet ends it.
//! - A message with an address and no type tags, as old senders write
//!   them, has no arguments.
//! - Symbols (`S`) are read as strings.
//! - Anything else that is not OSC, or is cut short, is no message.

pub use rosc::{OscBundle, OscMessage, OscPacket, OscTime, OscType};

/// How deep bundles in bundles are opened.
const MAX_DEPTH: u8 = 8;

/// A packet's bytes.
pub fn encode(packet: &OscPacket) -> Vec<u8> {
    let mut out = Vec::new();
    let Ok(_) = rosc::encoder::encode_into(packet, &mut out);
    out
}

/// One message's bytes: the address, the type tags and the arguments.
pub fn message(address: &str, args: &[OscType]) -> Vec<u8> {
    encode(&OscPacket::Message(OscMessage { addr: address.into(), args: args.to_vec() }))
}

/// The messages in a packet, in order, bundles opened; none if it is not
/// OSC.
pub fn messages(packet: &[u8]) -> Vec<OscMessage> {
    let mut out = Vec::new();
    collect(packet, 0, &mut out);
    out
}

fn collect(bytes: &[u8], depth: u8, out: &mut Vec<OscMessage>) {
    let Some(rest) = bytes.strip_prefix(b"#bundle\0") else {
        out.extend(one(bytes));
        return;
    };
    // Bundles in bundles, but not without end.
    if depth >= MAX_DEPTH {
        return;
    }
    // Past the time tag.
    let Some(mut rest) = rest.get(8..) else { return };
    while let Some((size, after)) = rest.split_first_chunk::<4>() {
        let size = u32::from_be_bytes(*size) as usize;
        let Some(element) = after.get(..size) else { return };
        collect(element, depth + 1, out);
        rest = &after[size..];
    }
}

/// A packet that is one message.
fn one(bytes: &[u8]) -> Option<OscMessage> {
    let symbols;
    let bytes = match symbols_as_strings(bytes) {
        Some(b) => {
            symbols = b;
            &symbols[..]
        }
        None => bytes,
    };
    match rosc::decoder::decode_udp(bytes) {
        Ok((_, OscPacket::Message(m))) => Some(m),
        Ok((_, OscPacket::Bundle(_))) => None,
        Err(_) => address_alone(bytes),
    }
}

/// A string padded to four bytes, and what follows it.
fn string(bytes: &[u8]) -> Option<(&str, &[u8])> {
    let end = bytes.iter().position(|b| *b == 0)?;
    let text = std::str::from_utf8(&bytes[..end]).ok()?;
    Some((text, bytes.get((end + 4) & !3..)?))
}

/// A message that is an address and nothing more: old senders leave the
/// type tags out when there are no arguments.
fn address_alone(bytes: &[u8]) -> Option<OscMessage> {
    let (address, rest) = string(bytes)?;
    (address.starts_with('/') && rest.is_empty()).then(|| OscMessage { addr: address.into(), args: Vec::new() })
}

/// The message with its symbol tags (`S`) made string tags (`s`), which
/// are written the same; `None` when it has none.
fn symbols_as_strings(bytes: &[u8]) -> Option<Vec<u8>> {
    let (_, rest) = string(bytes)?;
    let at = bytes.len() - rest.len();
    let tags = rest.get(..rest.iter().position(|b| *b == 0)?)?;
    if !tags.starts_with(b",") || !tags.contains(&b'S') {
        return None;
    }
    let mut out = bytes.to_vec();
    for b in &mut out[at..at + tags.len()] {
        if *b == b'S' {
            *b = b's';
        }
    }
    Some(out)
}

/// A number from any numeric argument: an int, a long, a float, a double,
/// or a bool as 0 or 1.
pub fn number(arg: Option<&OscType>) -> Option<f64> {
    match arg? {
        OscType::Int(v) => Some(*v as f64),
        OscType::Long(v) => Some(*v as f64),
        OscType::Float(v) => Some(*v as f64),
        OscType::Double(v) => Some(*v),
        OscType::Bool(v) => Some(*v as u8 as f64),
        _ => None,
    }
}

/// A trigger: no arguments, or a button's press (anything but 0).
/// Buttons on control surfaces send 1 when pressed and 0 when released, so
/// a lone 0 (or false) is not a press.
pub fn pressed(args: &[OscType]) -> bool {
    args.is_empty() || number(args.first()).is_some_and(|v| v != 0.0)
}

/// OSC written as text, such as a lighting cue's: `/address arg arg`,
/// several separated by `;`. Whole numbers are sent as ints, other numbers
/// as floats, the rest as strings (in double quotes when they hold
/// spaces).
pub fn parse_text(text: &str) -> Result<Vec<(String, Vec<OscType>)>, String> {
    let mut out = Vec::new();
    for part in text.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let mut words = Vec::new();
        let mut chars = part.chars().peekable();
        while let Some(&c) = chars.peek() {
            if c.is_whitespace() {
                chars.next();
            } else if c == '"' {
                chars.next();
                let word: String = chars.by_ref().take_while(|c| *c != '"').collect();
                words.push((word, true));
            } else {
                let mut word = String::new();
                while let Some(&c) = chars.peek().filter(|c| !c.is_whitespace()) {
                    word.push(c);
                    chars.next();
                }
                words.push((word, false));
            }
        }
        let Some(((address, _), args)) = words.split_first() else { continue };
        if !address.starts_with('/') || address.contains(['#', '*', '?', ',', '[', ']', '{', '}']) {
            return Err(format!("an OSC address starts with / ({address})"));
        }
        let args = args
            .iter()
            .map(|(w, quoted)| {
                if *quoted {
                    OscType::String(w.clone())
                } else if let Ok(i) = w.parse() {
                    OscType::Int(i)
                } else if let Ok(f) = w.parse::<f32>() {
                    OscType::Float(f)
                } else {
                    OscType::String(w.clone())
                }
            })
            .collect();
        out.push((address.clone(), args));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(addr: &str, args: Vec<OscType>) -> OscMessage {
        OscMessage { addr: addr.into(), args }
    }

    /// A bundle of `elements`, each already bytes.
    fn bundle(elements: &[Vec<u8>]) -> Vec<u8> {
        let mut b = b"#bundle\0".to_vec();
        b.extend([0u8; 8]);
        for e in elements {
            b.extend((e.len() as u32).to_be_bytes());
            b.extend(e);
        }
        b
    }

    #[test]
    fn osc_text_becomes_messages() {
        assert_eq!(parse_text("/airsplice/clip/2"), Ok(vec![("/airsplice/clip/2".into(), vec![])]));
        assert_eq!(
            parse_text(r#" /a 1 0.5 word "two words"; /b "#),
            Ok(vec![
                ("/a".into(), vec![OscType::Int(1), OscType::Float(0.5), OscType::String("word".into()), OscType::String("two words".into())]),
                ("/b".into(), vec![]),
            ])
        );
        assert_eq!(parse_text(""), Ok(vec![]));
        assert!(parse_text("clip 2").is_err());
        let m = message("/ab", &[OscType::Int(2), OscType::String("x".into())]);
        assert_eq!(m, b"/ab\0,is\0\0\0\0\x02x\0\0\0");
    }

    #[test]
    fn messages_are_laid_out_as_lighting_always_sent_them() {
        // Lighting's own encoder wrote these bytes before it used this one.
        assert_eq!(message("/airsplice/clip/2", &[]), b"/airsplice/clip/2\0\0\0,\0\0\0");
        assert_eq!(message("/haze", &[OscType::Float(0.5)]), b"/haze\0\0\0,f\0\0\x3f\0\0\0");
        assert_eq!(message("/a/b", &[OscType::Float(1.0)]), b"/a/b\0\0\0\0,f\0\0\x3f\x80\0\0");
        assert_eq!(message("/abc", &[OscType::String("".into()), OscType::Int(-1)]), b"/abc\0\0\0\0,si\0\0\0\0\0\xff\xff\xff\xff");
        assert_eq!(message("/ab", &[OscType::String("four".into())]), b"/ab\0,s\0\0four\0\0\0\0");
    }

    #[test]
    fn what_is_written_reads_back() {
        let args = vec![
            OscType::Int(-7),
            OscType::Float(0.25),
            OscType::String("two words".into()),
            OscType::Long(1 << 40),
            OscType::Double(-2.5),
            OscType::Bool(true),
            OscType::Bool(false),
            OscType::Nil,
            OscType::Blob(vec![1, 2, 3]),
        ];
        assert_eq!(messages(&message("/x/y", &args)), [msg("/x/y", args.clone())]);
        for (address, args) in parse_text(r#"/airsplice/graphics/take/1; /airsplice/lighting/master 0.5; /set "Ada L" 3"#).unwrap() {
            assert_eq!(messages(&message(&address, &args)), [msg(&address, args.clone())]);
        }
        let nested = OscPacket::Bundle(OscBundle {
            timetag: OscTime { seconds: 0, fractional: 1 },
            content: vec![
                OscPacket::Message(msg("/a", vec![])),
                OscPacket::Bundle(OscBundle { timetag: OscTime { seconds: 0, fractional: 1 }, content: vec![OscPacket::Message(msg("/b", vec![OscType::Int(1)]))] }),
                OscPacket::Message(msg("/c", vec![])),
            ],
        });
        assert_eq!(messages(&encode(&nested)), [msg("/a", vec![]), msg("/b", vec![OscType::Int(1)]), msg("/c", vec![])]);
    }

    #[test]
    fn an_address_alone_is_a_message_without_arguments() {
        assert_eq!(messages(b"/airsplice/lighting/go\0\0"), [msg("/airsplice/lighting/go", vec![])]);
        assert_eq!(messages(b"/abc\0\0\0\0"), [msg("/abc", vec![])]);
        assert_eq!(messages(b"/abc"), [], "no end to the address");
        assert_eq!(messages(b"/abc\0\0"), [], "not padded");
        assert_eq!(messages(b"abc\0"), [], "not an address");
    }

    #[test]
    fn symbols_are_strings() {
        let mut m = message("/a", &[OscType::Int(1), OscType::String("sym".into())]);
        m[6] = b'S';
        assert_eq!(&m[..8], b"/a\0\0,iS\0");
        assert_eq!(messages(&m), [msg("/a", vec![OscType::Int(1), OscType::String("sym".into())])]);
    }

    #[test]
    fn other_tags_read_as_rosc_reads_them() {
        // Tags without their comma, as Player and Graphics have read them.
        assert_eq!(messages(b"/a\0\0xi\0\0\0\0\0\x05"), [msg("/a", vec![OscType::Int(5)])]);
        // A tag no one knows: nothing.
        assert_eq!(messages(b"/a\0\0,q\0\0"), []);
    }

    #[test]
    fn what_is_cut_short_or_not_osc_is_nothing() {
        assert_eq!(messages(b""), []);
        assert_eq!(messages(b"not osc"), []);
        assert_eq!(messages(&[0xff; 64]), []);
        let mut short = message("/master", &[OscType::Float(0.5)]);
        short.truncate(short.len() - 2);
        assert_eq!(messages(&short), []);
        // Tags promising arguments that are not there.
        assert_eq!(messages(b"/a\0\0,fffsib\0"), []);
        assert_eq!(messages(b"#bundle\0\0\0\0"), [], "no time tag");
    }

    #[test]
    fn bundles_run_in_order_past_what_cannot_be_read() {
        let a = message("/a", &[]);
        let b = message("/b", &[]);
        assert_eq!(messages(&bundle(&[a.clone(), b"garbage!".to_vec(), Vec::new(), b.clone()])), [msg("/a", vec![]), msg("/b", vec![])]);
        // An element longer than the packet ends it.
        let mut long = bundle(&[a]);
        long.extend(900u32.to_be_bytes());
        long.extend(&b);
        assert_eq!(messages(&long), [msg("/a", vec![])]);
        assert_eq!(messages(&bundle(&[])), []);
    }

    #[test]
    fn bundles_open_eight_deep() {
        let mut deep = message("/deep", &[]);
        for _ in 0..8 {
            deep = bundle(&[deep]);
        }
        assert_eq!(messages(&deep), [msg("/deep", vec![])]);
        assert_eq!(messages(&bundle(&[deep])), [], "nine deep");
    }

    #[test]
    fn numbers_and_presses() {
        assert_eq!(number(Some(&OscType::Int(3))), Some(3.0));
        assert_eq!(number(Some(&OscType::Long(-4))), Some(-4.0));
        assert_eq!(number(Some(&OscType::Float(0.5))), Some(0.5));
        assert_eq!(number(Some(&OscType::Double(2.25))), Some(2.25));
        assert_eq!(number(Some(&OscType::Bool(true))), Some(1.0));
        assert_eq!(number(Some(&OscType::String("3".into()))), None);
        assert_eq!(number(Some(&OscType::Inf)), None);
        assert_eq!(number(None), None);
        assert!(pressed(&[]));
        assert!(pressed(&[OscType::Int(1)]));
        assert!(pressed(&[OscType::Float(-0.5)]));
        assert!(pressed(&[OscType::Bool(true), OscType::Int(0)]));
        assert!(!pressed(&[OscType::Int(0)]));
        assert!(!pressed(&[OscType::Bool(false)]));
        assert!(!pressed(&[OscType::String("x".into())]));
        assert!(!pressed(&[OscType::Nil]));
    }
}
