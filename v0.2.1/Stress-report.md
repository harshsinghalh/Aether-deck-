# AetherDeck 0.2.1 stress report

[Source revision](https://github.com/harshsinghalh/Aether-deck-/tree/708b352e326b7e5d89c9459fde155b3640a9f354) · [Native checks](https://github.com/harshsinghalh/Aether-deck-/actions/runs/50654185319)

## Android

The [0.2.0 APK on Android 15](https://github.com/harshsinghalh/Aether-deck-/actions/runs/50653770688/job/156300995155) installed, then crashed in MainActivity.onCreate. PhoneWindow tried to access the window insets controller while its decor view was null. This matches the reported symptom. The preview attaches the screen before requesting immersive display mode and waits for window focus. It retains the Android coroutine provider files and reports native loading failures during pairing.

The signed preview passed on [Android 11](https://github.com/harshsinghalh/Aether-deck-/actions/runs/50653709782/job/156300813712) and [Android 15](https://github.com/harshsinghalh/Aether-deck-/actions/runs/50654392894/job/156302885273). Each run performed 35 cold starts, 35 returns from Home, eight camera-screen open/back cycles, 2,000 seeded Android Monkey events and a final relaunch. Checks included process existence, window focus, the home title and scan button, camera-screen text and the crash log. The tests used Google APIs emulators with ARM translation. They did not scan a real pairing code or test a physical camera.

Earlier runner attempts exposed emulator setup issues, including AVD discovery, a system launcher stall and a first-run navigation prompt. The successful tests used the same APK, with the virtual device setup and navigation handling corrected.

The ARM64 APK uses a disposable test certificate. Its SHA-256 certificate fingerprint is `87494692b74fe8f46668ec46f1f2826157b4a5f1a775db654cdb07f9536b2e92`. Android v3 signature and native library alignment checks passed. The preview package is `dev.aetherdeck.preview021`. Open **AetherDeck 0.2.1** after installation. Existing installs can remain in place.

## Windows

The [Windows runner](https://github.com/harshsinghalh/Aether-deck-/actions/runs/50653709782/job/156300813973) verified the installer checksum and installed it three times. All eight payload files matched their hashes on each pass. The launcher opened, responded with the expected window title and closed cleanly 50 times. The host enumerated windows in 200 separate processes. The installer uses the current Windows account and is unsigned.

The [native Windows test job](https://github.com/harshsinghalh/Aether-deck-/actions/runs/50653329021/job/156299598142) passed the session lifecycle test that previously failed with error 1453. The added regression exercises 64 rounds with 128 isolated allocations and a 2 MiB frame each round. Windows now requests a bounded working set after a quota error and retries the lock. If the system still denies the lock, setup fails safely.

## Controls on the JVM

Using the app's Kotlin control map, profile parser, spring and HUD composition code, 1,000 consecutive test rounds passed with a 128 MiB Java heap limit. The rounds checked 15,000 control layouts, 144,000 layer transitions, 17,280,000 unchanged updates, and disposal after each run. This is a host JVM test. It measures neither phone rendering speed nor peak memory on Android.

## Synthetic stress on Linux

| Test | Measurement |
| --- | --- |
| Repeated sessions | 100 fresh player and host test cycles. Each includes encrypted transport, a player integration test, packet loss and a synthetic video loopback. |
| Video and touch | 12,000 decoded 1920 × 1080 H.264 frames, 92,600 video datagrams, 12,000 ten-contact batches. All video bytes matched and all contacts released. |
| Scheduling | 155 of 12,000 frame deadlines missed at the 120 Hz target. The worst 120-frame run missed 28. Concurrent build work shared this host. |
| Short loss test | A fixed 64-block drop and shuffle pattern repeated 100 times. 8,700 original shards repaired. All 6,400 blocks recovered. |
| Sustained loss test | Out of 950,272 datagrams, 47,450 were dropped at a configured 5% loss rate. 39,001 original shards were restored. 32,691 of 32,768 blocks recovered with byte checks. All 77 missing blocks had fewer surviving packets than the recovery threshold. |
| Protocol | Two property tests ran with 65,536 cases each, plus 25,600 single-byte substitutions. All three tests passed. |

The repeated sessions use reset test processes. They do not measure sustained device temperatures or game performance. The sustained loss test used one encrypted loopback session and exercised a local UDP port change after the transfer. Transfer deadlines exclude encoding, decoding, input injection and physical scanout.

## Remaining device checks

A physical ARM64 phone and Windows 11 gaming PC still need to be paired. Test camera scanning of a real QR, permissions, hardware capture and decoding, audio sync, game control mapping and emulator compatibility on the intended devices. The packaged tests do not establish physical latency, 120 Hz performance or uninterrupted Wi-Fi and USB switching.

See [QA commands](https://github.com/harshsinghalh/Aether-deck-/blob/a59cbc1939f50585fb263e1f8785dc6f0de89ae9/tools/qa/README.md) and [game controls](https://github.com/harshsinghalh/Aether-deck-/blob/708b352e326b7e5d89c9459fde155b3640a9f354/docs/game-controls.md). Verify the downloads using SHA256SUMS.txt.
