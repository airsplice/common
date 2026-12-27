# Airsplice common

The code the Airsplice tools share: [Player](https://github.com/airsplice/player),
[Graphics](https://github.com/airsplice/graphics),
[Lighting](https://github.com/airsplice/lighting),
[Display](https://github.com/airsplice/display) and the
[system test](https://github.com/airsplice/system-test).

| Crate | What it is |
|---|---|
| `airsplice-dmx` | Art-Net and sACN (E1.31) DMX packets: building them (Lighting sends) and reading them (Player and the system test receive), with the ports, the sACN multicast group and the choice between sACN sources. No sockets. |
| `airsplice-file` | Reads and writes `.airsplice` files, the one file a show's tools share. Each tool reads and writes its own section and leaves the others as they were. Its `store` keeps an app's own working copy or session: versioned, never written over when it cannot be read. |
| `airsplice-fixture` | Lighting fixture types (DMX, OSC, MIDI, Philips Hue), the patch, looks, and importers for Open Fixture Library and GDTF files. |
| `airsplice-memory` | Keeps an app from holding several times the memory it uses: large blocks go straight back to the system, and a save hands back what it took. |
| `airsplice-midi` | MIDI in and out through CoreMIDI, the ALSA sequencer and WinMM: every input listened to, outputs by name, a virtual source. |
| `airsplice-omt` | OMT (Open Media Transport): sending, receiving, discovery and the VMX codec's planes, encoder and decoder. A sender keeps 64 connections at most and closes one that asks for nothing within 10 seconds. |
| `airsplice-package` | Draws an app's icons from its `assets/icon.svg` and packages a release: a macOS app bundle, or a Linux `bin` and `share` tree with a desktop entry. Each tool's `xtask` calls it with its own names. |
| `airsplice-remote` | Remote control messages: OSC read and written, MIDI Show Control read and written from text. |
| `airsplice-syphon` | Syphon on macOS without the Syphon framework: a server and a client. |
| `airsplice-spout` | Spout 2 on Windows without the Spout SDK: a sender, a receiver and the list of senders. Its errors are its own type. |
| `airsplice-ui` | What the apps' windows share, on GPUI: the palette, the icons, the small components, and covering a screen with an output. |

`vendor` holds patched copies of other people's crates, each with a
`PATCHED.md` saying what was changed and why:

| Crate | Why |
|---|---|
| `xattr` | Every tool with a window needs it on Linux. |
| `gpui` | Draws 4:2:0 video on the GPU on Linux; stock GPUI does so only on macOS. Every tool is built on this copy. |
| `blade-graphics` | Lets GPUI import a hardware decoder's buffers. |

A tool takes them in its `[patch.crates-io]`:

```toml
gpui = { git = "https://github.com/airsplice/common", tag = "v0.3.0" }
blade-graphics = { git = "https://github.com/airsplice/common", tag = "v0.3.0" }
xattr = { git = "https://github.com/airsplice/common", tag = "v0.3.0" }
```

## Using a crate

A tool names the crate and a tag of this repository:

```toml
[dependencies]
airsplice-file = { git = "https://github.com/airsplice/common", tag = "v0.1.0" }

[patch.crates-io]
xattr = { git = "https://github.com/airsplice/common", tag = "v0.1.0" }
```

Every crate a tool takes from here should name the same tag, so they are
built from one commit.

## Changing a crate and a tool together

To try a change here in a tool before it is tagged, check this repository
out beside the tool and tell Cargo to use it, in the tool's
`.cargo/config.toml` (which is not committed):

```toml
[patch."https://github.com/airsplice/common"]
airsplice-dmx = { path = "../common/crates/dmx" }
airsplice-file = { path = "../common/crates/file" }
airsplice-omt = { path = "../common/crates/omt" }
```

Then, once the change is merged here:

1. Tag it: `git tag v0.1.1 && git push origin v0.1.1`.
2. In each tool that wants it, change the tag in `Cargo.toml` and run
   `cargo update -p airsplice-file` (or whichever crates it takes).

A change that breaks a tool's use of a crate takes a new minor version
(`v0.2.0`); one that does not takes a new patch version.

## What 0.2.0 changes for a tool

A tool that moves to 0.2.0:

- `airsplice-omt`: `discovery`, `receiver` and `sender` are no longer
  public modules; use `airsplice_omt::{Discovery, Source, Receiver,
  Received, Sender, Image}`. `SERVICE`, `host`, the frame builders in
  `wire` and the bit writer in `vmx` are private.
- `airsplice-spout`: `Spout::start`, `Spout::send`, `Receiver::connect`
  and `Receiver::receive` return `airsplice_spout::Result`.
- `airsplice-syphon`: the `ffi` module is private.
- `airsplice-file`: `store::Store` is new, as is
  `airsplice_fixture::Destination::problem`.

## What 0.2.1 adds

`airsplice-file` only, and nothing a tool on 0.2.0 has to change:

- `Store::private()`: the file, and the temporary file a write goes
  through, are readable by this user alone (Unix mode 0600). For a kept
  file that holds keys.
- `Store::load_with` hands a file that is JSON but not an object (a bare
  list, from before these files had versions) to the reader as version 1,
  where it used to set it aside.

## What 0.3.0 adds

- `airsplice-package`, which replaces the copy of `xtask/src/package.rs`
  each tool carried.
- `vendor/gpui` and `vendor/blade-graphics`, moved here from Player so
  that every tool is built on the same GPUI.
- `airsplice-omt`: `Receiver::connect_planes` hands pictures over as the
  planes they were decoded to (`Received::Planes`), for a receiver that
  draws planes. `Received` has that new variant, so a `match` on it needs
  an arm for it.
- `airsplice-file`: `Store::keyed` keeps the store's version under a key
  other than `version`, for a document that may have a `version` of its
  own.

## The fixture library

```sh
cargo run -p airsplice-fixture --example ofl            # download and convert
cargo run -p airsplice-fixture --example ofl -- --from download.ofl
```

downloads the Open Fixture Library (or reads a downloaded bundle) and
converts it into `crates/fixture/library/ofl.json.z`, the fixture types
Lighting ships with; it reports any mode it could not convert. The same
download always gives the same file.

## Building and testing

```
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Syphon's code only builds on macOS and Spout's only on Windows; elsewhere
those crates are empty.

## Syphon's time limits

`Server::start` gives an error if the server has not opened its port and
announced itself within 2 seconds. A message to a client waits 1 second at
most for the client to take it. A client that misses that skips the frame
and stays connected; a new surface (a change of size) is offered again
until it takes it. Stopping a server can take up to 2 seconds for each
client that is not taking messages.

## License

Apache-2.0. See `LICENSE` and `NOTICE`.
