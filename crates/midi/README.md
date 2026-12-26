# airsplice-midi

MIDI in and out through each OS's own MIDI service: CoreMIDI on macOS,
the ALSA sequencer on Linux, WinMM on Windows. Elsewhere it builds and
says MIDI is not supported.

It does not use `midir`, the usual MIDI crate: that wants an older `alsa`
than the one `cpal` links into Player on Linux, and a newer
`core-foundation` than GPUI's on macOS (which is also why `coremidi` is
0.8). Keep those in step with the tools when changing a dependency here.

## In

`Inputs` listens on every input the OS has. `refresh` connects those that
have appeared (a device plugged in, a network session started) and lets
go of those that have gone; `wait` receives meanwhile, on the thread that
owns the inputs (CoreMIDI tells of new sources through that thread's run
loop). The handler is called with whole messages, one at a time: SysEx
put back together per port, and, with `Messages::All`, channel messages
with running status filled in. `Names` is what other MIDI software sees:
the client, and on Linux the port every input is connected to.

`Parser` is the splitting on its own: it puts SysEx back together across
packets, skips real-time bytes wherever they fall, drops a SysEx cut off
by another status byte or longer than 4096 bytes, and fills in running
status.

## Out

`outputs` lists the outputs by name (a repeated name gets " (2)" and so
on) and `Output::open` connects to one, to send short messages: note
on/off, CC, program change, pitch bend and the like, never SysEx.
`VirtualSource` is an input other apps on this computer see, as they
would a desk's MIDI interface; it takes any message, and is macOS only
for now.

## Use

```rust
use airsplice_midi::{Inputs, Messages, Names};

const NAMES: Names = Names { client: "Airsplice Player", port: "MIDI Show Control" };

let mut inputs = Inputs::new(NAMES, Messages::SysEx, Arc::new(|m: &[u8]| println!("{m:02X?}")))?;
loop {
    let connected = inputs.refresh();
    inputs.wait(Duration::from_secs(1));
}
```
