#![forbid(unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use aether_host_daemon::Result;
#[cfg(windows)]
mod stream;

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    match args.first().map(String::as_str) {
        Some("devices") if args.len() == 2 => {
            for dev in aether_emulator_bridge::adb_devices(args[1].as_ref())? {
                println!("{}", dev.serial)
            }
        }
        Some("discover") if args.len() == 2 => {
            for host in
                aether_transport::discover(args[1].parse()?, std::time::Duration::from_secs(3))?
            {
                println!("{}  {}", host.name.escape_default(), host.address)
            }
        }
        #[cfg(windows)]
        Some("windows") => stream::list()?,
        #[cfg(windows)]
        Some("stream") => stream::run(&args[1..]).await?,
        Some("--help") | None => println!(
            "AetherDeck local host\n  devices ABSOLUTE_ADB_PATH\n  discover LOCAL_IP\nWindows only\n  windows\n  stream LOCAL_IP HWND PID WIDTH HEIGHT FPS [ADB_PATH EMULATOR_SERIAL GUEST_DEX] [--profile PACKAGE]"
        ),
        _ => return Err("Invalid arguments or unsupported platform. Use --help.".into()),
    }
    Ok(())
}
