# ADR 2 · Platform constraints and consent

A sleeping S3 host cannot run the game. Only an awake machine with a validated display path can stream. Do not change the lid policy without explicit opt-in, AC power, working temperature and battery telemetry, and an independent recovery process. Keep a recovery journal of the scheme GUID and old indices only. Do not override an administrator's policy or later user edits. If any precondition fails, leave the policy alone.

ADB reverse forwards streams. It does not expose an IP path for QUIC datagrams. Native QUIC migration needs USB networking with routable endpoints and path validation. An ADB stream adapter would need its own framing, congestion and reconnect behavior. Measure handover on hardware before claiming a time bound.

A QR certificate hash cannot silently override a browser's HTTPS trust checks. A WebTransport certificate hash can constrain a transport opened from an already trusted secure context. A zero-install browser path still needs a trusted origin or explicit local trust setup. Do not disable certificate validation, install roots silently or claim universal television support.

StrongBox, TPM, vendor drivers, hardware codecs, 120 Hz surfaces and virtual monitors require capability checks. Do not replace an unavailable privacy feature with whole-desktop capture, an unlocked buffer, or software readback. If a mode cannot be provided safely, expose its unavailability.
