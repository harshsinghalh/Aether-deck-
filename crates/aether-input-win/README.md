# Host input routes

Use one `TouchSession` per authenticated player. Supply a role from connection authorization and pass complete v1 packets. Never obtain the role from the packet itself. See [guest setup](../../guest-agent/aether-touch-daemon/README.md) for the emulator path.

## Windows fallback

`ForegroundWindow::connect(hwnd, pid)` requires a user-selected foreground window and a per-monitor DPI-aware caller. The adapter maps normalized coordinates into the current client rectangle, including virtual monitors with negative origins. It checks the foreground handle, process ID and top-level hit window before sending an active frame. UP uses the last accepted pixel as required by USER32. A lost target, failed injection, invalid reliable edge or timeout closes the route. A complete touch CANCEL releases the contacts and permits a new gesture.

Win32 touch input is system-wide. The focus and hit tests limit accidental redirection, but they cannot make a desktop input operation atomic with a focus change. Use the emulator path for a background guest. No driver or power setting changes are performed here.

## Controller mapping

`Gamepad` takes XInput button bits, signed stick axes with positive Y pointing up, and two unsigned triggers. `Gamepad::with_gyro` adds orientation-corrected angular velocity to right-stick aim, applying a radial noise floor and saturating each output. It returns a report without changing the original. Always start from the current physical or HUD report to prevent accumulated drift.

`VirtualPad::xbox` and `VirtualPad::dualshock` require an existing ViGEmBus installation. The upstream DualShock 4 implementation is experimental. `update` requires an authorized player, streaming state and the selected foreground window. Release or drop the pad on focus loss, pause, input inactivity, connection loss and exit. The driver exposes a system-wide controller, so a focused process cannot be guaranteed exclusive access. These are typed report adapters. They do not define an additional network packet layout.

## Verification limits

Rust tests exercise touch ordering, cancellation, the independent host timer, coordinate bounds, role rejection, local link framing and controller math without driving a desktop. Windows compilation validates FFI types. Physical verification requires a consenting user, a local Windows test machine with a designated target window and a compatible emulator or controller driver. Confirm the game receives each edge, that a focus change releases input, and that a disconnected guest receives CANCEL. Use synchronized endpoint captures to measure the touch latency budget.
