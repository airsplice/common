//! MIDI Show Control: SysEx messages `F0 7F <device> 02 <format> <command>
//! <data> F7`, from a lighting desk or show controller.
//!
//! [`decode`] reads the commands Player and Graphics answer (GO, TIMED GO,
//! STOP, RESUME, LOAD, ALL OFF, RESET, GO OFF) as a [`Message`], each
//! tool deciding what it does; [`parse`] writes a message from text, as a
//! lighting cue holds it.
//!
//! The device ID is ours (0 to 111) or the all-call (127). The command
//! format can be any, or only video ones (0x30, Video General, to 0x3F)
//! and All-types (0x7F).
//!
//! Cue numbers are an entry's place in a list, so only whole numbers from
//! 1 are used (`3` or `3.0`; `3.5` and `0` are not). Cue lists and paths
//! are not used.

/// The all-call device ID: every device answers it.
pub const ALL_CALL: u8 = 0x7f;
/// The highest individual device ID (0x6F); 0x70 to 0x7E are groups.
pub const MAX_DEVICE: u8 = 111;

/// Which messages to answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Filter {
    /// Our device ID, 0 to [`MAX_DEVICE`]. The all-call is always answered.
    pub device: u8,
    /// Every command format (lighting, sound, video...), or only video
    /// ones and All-types.
    pub any_format: bool,
}

impl Default for Filter {
    fn default() -> Self {
        Self { device: 1, any_format: true }
    }
}

/// Whether a command format is a video one: 0x30 (Video General) to 0x3F,
/// or All-types.
fn video_format(format: u8) -> bool {
    matches!(format, 0x30..=0x3f | 0x7f)
}

/// A message's cue number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cue {
    /// None given (an empty one before a cue list counts as none).
    None,
    /// A whole number from 1: an entry's place.
    Entry(usize),
    /// One that is not an entry, such as `3.5` or `0`.
    Other,
}

/// A command the tools answer, with its cue number where it has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    Go(Cue),
    /// The time is not used.
    TimedGo(Cue),
    Stop(Cue),
    Resume(Cue),
    Load(Cue),
    AllOff,
    Reset,
    GoOff(Cue),
}

impl Message {
    /// The command's name, to show: "GO", "TIMED GO", "ALL OFF".
    pub fn name(self) -> &'static str {
        match self {
            Message::Go(_) => "GO",
            Message::TimedGo(_) => "TIMED GO",
            Message::Stop(_) => "STOP",
            Message::Resume(_) => "RESUME",
            Message::Load(_) => "LOAD",
            Message::AllOff => "ALL OFF",
            Message::Reset => "RESET",
            Message::GoOff(_) => "GO OFF",
        }
    }
}

/// A cue number's place in a list: a whole number from 1.
fn entry(cue: &[u8]) -> Option<usize> {
    let text = std::str::from_utf8(cue).ok()?;
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) || !fraction.bytes().all(|b| b == b'0') {
        return None;
    }
    whole.parse().ok().filter(|n| *n >= 1)
}

/// The cue number at the start of `data`: it runs to a 0 (before a cue
/// list) or the end.
fn cue_at(data: &[u8]) -> Cue {
    let cue = data.split(|b| *b == 0).next().unwrap_or(&[]);
    if cue.is_empty() { Cue::None } else { entry(cue).map_or(Cue::Other, Cue::Entry) }
}

/// What an MSC message asks; `None` when it is not MSC, not for us, or a
/// command not used.
pub fn decode(message: &[u8], filter: Filter) -> Option<Message> {
    let [0xf0, 0x7f, device, 0x02, format, command, rest @ ..] = message else { return None };
    let data = rest.strip_suffix(&[0xf7])?;
    if *device != filter.device && *device != ALL_CALL {
        return None;
    }
    if !filter.any_format && !video_format(*format) {
        return None;
    }
    Some(match command {
        0x01 => Message::Go(cue_at(data)),
        // Five bytes of time, then the cue.
        0x04 => Message::TimedGo(cue_at(data.get(5..).unwrap_or(&[]))),
        0x02 => Message::Stop(cue_at(data)),
        0x03 => Message::Resume(cue_at(data)),
        0x05 => Message::Load(cue_at(data)),
        0x08 => Message::AllOff,
        0x0a => Message::Reset,
        0x0b => Message::GoOff(cue_at(data)),
        _ => return None,
    })
}

/// An MSC message to `device` in `format`: `command` and its data.
pub fn sysex(device: u8, format: u8, command: u8, data: &[u8]) -> Vec<u8> {
    let mut m = vec![0xf0, 0x7f, device, 0x02, format, command];
    m.extend(data);
    m.push(0xf7);
    m
}

/// The commands [`parse`] takes.
pub const COMMANDS: &str = "GO, STOP, RESUME, LOAD, ALL_OFF, RESET, GO_OFF, FIRE";

/// MSC text as a SysEx message: a command and, for most, a cue number
/// and optionally a cue list (`GO 3`, `GO 3 1`, `ALL_OFF`, `FIRE 12` for a
/// macro).
pub fn parse(text: &str, device: u8, format: u8) -> Result<Vec<u8>, String> {
    let upper = text.trim().to_uppercase();
    let mut words: Vec<&str> = upper.split_whitespace().collect();
    // "ALL OFF" and "GO OFF" as two words.
    if words.len() >= 2 && words[1] == "OFF" && matches!(words[0], "ALL" | "GO") {
        words.splice(0..2, [if words[0] == "ALL" { "ALL_OFF" } else { "GO_OFF" }]);
    }
    let Some((command, rest)) = words.split_first() else { return Err("no command".into()) };
    let number = |w: &str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit() || b == b'.') && w.bytes().filter(|b| *b == b'.').count() <= 1;
    if let Some(bad) = rest.iter().find(|w| !number(w)) {
        return Err(format!("a cue number, not {bad}"));
    }
    let code = match *command {
        "GO" => 0x01,
        "STOP" => 0x02,
        "RESUME" => 0x03,
        "LOAD" => 0x05,
        "FIRE" => 0x07,
        "ALL_OFF" => 0x08,
        "RESET" => 0x0a,
        "GO_OFF" => 0x0b,
        _ => return Err(format!("not an MSC command: {command} (use {COMMANDS})")),
    };
    let data: Vec<u8> = match code {
        0x07 => {
            let [m] = rest else { return Err("FIRE takes a macro number, 0 to 127".into()) };
            match m.parse::<u8>() {
                Ok(m) if m <= 127 => vec![m],
                _ => return Err("FIRE takes a macro number, 0 to 127".into()),
            }
        }
        0x08 | 0x0a => {
            if !rest.is_empty() {
                return Err(format!("{command} takes no cue number"));
            }
            Vec::new()
        }
        _ => {
            if code == 0x05 && rest.is_empty() {
                return Err("LOAD takes a cue number".into());
            }
            if rest.len() > 2 {
                return Err("a cue number and a cue list at most".into());
            }
            rest.join("\0").into_bytes()
        }
    };
    Ok(sysex(device, format, code, &data))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANY: Filter = Filter { device: 1, any_format: true };
    const VIDEO: Filter = Filter { device: 1, any_format: false };

    fn run(m: &[u8], filter: Filter) -> Option<Message> {
        decode(m, filter)
    }

    #[test]
    fn cue_numbers_are_whole_entries_from_1() {
        assert_eq!(run(&sysex(1, 0x01, 0x01, b"3"), ANY), Some(Message::Go(Cue::Entry(3))));
        assert_eq!(run(&sysex(1, 0x01, 0x01, b"3.0"), ANY), Some(Message::Go(Cue::Entry(3))));
        assert_eq!(run(&sysex(1, 0x01, 0x01, b"3."), ANY), Some(Message::Go(Cue::Entry(3))));
        assert_eq!(run(&sysex(1, 0x01, 0x01, b"12.00\x001"), ANY), Some(Message::Go(Cue::Entry(12))), "with a cue list");
        assert_eq!(run(&sysex(1, 0x01, 0x01, b""), ANY), Some(Message::Go(Cue::None)));
        assert_eq!(run(&sysex(1, 0x01, 0x01, b"\x001"), ANY), Some(Message::Go(Cue::None)), "a cue list alone");
        for bad in [&b"3.5"[..], b"0", b"0.0", b".5", b"-3", b"x", b"3a", &[0xff], b"99999999999999999999999"] {
            assert_eq!(run(&sysex(1, 0x01, 0x01, bad), ANY), Some(Message::Go(Cue::Other)), "{bad:?}");
        }
        assert_eq!(run(&sysex(1, 0x01, 0x04, &[0, 0, 5, 0, 0, b'7']), ANY), Some(Message::TimedGo(Cue::Entry(7))));
        assert_eq!(run(&sysex(1, 0x01, 0x04, &[0, 0, 5, 0, 0]), ANY), Some(Message::TimedGo(Cue::None)));
        assert_eq!(run(&sysex(1, 0x01, 0x04, &[0, 0]), ANY), Some(Message::TimedGo(Cue::None)), "time cut short");
    }

    #[test]
    fn the_commands_used() {
        assert_eq!(run(&sysex(1, 0x30, 0x02, b"3"), ANY), Some(Message::Stop(Cue::Entry(3))));
        assert_eq!(run(&sysex(1, 0x30, 0x02, b""), ANY), Some(Message::Stop(Cue::None)));
        assert_eq!(run(&sysex(1, 0x30, 0x03, b""), ANY), Some(Message::Resume(Cue::None)));
        assert_eq!(run(&sysex(1, 0x30, 0x05, b"4.0\x002"), ANY), Some(Message::Load(Cue::Entry(4))));
        assert_eq!(run(&sysex(1, 0x30, 0x08, b""), ANY), Some(Message::AllOff));
        assert_eq!(run(&sysex(1, 0x30, 0x08, b"3"), ANY), Some(Message::AllOff), "its data is not used");
        assert_eq!(run(&sysex(1, 0x30, 0x0a, b""), ANY), Some(Message::Reset));
        assert_eq!(run(&sysex(1, 0x30, 0x0b, b"2.5"), ANY), Some(Message::GoOff(Cue::Other)));
        assert_eq!(run(&sysex(1, 0x30, 0x07, b"\x05"), ANY), None, "FIRE is not used");
        assert_eq!(run(&sysex(1, 0x30, 0x06, b""), ANY), None, "SET is not used");
        let names: Vec<_> = [0x01, 0x04, 0x02, 0x03, 0x05, 0x08, 0x0a, 0x0b].map(|c| run(&sysex(1, 0x30, c, b""), ANY).unwrap().name()).into();
        assert_eq!(names, ["GO", "TIMED GO", "STOP", "RESUME", "LOAD", "ALL OFF", "RESET", "GO OFF"]);
    }

    #[test]
    fn only_our_device_or_the_all_call_answers() {
        assert_eq!(run(&sysex(2, 0x01, 0x01, b"3"), ANY), None, "another device");
        assert_eq!(run(&sysex(0x70, 0x01, 0x01, b"3"), ANY), None, "a group");
        assert!(run(&sysex(ALL_CALL, 0x01, 0x01, b"3"), ANY).is_some(), "the all-call");
        for device in [0, MAX_DEVICE] {
            let f = Filter { device, any_format: true };
            assert_eq!(run(&sysex(device, 0x01, 0x01, b"3"), f), Some(Message::Go(Cue::Entry(3))), "device {device}");
            assert_eq!(run(&sysex(device ^ 1, 0x01, 0x01, b"3"), f), None);
        }
        assert_eq!(Filter::default(), ANY);
    }

    #[test]
    fn formats_any_or_video_only() {
        assert!(run(&sysex(1, 0x01, 0x01, b"3"), ANY).is_some(), "lighting, any format");
        assert!(run(&sysex(1, 0x10, 0x01, b"3"), ANY).is_some(), "sound, any format");
        assert_eq!(run(&sysex(1, 0x01, 0x01, b"3"), VIDEO), None, "lighting");
        assert_eq!(run(&sysex(1, 0x10, 0x01, b"3"), VIDEO), None, "sound");
        assert_eq!(run(&sysex(1, 0x40, 0x01, b"3"), VIDEO), None, "projection");
        assert!(run(&sysex(1, 0x30, 0x01, b"3"), VIDEO).is_some(), "Video General");
        assert!(run(&sysex(1, 0x3f, 0x01, b"3"), VIDEO).is_some(), "another video format");
        assert!(run(&sysex(1, 0x7f, 0x01, b"3"), VIDEO).is_some(), "All-types");
        assert!(run(&sysex(ALL_CALL, 0x30, 0x01, b"3"), VIDEO).is_some(), "the all-call, in video");
    }

    #[test]
    fn other_messages_are_ignored() {
        assert_eq!(run(&[0x90, 60, 100], ANY), None, "a note");
        assert_eq!(run(&[0xf0, 0x7e, 1, 0x06, 0x01, 0xf7], ANY), None, "another SysEx");
        assert_eq!(run(&[0xf0, 0x7f, 1, 0x01, 0x01, 0x01, 0xf7], ANY), None, "MIDI time code, not MSC");
        assert_eq!(run(&sysex(1, 0x01, 0x01, b"3")[..7], ANY), None, "cut short");
        assert_eq!(run(&[], ANY), None);
        assert_eq!(run(&[0xf0, 0xf7], ANY), None);
    }

    #[test]
    fn msc_text_becomes_sysex() {
        assert_eq!(parse("GO 3", 1, 0x01), Ok(vec![0xf0, 0x7f, 1, 2, 1, 1, b'3', 0xf7]));
        assert_eq!(parse("go 3.5 2", 127, 0x7f), Ok([&[0xf0, 0x7f, 127, 2, 0x7f, 1][..], b"3.5\x002", &[0xf7]].concat()));
        assert_eq!(parse("GO", 1, 1), Ok(vec![0xf0, 0x7f, 1, 2, 1, 1, 0xf7]));
        assert_eq!(parse("all off", 1, 1), Ok(vec![0xf0, 0x7f, 1, 2, 1, 8, 0xf7]));
        assert_eq!(parse("FIRE 12", 1, 1), Ok(vec![0xf0, 0x7f, 1, 2, 1, 7, 12, 0xf7]));
        for bad in ["", "SPIN 3", "GO three", "LOAD", "ALL_OFF 2", "FIRE 200", "GO 1 2 3", "GO 1..2"] {
            assert!(parse(bad, 1, 1).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn what_is_written_reads_back() {
        for (text, message) in [
            ("GO 3", Message::Go(Cue::Entry(3))),
            ("GO 3 1", Message::Go(Cue::Entry(3))),
            ("GO", Message::Go(Cue::None)),
            ("GO 3.5", Message::Go(Cue::Other)),
            ("STOP", Message::Stop(Cue::None)),
            ("RESUME 2", Message::Resume(Cue::Entry(2))),
            ("LOAD 4.0", Message::Load(Cue::Entry(4))),
            ("ALL OFF", Message::AllOff),
            ("RESET", Message::Reset),
            ("GO_OFF 7", Message::GoOff(Cue::Entry(7))),
        ] {
            assert_eq!(decode(&parse(text, 1, 0x30).unwrap(), VIDEO), Some(message), "{text}");
        }
        assert_eq!(decode(&parse("FIRE 1", 1, 0x30).unwrap(), VIDEO), None);
        assert_eq!(decode(&parse("GO 3", ALL_CALL, 0x01).unwrap(), VIDEO), None, "lighting, to a video-only filter");
    }
}
