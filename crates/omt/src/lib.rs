//! OMT (Open Media Transport): video and sound over the network, open and
//! royalty free. Sending, receiving and discovery, written against the
//! protocol (libomtnet, MIT, Copyright (c) 2025 Open Media Transport
//! Contributors, is the reference), and the VMX codec ([`vmx`], from
//! libvmx).
//!
//! - Discovery: DNS-SD `_omt._tcp`, sources named `HOSTNAME (Source)`.
//!   Receivers can also connect to `omt://host:port` directly.
//! - TCP, senders on the first free port from 6400. `wire.rs` has the
//!   frames; `sender.rs` and `receiver.rs` are the two ends.
//!
//! What is public is what the tools use: [`Sender`] and [`Image`],
//! [`Receiver`] and [`Received`], [`Discovery`] and [`Source`], the
//! pictures' planes and their conversions in [`vmx`], and in [`wire`]
//! just enough to stand in for a receiver in a test. How frames are packed
//! and how VMX codes them are the crate's own business.

mod discovery;
mod receiver;
mod sender;
pub mod vmx;
pub mod wire;

pub use discovery::{Discovery, Source};
pub use receiver::{Received, Receiver};
pub use sender::{Image, Sender};

/// The ports senders listen on, first free one taken.
pub const PORTS: std::ops::RangeInclusive<u16> = 6400..=6600;
pub(crate) const SERVICE: &str = "_omt._tcp.local.";

/// The hostname as OMT shows it: without its domain.
pub(crate) fn host() -> String {
    let name = computer_name().filter(|n| !n.is_empty()).unwrap_or_else(|| "AIRSPLICE".into());
    name.split('.').next().unwrap_or("AIRSPLICE").to_string()
}

#[cfg(unix)]
fn computer_name() -> Option<String> {
    let mut buf = [0u8; 256];
    if unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) } != 0 {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    Some(String::from_utf8_lossy(&buf[..end]).into_owned())
}

/// Windows gives every process its computer's name.
#[cfg(not(unix))]
fn computer_name() -> Option<String> {
    std::env::var("COMPUTERNAME").ok()
}

/// The name receivers list for a source called `name`: `HOSTNAME (name)`,
/// the hostname upper case, at most 63 characters.
pub fn source_name(name: &str) -> String {
    let full = format!("{} ({name})", host().to_uppercase());
    full.chars().take(63).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_names_are_as_receivers_expect() {
        let n = source_name("Airsplice Player");
        assert!(n.ends_with(" (Airsplice Player)") && n.len() <= 63);
        assert_eq!(n, n.to_uppercase().replace("(AIRSPLICE PLAYER)", "(Airsplice Player)"));
    }
}
