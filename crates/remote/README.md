# airsplice-remote

The remote control messages the Airsplice tools send and answer: OSC
(Open Sound Control) and MIDI Show Control. Player and Graphics are
controlled over both, Lighting over OSC, and Lighting sends both from its
cues. This crate reads and writes the messages; what one does is each
tool's own, so the addresses and their commands stay in the tools. MIDI
ports, where MSC comes and goes, are in `airsplice-midi`.

## OSC

`osc::message` writes a message and `osc::encode` any packet; the bytes
are those Lighting has always sent. `osc::messages` reads a packet into
its messages, in order, as every tool has heard them:

- Bundles are opened, bundles in them too (8 deep at most). Time tags
  are not waited for.
- An element of a bundle that cannot be read is skipped and the rest
  still run; one that runs past the end of the packet ends it.
- An address with no type tags, as old senders write them, is a message
  without arguments.
- Symbols (`S`) are read as strings.

Messages and arguments are `rosc`'s types, re-exported. `osc::number`
takes a number from any numeric argument (a bool is 0 or 1) and
`osc::pressed` tells a trigger: no arguments, or anything but 0, since a
control surface's button sends 1 when pressed and 0 when released.

`osc::parse_text` reads OSC written as text, as a lighting cue holds it:
`/address arg arg`, several separated by `;`. Whole numbers are ints,
other numbers floats, the rest strings (in double quotes when they hold
spaces).

## MIDI Show Control

`msc::decode` reads the commands the tools answer (GO, TIMED GO, STOP,
RESUME, LOAD, ALL OFF, RESET, GO OFF) as a `msc::Message`, with its cue
number as a `msc::Cue`: none, an entry (a whole number from 1: `3`,
`3.0`), or another (`3.5`, `0`). A `msc::Filter` chooses the device ID
answered (0 to `MAX_DEVICE`, and always `ALL_CALL`) and whether every
command format is, or only video ones and All-types.

`msc::parse` writes a message from text (`GO 3`, `GO 3 1`, `ALL OFF`,
`FIRE 12`); `msc::COMMANDS` lists what it takes.

## Use

```rust
use airsplice_remote::{msc, osc};

for m in osc::messages(&packet) {
    if m.addr == "/airsplice/go" && osc::pressed(&m.args) {
        go();
    }
}
socket.send_to(&osc::message("/airsplice/clip/2", &[]), to)?;

let filter = msc::Filter { device: 1, any_format: false };
if let Some(msc::Message::Go(msc::Cue::Entry(n))) = msc::decode(&sysex, filter) {
    play(n);
}
```
