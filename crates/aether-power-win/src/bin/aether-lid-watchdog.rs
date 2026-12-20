#![forbid(unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
fn main() -> std::io::Result<()> {
    #[cfg(windows)]
    {
        aether_power_win::run_watchdog()
    }
    #[cfg(not(windows))]
    {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "AC lid control requires Windows",
        ))
    }
}
