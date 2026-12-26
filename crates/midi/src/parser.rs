//! Whole MIDI messages from a byte stream.

/// How many data bytes a channel message has.
pub(crate) fn data_len(status: u8) -> usize {
    match status & 0xf0 {
        0xc0 | 0xd0 => 1,
        _ => 2,
    }
}

/// Splits a MIDI byte stream into whole messages: SysEx put back together
/// (some drivers deliver a long one in pieces), channel messages with
/// running status filled in. Real-time bytes (clock, active sensing) may
/// come anywhere and are dropped, as are system common messages.
#[derive(Default)]
pub struct Parser {
    sysex: Option<Vec<u8>>,
    /// The running status, and the data bytes so far.
    status: Option<u8>,
    data: Vec<u8>,
}

impl Parser {
    /// Feed bytes as they arrive; each message they complete.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut done = Vec::new();
        for &b in bytes {
            match b {
                0xf0 => {
                    self.sysex = Some(vec![b]);
                    self.status = None;
                }
                0xf7 => {
                    if let Some(mut m) = self.sysex.take() {
                        m.push(b);
                        done.push(m);
                    }
                }
                // Real time: may come anywhere, even inside SysEx.
                0xf8..=0xff => {}
                0x80..=0xef => {
                    self.sysex = None;
                    self.status = Some(b);
                    self.data.clear();
                }
                // System common: ends SysEx and running status.
                0xf1..=0xf6 => {
                    self.sysex = None;
                    self.status = None;
                }
                _ => {
                    if let Some(m) = self.sysex.as_mut() {
                        // A runaway message (no end) is dropped.
                        if m.len() < 4096 {
                            m.push(b);
                        } else {
                            self.sysex = None;
                        }
                    } else if let Some(status) = self.status {
                        self.data.push(b);
                        if self.data.len() == data_len(status) {
                            let mut m = vec![status];
                            m.append(&mut self.data);
                            done.push(m);
                        }
                    }
                }
            }
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An MSC message, GO 3 to device 1.
    const GO_3: [u8; 8] = [0xf0, 0x7f, 1, 0x02, 0x01, 0x01, b'3', 0xf7];

    #[test]
    fn channel_messages_are_split_with_running_status() {
        let mut p = Parser::default();
        assert_eq!(p.push(&[0x90, 60, 100, 61, 0]), vec![vec![0x90, 60, 100], vec![0x90, 61, 0]], "running status");
        assert_eq!(p.push(&[62]), Vec::<Vec<u8>>::new(), "half a message");
        assert_eq!(p.push(&[0xf8, 90]), vec![vec![0x90, 62, 90]], "a clock byte between");
        assert_eq!(p.push(&[0xc3, 5, 6, 0xd0, 40]), vec![vec![0xc3, 5], vec![0xc3, 6], vec![0xd0, 40]], "one data byte");
        assert_eq!(p.push(&[0xb0, 123, 0]), vec![vec![0xb0, 123, 0]]);
        // System common ends running status.
        assert!(p.push(&[0xf3, 1, 60, 100]).is_empty());
        // Data with no status is dropped.
        assert!(Parser::default().push(&[60, 100]).is_empty());
    }

    #[test]
    fn sysex_in_pieces_is_put_back_together() {
        let m = GO_3.to_vec();
        let mut p = Parser::default();
        assert!(p.push(&m[..3]).is_empty());
        // A clock byte in the middle.
        assert!(p.push(&[0xf8]).is_empty());
        assert_eq!(p.push(&m[3..]), vec![m.clone()]);
        // A note between messages; two in one go.
        let both = [&[0x90, 60, 100][..], &m, &m].concat();
        assert_eq!(p.push(&both), vec![vec![0x90, 60, 100], m.clone(), m.clone()]);
        // A message cut off by a status byte is dropped; the note is kept.
        assert_eq!(p.push(&[0xf0, 0x7f, 0x90, 60, 100, 0xf7]), vec![vec![0x90, 60, 100]]);
        // SysEx ends running status: its data is not a note.
        assert_eq!(p.push(&[0xf0, 0x7f, 0xf7, 60, 100]), vec![vec![0xf0, 0x7f, 0xf7]]);
        // A runaway SysEx is dropped.
        let mut runaway = vec![0xf0];
        runaway.extend(std::iter::repeat_n(1u8, 5000));
        runaway.push(0xf7);
        assert!(p.push(&runaway).is_empty());
    }

    /// Player's test, from when it put SysEx back together on its own and
    /// passed on nothing else.
    #[test]
    fn sysex_alone_is_put_back_together() {
        let sysex = |p: &mut Parser, bytes: &[u8]| p.push(bytes).into_iter().filter(|m| m[0] == 0xf0).collect::<Vec<_>>();
        let m = GO_3.to_vec();
        let mut a = Parser::default();
        assert!(sysex(&mut a, &m[..3]).is_empty());
        // A clock byte in the middle.
        assert!(sysex(&mut a, &[0xf8]).is_empty());
        assert_eq!(sysex(&mut a, &m[3..]), vec![m.clone()]);
        // A note between messages; two in one go.
        let both = [&[0x90, 60, 100][..], &m, &m].concat();
        assert_eq!(sysex(&mut a, &both), vec![m.clone(), m.clone()]);
        // A message cut off by another status byte is dropped.
        assert!(sysex(&mut a, &[0xf0, 0x7f, 0x90, 60, 0xf7]).is_empty());
    }
}
