//! MIDI in and out through each OS's own MIDI service: CoreMIDI on macOS,
//! the ALSA sequencer on Linux, WinMM on Windows. Other systems build, and
//! say MIDI is not supported.
//!
//! - [`Inputs`] listens on every input the OS has, picking up those
//!   plugged in later, and passes on whole messages.
//! - [`Parser`] splits a MIDI byte stream into whole messages.
//! - [`Output`] sends short messages to an output chosen by name, and
//!   [`VirtualSource`] is an input other apps on this computer see.
//!
//! What a message means is the tool's own (MIDI Show Control is read in
//! `airsplice-remote`).

mod input;
mod output;
mod parser;

pub use input::{Handler, Inputs, Messages, Names};
pub use output::{Output, VirtualSource, outputs};
pub use parser::Parser;
