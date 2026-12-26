# airsplice-dmx

DMX512 on the network as bytes: Art-Net's ArtDmx packets and sACN's (ANSI
E1.31) data packets. It builds them (Lighting sends them) and reads them
(Player and the system test receive them). It has no sockets, no threads
and no dependencies; the tools bring their own.

```rust
use airsplice_dmx::{SacnSource, artnet, parse_artnet, parse_sacn, sacn};

let mut slots = [0u8; 512];
slots[0] = 255;

// Art-Net numbers universes from 0, sACN from 1.
let packet = artnet(0, 1, &slots);
assert_eq!(parse_artnet(&packet).unwrap().slots[0], 255);

let source = SacnSource { cid: *b"my-console-cid!!", name: "My console", priority: 100 };
let packet = sacn(&source, 1, 1, &slots, false);
assert_eq!(parse_sacn(&packet).unwrap().number, 1);
```

- `ARTNET_PORT`, `SACN_PORT` and `sacn_group(universe)`, the multicast
  group a receiver joins.
- `artnet` and `sacn` build a packet of 512 slots. The sender chooses the
  sACN component id, name and priority (`SacnSource`), and whether the
  packet tells receivers its stream has ended.
- `parse_artnet` and `parse_sacn` read one packet into a `Universe`, or
  `None` for anything that is not levels: other Art-Net opcodes, sACN sync
  and discovery, preview data, terminated streams, other start codes.
- `Sources` picks which sACN source a receiver follows: the highest
  priority one heard lately.
