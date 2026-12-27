//! Lighting fixtures: what a kind of fixture takes (its type, with one or
//! more modes), and what its levels come to on the wire.
//!
//! A mode speaks one protocol. A DMX mode's controls are channels from the
//! fixture's start address, one to three of them (coarse first) for 8, 16
//! or 24 bit. An OSC mode's controls are addresses taking a float between
//! two values; a MIDI mode's are control changes, notes, program changes
//! or pitch bend on the fixture's channel. A Hue mode's are the parts of a
//! Philips Hue light's state ([`hue`]), sent through its bridge.
//!
//! Levels are fractions, 0 to 1, so a cue survives a control changing
//! resolution; a control turns one into its own steps (0 to 255 for an
//! 8-bit channel) when it is sent. Defaults and named ranges are in steps,
//! as a fixture's manual gives them.
//!
//! Types come from the Open Fixture Library ([`ofl`]), from GDTF files
//! ([`gdtf`]), or are made by hand. This crate has no UI and does no I/O
//! beyond reading what it is given.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

pub mod gdtf;
pub mod hue;
pub mod library;
pub mod ofl;
mod unzip;

/// Keys of a file this version does not know, kept so that reading a type
/// and writing it back loses nothing a newer version put there.
pub type Other = std::collections::BTreeMap<String, serde_json::Value>;

/// A kind of fixture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FixtureType {
    /// Unique among types: `ofl/<manufacturer>/<fixture>` for the Open
    /// Fixture Library's, `gdtf/<file name>` for imported ones,
    /// `own/<n>` for those made by hand.
    pub key: String,
    pub manufacturer: String,
    pub model: String,
    pub modes: Vec<Mode>,
    #[serde(flatten)]
    pub other: Other,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mode {
    pub name: String,
    pub protocol: Protocol,
    pub controls: Vec<Control>,
    #[serde(flatten)]
    pub other: Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Dmx,
    Osc,
    Midi,
    Hue,
}

/// One of `all` by the name it is written with, or an error that says the
/// file is probably from a newer version, which is what a name this
/// version does not have nearly always means.
fn by_name<'de, T: Copy + Serialize, D: serde::Deserializer<'de>>(d: D, all: &[T], what: &str) -> Result<T, D::Error> {
    let name = String::deserialize(d)?;
    let written = |t: &T| serde_json::to_value(t).ok().and_then(|v| v.as_str().map(str::to_owned));
    all.iter().copied().find(|t| written(t).as_deref() == Some(name.as_str())).ok_or_else(|| serde::de::Error::custom(format!("\"{name}\" is not a {what} this version knows; the file may have been written by a newer version")))
}

impl<'de> Deserialize<'de> for Protocol {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        by_name(d, &[Protocol::Dmx, Protocol::Osc, Protocol::Midi, Protocol::Hue], "protocol")
    }
}

impl Protocol {
    /// Those a type made by hand can speak: a Hue light's controls are
    /// always the same, so its type is the console's own.
    pub const EDITABLE: [Protocol; 3] = [Protocol::Dmx, Protocol::Osc, Protocol::Midi];

    pub fn label(self) -> &'static str {
        match self {
            Protocol::Dmx => "DMX",
            Protocol::Osc => "OSC",
            Protocol::Midi => "MIDI",
            Protocol::Hue => "Hue",
        }
    }
}

/// One thing a fixture can be told: its dimmer, its red, its pan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Control {
    /// Unique in its mode.
    pub name: String,
    pub attribute: Attribute,
    #[serde(flatten)]
    pub address: Address,
    /// In steps.
    #[serde(default)]
    pub default: u32,
    /// What parts of its travel do, in steps ("Strobe slow to fast").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ranges: Vec<Range>,
    /// After `address`, which takes its own key first.
    #[serde(flatten)]
    pub other: Other,
}

/// Where a control is, in its mode's protocol.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Address {
    /// Channels from the start address (1 is the start address itself),
    /// coarse first: one for 8 bit, two for 16, three for 24.
    Dmx(Vec<u16>),
    /// A float argument from `min` (level 0) to `max` (level 1).
    Osc { path: String, min: f32, max: f32 },
    Midi(Midi),
    /// Part of a Philips Hue light's state.
    Hue(hue::Hue),
}

/// A MIDI message, on the fixture's channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Midi {
    /// Control change n, 0 to 127.
    Cc(u8),
    /// Note n on, at the level as its velocity (0 is note off).
    Note(u8),
    /// Program change to the level, 0 to 127.
    Program,
    /// Pitch bend, 0 to 16383.
    Pitch,
}

/// Part of a control's travel, in steps, both ends included.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    pub from: u32,
    pub to: u32,
    pub label: String,
    #[serde(flatten)]
    pub other: Other,
}

impl Range {
    pub fn new(from: u32, to: u32, label: impl Into<String>) -> Range {
        Range { from, to, label: label.into(), other: Other::new() }
    }
}

/// What a control does, for choosing how to show it and for finding the
/// same thing on different fixtures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Attribute {
    Intensity,
    Red,
    Green,
    Blue,
    White,
    WarmWhite,
    Amber,
    Lime,
    Uv,
    Cyan,
    Magenta,
    Yellow,
    ColorTemperature,
    Hue,
    Saturation,
    ColorWheel,
    ColorMacro,
    Pan,
    Tilt,
    PanTiltSpeed,
    Zoom,
    Focus,
    Iris,
    Gobo,
    GoboRotation,
    Prism,
    PrismRotation,
    Frost,
    Shutter,
    Speed,
    Effect,
    EffectSpeed,
    Fog,
    Maintenance,
    /// A media server's clip (airsplice-player's playlist entry).
    Clip,
    /// A media server's play mode or transport.
    MediaControl,
    Volume,
    Other,
}

impl<'de> Deserialize<'de> for Attribute {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        by_name(d, &Attribute::ALL, "kind of control")
    }
}

impl Attribute {
    pub const ALL: [Attribute; 38] = [
        Attribute::Intensity,
        Attribute::Red,
        Attribute::Green,
        Attribute::Blue,
        Attribute::White,
        Attribute::WarmWhite,
        Attribute::Amber,
        Attribute::Lime,
        Attribute::Uv,
        Attribute::Cyan,
        Attribute::Magenta,
        Attribute::Yellow,
        Attribute::ColorTemperature,
        Attribute::Hue,
        Attribute::Saturation,
        Attribute::ColorWheel,
        Attribute::ColorMacro,
        Attribute::Pan,
        Attribute::Tilt,
        Attribute::PanTiltSpeed,
        Attribute::Zoom,
        Attribute::Focus,
        Attribute::Iris,
        Attribute::Gobo,
        Attribute::GoboRotation,
        Attribute::Prism,
        Attribute::PrismRotation,
        Attribute::Frost,
        Attribute::Shutter,
        Attribute::Speed,
        Attribute::Effect,
        Attribute::EffectSpeed,
        Attribute::Fog,
        Attribute::Maintenance,
        Attribute::Clip,
        Attribute::MediaControl,
        Attribute::Volume,
        Attribute::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Attribute::Intensity => "Intensity",
            Attribute::Red => "Red",
            Attribute::Green => "Green",
            Attribute::Blue => "Blue",
            Attribute::White => "White",
            Attribute::WarmWhite => "Warm white",
            Attribute::Amber => "Amber",
            Attribute::Lime => "Lime",
            Attribute::Uv => "UV",
            Attribute::Cyan => "Cyan",
            Attribute::Magenta => "Magenta",
            Attribute::Yellow => "Yellow",
            Attribute::ColorTemperature => "Colour temperature",
            Attribute::Hue => "Hue",
            Attribute::Saturation => "Saturation",
            Attribute::ColorWheel => "Colour wheel",
            Attribute::ColorMacro => "Colour macro",
            Attribute::Pan => "Pan",
            Attribute::Tilt => "Tilt",
            Attribute::PanTiltSpeed => "Pan/tilt speed",
            Attribute::Zoom => "Zoom",
            Attribute::Focus => "Focus",
            Attribute::Iris => "Iris",
            Attribute::Gobo => "Gobo",
            Attribute::GoboRotation => "Gobo rotation",
            Attribute::Prism => "Prism",
            Attribute::PrismRotation => "Prism rotation",
            Attribute::Frost => "Frost",
            Attribute::Shutter => "Shutter",
            Attribute::Speed => "Speed",
            Attribute::Effect => "Effect",
            Attribute::EffectSpeed => "Effect speed",
            Attribute::Fog => "Fog",
            Attribute::Maintenance => "Maintenance",
            Attribute::Clip => "Clip",
            Attribute::MediaControl => "Control",
            Attribute::Volume => "Volume",
            Attribute::Other => "Other",
        }
    }
}

impl Control {
    /// A DMX control on `channels`.
    pub fn dmx(name: &str, attribute: Attribute, channels: Vec<u16>) -> Self {
        Self { name: name.into(), attribute, address: Address::Dmx(channels), default: 0, ranges: Vec::new(), other: Other::new() }
    }

    /// Its highest step: 255 for an 8-bit channel, 65535 for 16 bit.
    pub fn steps(&self) -> u32 {
        match &self.address {
            Address::Dmx(channels) => match channels.len() {
                0 | 1 => 255,
                2 => 65_535,
                _ => 16_777_215,
            },
            Address::Osc { .. } => 65_535,
            Address::Midi(Midi::Pitch) => 16_383,
            Address::Midi(_) => 127,
            Address::Hue(hue::Hue::Temperature) => (hue::WARMEST - hue::COOLEST) as u32,
            Address::Hue(_) => 255,
        }
    }

    /// `level` (0 to 1) in its steps.
    pub fn step(&self, level: f64) -> u32 {
        (level.clamp(0.0, 1.0) * self.steps() as f64).round() as u32
    }

    /// `step` as a level, 0 to 1.
    pub fn level(&self, step: u32) -> f64 {
        step.min(self.steps()) as f64 / self.steps() as f64
    }

    pub fn default_level(&self) -> f64 {
        self.level(self.default)
    }

    /// The named range `step` is in.
    pub fn range_at(&self, step: u32) -> Option<&Range> {
        self.ranges.iter().find(|r| (r.from..=r.to).contains(&step))
    }

    /// The protocol its address is in.
    pub fn protocol(&self) -> Protocol {
        match self.address {
            Address::Dmx(_) => Protocol::Dmx,
            Address::Osc { .. } => Protocol::Osc,
            Address::Midi(_) => Protocol::Midi,
            Address::Hue(_) => Protocol::Hue,
        }
    }
}

impl Mode {
    /// How many DMX channels it takes from its start address (the highest
    /// one used); 0 off DMX.
    pub fn footprint(&self) -> u16 {
        self.controls
            .iter()
            .filter_map(|c| match &c.address {
                Address::Dmx(ch) => ch.iter().max().copied(),
                _ => None,
            })
            .max()
            .unwrap_or(0)
    }

    pub fn control(&self, name: &str) -> Option<&Control> {
        self.controls.iter().find(|c| c.name == name)
    }

    /// Why it cannot be used, if it cannot: what the editor shows.
    pub fn problem(&self) -> Option<String> {
        if self.name.trim().is_empty() {
            return Some("A mode has no name".into());
        }
        let mut names = BTreeSet::new();
        let mut channels = BTreeSet::new();
        let mut parts = BTreeSet::new();
        for c in &self.controls {
            if c.name.trim().is_empty() {
                return Some(format!("{}: a control has no name", self.name));
            }
            if !names.insert(c.name.as_str()) {
                return Some(format!("{}: two controls are called {}", self.name, c.name));
            }
            if c.protocol() != self.protocol {
                return Some(format!("{}: {} is not {}", self.name, c.name, self.protocol.label()));
            }
            match &c.address {
                Address::Dmx(ch) => {
                    if ch.is_empty() || ch.len() > 3 {
                        return Some(format!("{}: {} needs one to three channels", self.name, c.name));
                    }
                    for n in ch {
                        if !(1..=512).contains(n) {
                            return Some(format!("{}: {} uses channel {n}", self.name, c.name));
                        }
                        if !channels.insert(*n) {
                            return Some(format!("{}: channel {n} is used twice", self.name));
                        }
                    }
                }
                Address::Osc { path, min, max } => {
                    if !path.starts_with('/') {
                        return Some(format!("{}: {}'s address must start with /", self.name, c.name));
                    }
                    if !(min.is_finite() && max.is_finite()) {
                        return Some(format!("{}: {}'s range is not a number", self.name, c.name));
                    }
                }
                Address::Midi(Midi::Cc(n) | Midi::Note(n)) if *n > 127 => {
                    return Some(format!("{}: {} uses number {n}; MIDI goes to 127", self.name, c.name));
                }
                Address::Midi(_) => {}
                Address::Hue(part) => {
                    if !parts.insert(*part) {
                        return Some(format!("{}: {} sets what another control does", self.name, c.name));
                    }
                }
            }
            if c.default > c.steps() {
                return Some(format!("{}: {}'s default is past {}", self.name, c.name, c.steps()));
            }
            for r in &c.ranges {
                if r.from > r.to || r.to > c.steps() {
                    return Some(format!("{}: {}'s range {} to {} is outside 0 to {}", self.name, c.name, r.from, r.to, c.steps()));
                }
            }
        }
        None
    }
}

impl FixtureType {
    pub fn mode(&self, name: &str) -> Option<&Mode> {
        self.modes.iter().find(|m| m.name == name)
    }

    /// "Manufacturer Model".
    pub fn title(&self) -> String {
        if self.manufacturer.is_empty() { self.model.clone() } else { format!("{} {}", self.manufacturer, self.model) }
    }

    /// Why it cannot be used, if it cannot.
    pub fn problem(&self) -> Option<String> {
        if self.model.trim().is_empty() {
            return Some("No model name".into());
        }
        if self.modes.is_empty() {
            return Some("No modes".into());
        }
        let mut names = BTreeSet::new();
        for m in &self.modes {
            if !names.insert(m.name.as_str()) {
                return Some(format!("Two modes are called {}", m.name));
            }
            if let Some(p) = m.problem() {
                return Some(p);
            }
        }
        None
    }
}

/// Where a fixture is reached, when it is not on DMX: DMX fixtures are
/// patched at a universe and address by the tool using them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Destination {
    /// Universe from 1, start address 1 to 512.
    Dmx { universe: u16, address: u16 },
    Osc { host: String, port: u16 },
    /// A MIDI output by name, channel 1 to 16.
    Midi { port: String, channel: u8 },
    /// A light by its id, on the Philips Hue bridge with this id.
    Hue { bridge: String, light: String },
}

impl Destination {
    /// Why nothing can be sent there, if nothing can: a show file may hold
    /// any numbers, and a tool checks what it read before it does sums
    /// with it. A fixture that runs past slot 512 is not a problem here:
    /// [`Mode::render`] leaves out what does not fit.
    pub fn problem(&self) -> Option<String> {
        match self {
            Destination::Dmx { universe: 0, .. } => Some("Universe 0: universes count from 1".into()),
            Destination::Dmx { address, .. } if !(1..=512).contains(address) => Some(format!("Address {address}: addresses are 1 to 512")),
            Destination::Midi { channel, .. } if !(1..=16).contains(channel) => Some(format!("MIDI channel {channel}: channels are 1 to 16")),
            _ => None,
        }
    }
}

/// What a fixture's levels come to on the wire.
#[derive(Debug, Default, PartialEq)]
pub struct Rendered {
    /// Slots set, by universe (from 1): (slot from 0, value).
    pub dmx: Vec<(u16, usize, u8)>,
    /// (host, port, address, value).
    pub osc: Vec<(String, u16, String, f32)>,
    /// (port, message bytes).
    pub midi: Vec<(String, Vec<u8>)>,
    /// (bridge, light, state).
    pub hue: Vec<(String, String, hue::State)>,
}

impl Mode {
    /// Its controls at the levels `level` gives (0 to 1), as sent to a
    /// fixture at `at`. Controls not in `at`'s protocol are left out.
    pub fn render(&self, at: &Destination, level: impl Fn(&Control) -> f64, out: &mut Rendered) {
        // A Hue light's controls make one state between them.
        let mut light = Vec::new();
        for c in &self.controls {
            let level = level(c).clamp(0.0, 1.0);
            let step = c.step(level);
            match (&c.address, at) {
                (Address::Dmx(channels), Destination::Dmx { universe, address }) => {
                    // These numbers come from files. An address or channel
                    // of 0 is before the universe, and a control has three
                    // bytes at most: what does not fit is not sent, and
                    // nothing here can go below zero or shift too far.
                    let n = channels.len().min(3);
                    for (i, ch) in channels.iter().take(n).enumerate() {
                        let slot = (*address as usize + *ch as usize).checked_sub(2).filter(|slot| *address >= 1 && *ch >= 1 && *slot < 512);
                        if let Some(slot) = slot {
                            out.dmx.push((*universe, slot, (step >> (8 * (n - 1 - i))) as u8));
                        }
                    }
                }
                (Address::Osc { path, min, max }, Destination::Osc { host, port }) => {
                    // A float: the level as it is, not in steps.
                    out.osc.push((host.clone(), *port, path.clone(), *min + (*max - *min) * level as f32));
                }
                (Address::Midi(msg), Destination::Midi { port, channel }) => {
                    let ch = channel.saturating_sub(1).min(15);
                    // A data byte with its top bit set would be read as
                    // the start of another message: a number past 127
                    // from a file is cut to seven bits.
                    let data = |v: u32| (v & 0x7f) as u8;
                    let bytes = match msg {
                        Midi::Cc(n) => vec![0xb0 | ch, n & 0x7f, data(step)],
                        Midi::Note(n) if step == 0 => vec![0x80 | ch, n & 0x7f, 0],
                        Midi::Note(n) => vec![0x90 | ch, n & 0x7f, data(step)],
                        Midi::Program => vec![0xc0 | ch, data(step)],
                        Midi::Pitch => vec![0xe0 | ch, data(step), data(step >> 7)],
                    };
                    out.midi.push((port.clone(), bytes));
                }
                (Address::Hue(part), Destination::Hue { .. }) => light.push((*part, level)),
                _ => {}
            }
        }
        if let Destination::Hue { bridge, light: id } = at
            && !light.is_empty()
        {
            out.hue.push((bridge.clone(), id.clone(), hue::State::of(&light)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_this_version_does_not_know_are_kept_at_every_level() {
        let file = serde_json::json!({
            "key": "own/1", "manufacturer": "Acme", "model": "Spot", "weight": "12 kg",
            "modes": [{
                "name": "Basic", "protocol": "dmx", "beam": {"angle": 12},
                "controls": [{
                    "name": "Dimmer", "attribute": "intensity", "dmx": [1], "default": 0, "curve": "square",
                    "ranges": [{"from": 0, "to": 255, "label": "Dim", "icon": "sun"}]
                }]
            }]
        });
        let t: FixtureType = serde_json::from_value(file.clone()).unwrap();
        let c = &t.modes[0].controls[0];
        assert_eq!(c.address, Address::Dmx(vec![1]), "a control's own address is not one of the unknown keys");
        assert_eq!(c.other.keys().collect::<Vec<_>>(), ["curve"]);
        assert_eq!((t.other["weight"].as_str(), t.modes[0].other["beam"]["angle"].as_u64(), c.ranges[0].other["icon"].as_str()), (Some("12 kg"), Some(12), Some("sun")));
        assert_eq!(serde_json::to_value(&t).unwrap(), file, "written back as it was read");
        // A type with nothing unknown writes nothing extra.
        let plain = serde_json::to_value(Control::dmx("Dimmer", Attribute::Intensity, vec![1])).unwrap();
        assert_eq!(plain, serde_json::json!({"name": "Dimmer", "attribute": "intensity", "dmx": [1], "default": 0}));
    }

    #[test]
    fn a_name_from_a_newer_version_says_so() {
        let control = |attribute: &str| serde_json::from_value::<Control>(serde_json::json!({"name": "X", "attribute": attribute, "dmx": [1]}));
        assert_eq!(control("gobo-rotation").unwrap().attribute, Attribute::GoboRotation);
        let e = control("laser").unwrap_err().to_string();
        assert!(e.contains("\"laser\"") && e.contains("newer version"), "{e}");
        let e = serde_json::from_value::<Mode>(serde_json::json!({"name": "M", "protocol": "dali", "controls": []})).unwrap_err().to_string();
        assert!(e.contains("\"dali\"") && e.contains("newer version"), "{e}");
        for a in Attribute::ALL {
            assert_eq!(serde_json::from_value::<Attribute>(serde_json::to_value(a).unwrap()).unwrap(), a);
        }
    }

    fn par() -> FixtureType {
        let mut strobe = Control::dmx("Strobe", Attribute::Shutter, vec![6]);
        strobe.ranges = vec![Range { from: 0, to: 9, label: "Open".into(), other: Other::new() }, Range { from: 10, to: 255, label: "Strobe slow to fast".into(), other: Other::new() }];
        FixtureType {
            key: "own/1".into(),
            manufacturer: "Acme".into(),
            model: "Par".into(),
            modes: vec![Mode {
                name: "6ch".into(),
                protocol: Protocol::Dmx,
                controls: vec![
                    Control::dmx("Dimmer", Attribute::Intensity, vec![1, 2]),
                    Control::dmx("Red", Attribute::Red, vec![3]),
                    Control::dmx("Green", Attribute::Green, vec![4]),
                    Control::dmx("Blue", Attribute::Blue, vec![5]),
                    strobe,
                ],
                other: Other::new(),
            }],
            other: Other::new(),
        }
    }

    #[test]
    fn levels_become_steps_coarse_first() {
        let t = par();
        let mode = &t.modes[0];
        assert_eq!(mode.footprint(), 6);
        let mut out = Rendered::default();
        let level = |c: &Control| match c.name.as_str() {
            "Dimmer" => 0.5,
            "Red" => 1.0,
            _ => 0.0,
        };
        mode.render(&Destination::Dmx { universe: 2, address: 10 }, level, &mut out);
        assert_eq!(&out.dmx[..3], &[(2, 9, 0x80), (2, 10, 0x00), (2, 11, 255)], "16-bit half is 32768, from slot 10");
        assert_eq!(mode.control("Strobe").unwrap().range_at(128).unwrap().label, "Strobe slow to fast");
        let mut off = Rendered::default();
        mode.render(&Destination::Osc { host: "h".into(), port: 1 }, level, &mut off);
        assert_eq!(off, Rendered::default(), "DMX controls are not sent over OSC");
    }

    #[test]
    fn osc_and_midi_controls() {
        let osc = Mode {
            name: "OSC".into(),
            protocol: Protocol::Osc,
            controls: vec![Control { name: "Output".into(), attribute: Attribute::Fog, address: Address::Osc { path: "/haze".into(), min: 0.0, max: 100.0 }, default: 0, ranges: vec![], other: Other::new() }],
            other: Other::new(),
        };
        let midi = Mode {
            name: "MIDI".into(),
            protocol: Protocol::Midi,
            controls: vec![
                Control { name: "Fader".into(), attribute: Attribute::Intensity, address: Address::Midi(Midi::Cc(7)), default: 0, ranges: vec![], other: Other::new() },
                Control { name: "Pad".into(), attribute: Attribute::Effect, address: Address::Midi(Midi::Note(60)), default: 0, ranges: vec![], other: Other::new() },
            ],
            other: Other::new(),
        };
        assert_eq!((osc.problem(), midi.problem()), (None, None));
        let mut out = Rendered::default();
        osc.render(&Destination::Osc { host: "10.0.0.5".into(), port: 9000 }, |_| 0.25, &mut out);
        midi.render(&Destination::Midi { port: "IAC".into(), channel: 2 }, |c| if c.name == "Fader" { 1.0 } else { 0.0 }, &mut out);
        assert_eq!(out.osc, vec![("10.0.0.5".into(), 9000, "/haze".into(), 25.0)], "OSC levels are not rounded to steps");
        assert_eq!(out.midi, vec![("IAC".into(), vec![0xb1, 7, 127]), ("IAC".into(), vec![0x81, 60, 0])]);
    }

    #[test]
    fn modes_that_cannot_work_say_why() {
        let mut t = par();
        assert_eq!(t.problem(), None);
        t.modes[0].controls[1].address = Address::Dmx(vec![1]);
        assert_eq!(t.problem().as_deref(), Some("6ch: channel 1 is used twice"));
        t.modes[0].controls[1].address = Address::Dmx(vec![3]);
        t.modes[0].controls[4].ranges[1].to = 300;
        assert!(t.problem().unwrap().contains("outside 0 to 255"));
    }

    #[test]
    fn numbers_from_a_file_that_make_no_sense_send_nothing_and_do_not_panic() {
        // As a file can hold them: nothing here went through `problem`.
        let mode: Mode = serde_json::from_str(
            r#"{"name": "Bad", "protocol": "dmx", "controls": [
                {"name": "Zero", "attribute": "red", "dmx": [0]},
                {"name": "Far", "attribute": "green", "dmx": [65535, 600]},
                {"name": "Wide", "attribute": "blue", "dmx": [1, 2, 3, 4, 5], "default": 4294967295}
            ]}"#,
        )
        .unwrap();
        assert_eq!(mode.footprint(), 65535);
        let full = |_: &Control| 1.0;
        // Address 0 with channel 1 would be the slot before the first.
        let mut out = Rendered::default();
        mode.render(&Destination::Dmx { universe: 0, address: 0 }, full, &mut out);
        assert_eq!(out.dmx, vec![], "an address of 0 is nowhere");
        // From address 1: channel 0 is nowhere, channels past 512 are
        // left out, and a control is three bytes at most.
        let mut out = Rendered::default();
        mode.render(&Destination::Dmx { universe: 1, address: 1 }, full, &mut out);
        assert_eq!(out.dmx, vec![(1, 0, 255), (1, 1, 255), (1, 2, 255)]);
        let mut out = Rendered::default();
        mode.render(&Destination::Dmx { universe: 1, address: 65535 }, full, &mut out);
        assert_eq!(out.dmx, vec![]);
        // A default past the control's travel is its top, not more.
        assert_eq!(mode.controls[2].default_level(), 1.0);
        assert!(mode.problem().is_some());

        // MIDI numbers past 127 stay data bytes, on a channel that exists.
        let midi: Mode = serde_json::from_str(r#"{"name": "Bad", "protocol": "midi", "controls": [{"name": "Fader", "attribute": "intensity", "midi": {"cc": 200}}, {"name": "Pad", "attribute": "effect", "midi": {"note": 255}}]}"#).unwrap();
        for channel in [0, 1, 200] {
            let mut out = Rendered::default();
            midi.render(&Destination::Midi { port: "IAC".into(), channel }, full, &mut out);
            assert!(out.midi.iter().all(|(_, bytes)| bytes[0] >= 0x80 && bytes[1..].iter().all(|b| *b < 0x80)), "{:?}", out.midi);
        }
    }

    #[test]
    fn a_destination_that_cannot_be_says_why() {
        assert_eq!(Destination::Dmx { universe: 1, address: 512 }.problem(), None);
        assert_eq!(Destination::Dmx { universe: 0, address: 1 }.problem().as_deref(), Some("Universe 0: universes count from 1"));
        assert_eq!(Destination::Dmx { universe: 1, address: 0 }.problem().as_deref(), Some("Address 0: addresses are 1 to 512"));
        assert_eq!(Destination::Dmx { universe: 1, address: 513 }.problem().as_deref(), Some("Address 513: addresses are 1 to 512"));
        assert_eq!(Destination::Midi { port: "IAC".into(), channel: 0 }.problem().as_deref(), Some("MIDI channel 0: channels are 1 to 16"));
        assert_eq!(Destination::Midi { port: "IAC".into(), channel: 16 }.problem(), None);
        assert_eq!(Destination::Osc { host: "h".into(), port: 0 }.problem(), None);
    }

    #[test]
    fn a_type_round_trips_through_json() {
        let t = par();
        let text = serde_json::to_string(&t).unwrap();
        assert!(text.contains(r#""dmx":[1,2]"#), "{text}");
        assert_eq!(serde_json::from_str::<FixtureType>(&text).unwrap(), t);
    }
}
