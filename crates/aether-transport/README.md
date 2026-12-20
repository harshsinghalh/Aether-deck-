# Local transport

## Pairing

Bind `Host::bind` to a selected private interface with port zero. Get the assigned socket address from `host.local_addr()?`. While showing the binary pairing QR, keep the guard returned by `advertise(addr)?` alive. The DNS-SD advertisement on `_aetherdeck._udp.local.` includes only a generated name based on the port, an explicit local address and port, and protocol version. A goodbye is requested on drop and the records have 15-second TTLs. Browse with `discover(interface, timeout)` on a worker thread. Never grant trust based on a discovery result.

Call `host.accept()` and, from the other device, `connect(bind_addr, qr)`. The advertised IP, port and certificate pin come from the QR. WebPKI verifies the pinned ephemeral certificate, the AetherDeck local SAN, validity, usage and TLS signature. ALPN is `aetherdeck/1` on TLS 1.3 with no resumption, early data or external roots. The server prefers AES-256 or ChaCha20 for traffic. QUIC requires AES-128 support for Initial packets. The application record layer always uses ChaCha20-Poly1305. See the repository threat model for the separate SPAKE2+ and Noise key agreements.

Display each pending peer's SAS and pass the six characters observed on the other physical device to `confirm`. The first two sealed ordered records are Control with sequence and timestamp zero and a one-byte payload. A handheld sends 01, a host acknowledges with 02. Media is enabled only after this completes. The diagnostic `loopback_pair` creates both endpoints on 127.0.0.1 and compares the codes inside that process exclusively for local tests.

## Runtime

Submit complete v1 packets. Pure motion, gyro, audio, clock and video records use datagrams. Use the ordered stream for control and input transitions. These use independent keys and replay windows. The receiver filters stale motion without advancing the ordered transitions watermark. Return errors to session supervision. Close and cancel input on ordered channel failure. Both `recv_next` and `recv_reliable` retain partial frames across task cancellation. Cancelling a partially completed reliable write closes the connection.

Each direction uses one ordered control stream plus datagrams. A single owner drives the peer. Retransmission queues, TLS and kernel buffers can contain ciphertext or protocol data outside the application's page lock. Retained application records and plaintext outputs use isolated locked allocations. Per-packet lock and allocation overhead still needs measurement on each target.

The client can rebind its UDP socket to an approved interface with a route to the same host. Verify the active path with an authenticated probe before declaring migration successful. ADB reverse is a TCP tunnel and cannot itself carry this native UDP migration. Automatic interface detection, device-specific Wi-Fi Direct setup and physical USB handover remain integration work.

## Optional FEC payload v1

Both ends must agree to use this envelope. Never infer the format from H.264 bytes. The first 20 bytes of the 1,052-byte packet follow the normal v1 layout. All originals have type VideoSlice and all recovery packets have type VideoFec. Each packet carries a 1,032-byte payload. Flags are zero, the sequence is the block's first sequence plus the shard index modulo 2³², and the timestamp matches the first source packet. Only the original decoded packet determines media flags and spectator permissions.

| Payload byte | Field |
|---|---|
| 0–3 | First outer sequence, little endian |
| 4 | Data count K, 1–24 |
| 5 | Parity count R, 1–8 |
| 6 | Index in 0 through K + R − 1 |
| 7 | Format version, 1 |
| 8–1031 | 1,024-byte systematic or recovery shard |

An original shard contains a two-byte little-endian packet length, the full original v1 VideoSlice of up to 1,022 bytes, and zero padding. Pass a recent loss estimate in parts per thousand to `Block::encode`. Send each `wire` through the authenticated QUIC datagram path. Initialize `Block::receive` from any received shard. Insert only authenticated same-block records. Duplicates with different bytes are errors. Once K distinct shards arrive, `recover` restores missing originals. Discard expired blocks at the playout deadline. The video profile uses VideoEncoder and VideoReceiver to group 998-byte fragments, bound receiver memory and discard older timestamps. The host updates its loss estimate after at least 128 new QUIC path packets, using the larger of the recent rate and half its prior estimate. Counter resets clear the estimate. It sends one parity packet on a clean link and increases redundancy with observed loss. The player selects this protection explicitly with Control 0x06. No audio, control or input records are placed in parity groups.

The implementation derives Reed-Solomon coefficients from public unit vectors and applies them in locked memory via the library's selected SIMD engine. It tests parity byte-for-byte against the library's reference encoding on generated data. No media is passed to the library's heap-backed matrix builder.

## Verification

Run these from the workspace root.

```sh
cargo test -p aether-transport -p aether-spectator-sfu -p net-chaos
cargo run -p aether-transport --example discover
cargo run -p net-chaos
```

The browse example requires multicast on loopback. The chaos harness injects a reproducible random discard and permutation before QUIC submission, verifies all reconstructed bytes and rebinds a local UDP port without replacing the Noise session. These measurements cover local transport, independently of video playout and device networking.
