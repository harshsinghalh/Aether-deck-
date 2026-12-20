#![cfg_attr(windows, windows_subsystem = "windows")]
#![forbid(unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Native source picker for the AetherDeck Windows host. No network listener until consent.
use aether_capture_win::Mode;
use std::{
    io,
    net::{IpAddr, Ipv4Addr},
};
#[cfg(any(windows, test))]
mod importer;
const RATES: [u32; 4] = [60, 90, 120, 144];

fn valid_mode(width: u32, height: u32, hz: u32) -> bool {
    RATES.contains(&hz)
        && Mode {
            width,
            height,
            hz,
            bitrate: 18_000_000,
        }
        .supported()
}

fn networks() -> io::Result<Vec<(Ipv4Addr, String)>> {
    let mut ips: Vec<_> = if_addrs::get_if_addrs()?
        .into_iter()
        .filter_map(|a| match a.ip() {
            IpAddr::V4(ip) if a.is_oper_up() && ip.is_private() => Some((ip, a.name)),
            _ => None,
        })
        .collect();
    ips.sort();
    ips.dedup_by_key(|v| v.0);
    Ok(ips)
}

#[cfg(any(windows, test))]
fn command(ip: Ipv4Addr, hwnd: isize, pid: u32, size: (u32, u32), hz: u32) -> io::Result<String> {
    let (width, height) = size;
    if !ip.is_private() || hwnd == 0 || pid == 0 || !valid_mode(width, height, hz) {
        return Err(io::Error::other(
            "Invalid private address, window or media mode.",
        ));
    }
    Ok(format!(
        "aether-host-daemon.exe stream {ip} {hwnd} {pid} {width} {height} {hz}"
    ))
}

#[cfg(all(test, not(windows)))]
#[path = "native/editor/geometry.rs"]
mod editor_geometry;
#[cfg(windows)]
mod native;
#[cfg(windows)]
fn main() {
    if let Err(error) = native::run() {
        native::fatal(&error.to_string());
    }
}

/// A portable diagnostic for checking interface and mode eligibility without a Windows host.
#[cfg(not(windows))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [width, height, rate] = args.as_slice() {
        if !valid_mode(width.parse()?, height.parse()?, rate.parse()?) {
            return Err("Unsupported capture mode".into());
        }
        println!("Supported dimensions and refresh rate");
    } else if !args.is_empty() {
        return Err("Usage: aether-host-ui [WIDTH HEIGHT RATE]".into());
    }
    println!("Windows is required for capture. Eligible private IPv4 interfaces on this computer");
    for (ip, name) in networks()? {
        println!("{ip}    {name}")
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_modes_only() {
        for rate in RATES {
            assert!(valid_mode(1920, 1080, rate))
        }
        for (x, y, hz) in [
            (1919, 1080, 60),
            (0, 720, 120),
            (8194, 2160, 144),
            (1280, 720, 75),
        ] {
            assert!(!valid_mode(x, y, hz))
        }
    }
    #[test]
    fn refuse_public_ips_and_missing_handles() {
        for ip in [
            Ipv4Addr::UNSPECIFIED,
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::new(8, 8, 8, 8),
            Ipv4Addr::new(169, 254, 2, 3),
        ] {
            assert!(command(ip, 123, 4, (1920, 1080), 120).is_err());
        }
        let lan = Ipv4Addr::new(192, 168, 1, 55);
        assert!(command(lan, 0, 124, (1280, 720), 60).is_err());
        assert!(command(lan, 1, 0, (1280, 720), 60).is_err());
        assert_eq!(
            command(lan, 33, 124, (1280, 720), 60).as_deref().ok(),
            Some("aether-host-daemon.exe stream 192.168.1.55 33 124 1280 720 60")
        );
    }
}
