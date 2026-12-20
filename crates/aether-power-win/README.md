# PowerGuard operating limits

Away mode is a session-scoped power request. `AwayMode::acquire` requests system and away-mode availability. The display is free to turn off according to Windows policy. A suspended S3 computer cannot stream.

## Optional AC lid override

This capability is opt-in and must be disabled by default. Only expose it after local approval, positive hardware identification and confirmation that closed-lid use is safe for this laptop. The application must authenticate the user and authorize the specific operation before calling the library. Do not run the watchdog manually.

- Install `aether-lid-watchdog.exe` in the trusted host executable directory. On a dedicated worker call `Clamshell::start(Consent::AllowTemporaryAcLidOverride, policy)` after approval. The child runs as the same user. No elevation or driver installation is requested.
- The host and independent child compare a volatile 18-byte snapshot of the active GUID and AC/DC indices. The child checks access, AC line, battery, Windows ACPI thermal zones via PDH and NVIDIA temperatures via the system NVML DLL. Missing or invalid sensors, a changed scheme, or an existing lease block activation. Firmware thermal zones do not guarantee a CPU die reading. AMD-only machines are unsupported for this override.
- Call `pulse` every two seconds while the stream remains active. The child requests away mode and changes only the captured scheme's AC lid action. A warm response requires the host to warn the user and throttle frame rate and bitrate. At 95 °C or on missing telemetry, AC loss or disconnection, release the session. Stop immediately on errors. The explicit `stop` method reports restoration errors.
- The watchdog attempts restoration on EOF, a missed four-second heartbeat deadline, critical temperature, stop, or error. The parent has a second copy of the snapshot for child failure. Restoration avoids resetting a later nonzero AC choice and never writes DC or intentionally reactivates a prior plan.

Power policy changes are not atomic with external Windows actions. No guarantee covers power failure, simultaneous termination of both processes, a sensor driver hang, a new administrative restriction, or another process changing a setting to the same value. No persistent recovery agent is installed. A human operator must validate policy restoration on each model before enabling this feature. No policy was changed during Linux cross-compilation.

## Required hardware checks

Record the active plan and AC/DC values. Verify that default streaming leaves them untouched. On authorized hardware test clean stop, parent termination, child termination, AC unplug, an external scheme change and a later user edit separately. Confirm release with Windows power request diagnostics and compare the original plan's lid indices after each run. Keep ventilation unobstructed and use instrumented fault injection for critical temperature tests.
