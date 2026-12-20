//! Verify DNS-SD on loopback without advertising to the LAN.
use aether_transport::{advertise, discover};
use std::{net::UdpSocket, time::Duration};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let socket = UdpSocket::bind("127.0.0.1:0")?;
    let addr = socket.local_addr()?;
    let guard = advertise(addr)?;
    let hosts = discover(addr.ip(), Duration::from_secs(3))?;
    if !hosts.iter().any(|h| h.address == addr) {
        return Err("loopback multicast unavailable".into());
    }
    drop(guard);
    println!("Verified scoped loopback DNS-SD announcement and discovery.");
    Ok(())
}
