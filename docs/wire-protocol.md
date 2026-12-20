# AetherDeck v1 interoperability contract

The client and host support little-endian targets. Every inner packet starts with the same 20 bytes, without native padding or alignment assumptions. Oversize packets, leftover bytes, unknown versions, flags or types and inconsistent delivery classes are errors. The parser borrows the entire packet. A producer may write directly into the payload slice returned by PacketHeader::write.

| Byte | Width | Meaning |
|---|---:|---|
| 0 | 2 | Magic 0xAE7D, wire bytes 7D AE |
| 2 | 1 | Version 1 |
| 3 | 1 | Channel |
| 4 | 2 | Flags, keyframe 1, end of frame 2, reliable 4, spectator allowed 8 |
| 6 | 4 | Unsigned per-channel serial |
| 10 | 8 | Monotonic presentation or event time in microseconds |
| 18 | 2 | Payload bytes, maximum 1,180 |

| Channel in hex | Traffic | Delivery | Legal flag bits |
|---|---|---|---|
| 01 | Video slice | Datagram | 1, 2, 8 |
| 02 | Video parity | Datagram | 1, 2, 8 |
| 03 | Opus | Datagram | 8 |
| 10 | Touch | Reliable for any transition, datagram for pure move | 4 |
| 11 | Controller | Reliable edges or datagram axes | 4 |
| 12 | Gyroscope | Datagram | None |
| 20, 21 | Clock ping, pong | Datagram | None |
| 30 | Control | Reliable | 4 required |

## Touch

A payload holds one to ten consecutive records. Count is length divided by eight. Each record contains u8 id (0 through 9), u8 action (down 0, move 1, up 2, cancel 3), u16 x, u16 y, u8 pressure and u8 contact radius. Coordinates cover the inclusive range 0–65535. For an extent of n pixels, round coordinate times (n − 1) divided by 65535 and add the origin. Reject zero extents. A cancel stands alone and releases all contacts. Duplicate IDs invalidate the whole batch. Process entries in wire order. A down needs a free slot, an up or move needs an active slot. Apply the entire batch atomically.

Use the reliable stream for every transition and process these in order, independently of the datagram watermark. Discard stale motion across a transition so a reused ID cannot move a newer finger. A positive serial delta modulo 2³² smaller than 2³¹ advances the watermark. Duplicate, older, and half-range deltas fail. Each channel and session has its own watermark. Preserve a bounded reorder window for FEC before applying playout deadlines.

Track input liveness by local receipt time. On disconnect, injection failure, or a gap over 150,000 µs while contacts remain active, release all OS contacts and clear state. A held finger requires periodic refresh even when stationary. Never let a remote timestamp extend that deadline.

Golden vector for sequence 0x01020304, one reliable down, id 1, x 0x1122, y 0xEEFF, pressure 45, radius 63

    7d ae 01 10 04 00 04 03 02 01 02 03 04 05 06 07 08 09 08 00 01 00 22 11 ff ee 2d 3f

## Trust and delivery

Pairing and key agreement precede application traffic. The host displays a single-use 102-byte binary challenge. In order it carries 41 44 50 01, 16 network-order address bytes (IPv4 mapped to IPv6), a two-byte big-endian port, 32-byte X25519 public key, 32-byte SHA-256 certificate fingerprint and 16 random secret bytes. Never log the challenge. Pin the certificate before PAKE. Use a reliable channel for the 97, 97 and 32 byte SPAKE2+ messages and verify the six hexadecimal SAS characters out of band. Bind Noise IKpsk2 to the current TLS exporter with label `AetherDeck/1 Noise`. The Noise request and response are 96 and 80 bytes. Disable early data.

A sealed record contains a 4-byte epoch, 8-byte sequence (both big endian), 16-byte detached tag, and the encrypted inner packet. This is distinct from the application serial. A datagram carries one record. A stream record has a two-byte big-endian sealed length before it. Reject lengths outside 48–1228 before allocating. The 1,180-byte limit is a ceiling. Subtract 48 from the current QUIC datagram capacity and cap payloads at the lesser value. Authenticate before parsing or dispatching. Treat a failed reliable edge as a disconnect and cancel input.

Only the handshake can advance Disconnected → Pairing → Authenticated. Start enters Streaming and pause returns to Authenticated. Close is terminal and idempotent. Only control is legal in Authenticated. Authorize using the peer's authenticated role. A host supplies media, a player supplies input and a spectator can send no application packets. Fan-out requires Streaming plus an explicitly shareable media packet. A session close destroys watermarks, pairing intermediates, queues and keys.

## Clocks

For local t0 and t3 and remote t1 and t2, RTT = (t3 − t0) − (t2 − t1). Remote offset = ((t1 − t0) + (t2 − t3)) / 2. Ignore negative delays or overflow. The clock selects the least delayed sample from the last sixteen. This does not measure physical scanout or prove symmetric paths.

## Direct LAN player profile

After key confirmation the host sends the video mode on reliable Control serial 1, or serial 2 when a game profile precedes it. Its eight-byte payload is 0x03, a codec byte, then width, height and frame rate as three little-endian u16 values. Accept even dimensions in 2–8192 and rates 60, 90, 120 or 144. The parser reserves codec IDs 1–3. The live host sends AVC (1) at a target of 18 Mbit/s. After playback setup the player selects the video transport by sending one reliable Control byte. Use 0x04 for direct video or 0x06 for Reed–Solomon protection. The bundled Android client selects 0x06. The host rejects unknown choices before starting capture. A player can request a new keyframe with 0x05.

Each original VideoSlice begins its payload with a zero-based little-endian u16 index and a little-endian u16 fragment count. The direct profile uses a 1,000-byte fragment size. The protected profile uses 998 bytes to leave room for an original packet length and header in a 1,024-byte shard. Only the last fragment may be shorter, and it must be nonempty. Fragments share the access unit timestamp, count and KEY_FRAME bit. Only the last index carries END_OF_FRAME. Cap each assembled access unit at 524,288 bytes. Allow reordering within the current unit and drop unfinished older units when newer timestamps arrive. Never feed a partial access unit to the decoder. AudioOpus datagrams carry one 5 ms compressed packet at 48 kHz stereo. Video and audio have independent application serials.

Down, up and cancel transitions use the reliable path. Coalescible moves can use datagrams. Close the input path and cancel contacts on disconnect. Spectator packets use a separate authorization and delivery path.

## Protected video

Use the [v1 FEC envelope](../crates/aether-transport/README.md) only after explicit selection. A group contains up to 24 consecutive originals from one access unit and up to eight recovery packets. Every group except the last carries 24 originals. Each outer datagram is separately authenticated. Use a fresh outer sequence for every shard, with independent inner packet serials. All timestamps in a group must agree. The receiver accepts reordered shards for the latest timestamp and releases each reconstructed group as soon as possible. Hold at most 22 groups for a 512 KiB unit. Arrival of a newer timestamp expires incomplete older work. Ignore duplicates of released groups. Reject invalid sizes and mismatched inner timestamps before publication.

## PC-authored game controls

The host may send one reliable Control payload with opcode 0x07 immediately before video configuration and further revisions during playback. With no saved profile the original startup sequence is unchanged. Both endpoints must support profile sync when a profile is selected. Neither application needs a new packet header type.

| Payload offset | Meaning |
|---|---|
| 0–1 | Opcode 7, schema version 1 |
| 2–5 | Positive u32 little-endian profile revision scoped to this package |
| 6 | Layout 0 direct, 1 battle, 2 minimal, 3 claw |
| 7–9 | Integer percentages for size 75–120, opacity 35–100 and deadzone 0–50 |
| 10 | Package byte count N, 3–128 |
| 11 through 10+N | ASCII package ID with at least two dot-separated segments. Each segment starts with a letter and continues with letters, digits or underscores. |
| 11+N onward | Nine 17-byte control slots ordered Stick, Y, B, A, X, L2, L1, R1, R2 |

Each enabled slot starts with 1, then normalized X and Y as little-endian u16 values and up to 12 printable ASCII key-label bytes padded on the right with zeros. An unused slot consists of 17 zero bytes. No strings are interpreted as commands. The packet must have exactly 164+N payload bytes. The host binds the session to one package. The phone rejects invalid snapshots, non-increasing revisions and package changes. Users must pair again to switch games.

The UI cancels active contacts before swapping targets. The phone sends reliable Control 0x08 followed by the applied little-endian u32 revision. Wait for the exact pending receipt before sending another revision. Coalesce intermediate saves and retain the newest snapshot. The player's decoder-ready record precedes the first profile receipt. The host reads only the selected package's complete snapshot on a blocking worker. The spectator path cannot forward Control.
