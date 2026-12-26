//! The remote control messages the Airsplice tools send and answer: OSC
//! (Open Sound Control) over UDP, and MIDI Show Control. What a message
//! does is each tool's own: this crate reads and writes them, and gives
//! the tools one meaning for the bytes.
//!
//! MIDI ports, where MSC comes and goes, are in `airsplice-midi`.

pub mod msc;
pub mod osc;
