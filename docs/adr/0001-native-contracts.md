# ADR 1 · Native boundaries and timing

The v1 packet header and touch records are the only packed structures. Little endian matches the target processors. The zero-copy Rust views reject incompatible platforms at compile time. Validate delivery and role separately from the byte parser. The latter cannot determine the actual QUIC channel or authenticate a sender.

The control surface lives in `crates/aether-android-core/src/aetherdeck.udl`. It declares request IDs for single-use verification bound to the purpose, peer, session and subject. ID zero is reserved for operations that need no elevated authorization. A biometric success boolean is never a proof. Only a valid signature over a fresh challenge may authorize a protected action. Consume a grant once. Verify device identity separately from the temporary pairing key. The observer subscription maps to a Kotlin callbackFlow with unsubscribe in awaitClose. Secret byte arrays at language boundaries must be short lived and scrubbed by their owners.

The NDK ABI in `crates/aether-android-core/include/aether_jni.h` uses JNI's mandatory class argument, signed status codes, interleaved stereo i16 PCM and a 16-byte metadata record. A single producer owns each data plane. Buffer lifetime ends at return. The video unit is compressed data. Decoded pixels belong to the codec surface and must not enter Rust or Kotlin. The FFI size and offset assertions apply to C, C++ and Rust.

Host-only compilation cannot establish Android render timing, hardware-backed identity, Windows process isolation or graphics acceleration. Measure those on the target machines.
