//! A pairing may bind one game, with one pending PC revision at a time.
//! No file or emulator operation runs on the QUIC media task.
use crate::{Result, Sender, configure_at};
use aether_proto::{
    HEADER_LEN, Packet, PacketHeader, PacketType, RELIABLE,
    media::VideoMode,
    profile::{APPLIED, MAX_BYTES, Profile, valid_package},
};
use aether_transport::Peer;
use std::time::Duration;
use tokio::sync::watch;

pub struct ControlSync {
    package: Option<String>,
    serial: u32,
    sent: u32,
    confirmed: u32,
}
impl ControlSync {
    pub fn new(package: Option<&str>) -> Result<Self> {
        if package.is_some_and(|p| !valid_package(p)) {
            return Err("Invalid game package".into());
        }
        Ok(Self {
            package: package.map(str::to_owned),
            serial: 1,
            sent: 0,
            confirmed: 0,
        })
    }
    pub fn pending(&self) -> bool {
        self.sent != self.confirmed
    }
    pub async fn send(&mut self, peer: &mut Peer, p: &Profile) -> Result<()> {
        if self.pending() || p.revision <= self.sent || self.package.as_ref() != Some(&p.package) {
            return Err("Unexpected game or revision".into());
        }
        let payload = p.encode()?;
        let mut record = [0; HEADER_LEN + MAX_BYTES];
        PacketHeader::new(PacketType::Control, RELIABLE, self.serial, 0, payload.len())?
            .write(&mut record)?
            .copy_from_slice(&payload);
        peer.send_reliable(&record[..HEADER_LEN + payload.len()])
            .await?;
        self.serial = self.serial.wrapping_add(1);
        self.sent = p.revision;
        Ok(())
    }
    pub async fn configure(&mut self, peer: &mut Peer, mode: VideoMode) -> Result<Sender> {
        let sender = configure_at(peer, mode, self.serial).await?;
        self.serial = self.serial.wrapping_add(1);
        Ok(sender)
    }
    pub fn acknowledge(&mut self, packet: Packet<'_>) -> Result<u32> {
        let [APPLIED, a, b, c, d] = *packet.payload() else {
            return Err("Invalid game profile receipt".into());
        };
        let rev = u32::from_le_bytes([a, b, c, d]);
        if packet.kind() != PacketType::Control
            || !packet.reliable()
            || !self.pending()
            || rev != self.sent
        {
            return Err("Unsolicited game profile receipt".into());
        }
        self.confirmed = rev;
        Ok(rev)
    }

    /// Poll on a dedicated blocking worker. An atomic replacement publishes a
    /// complete profile. Coalesce rapid edits while the UI confirms its layout.
    pub fn changes(&self) -> watch::Receiver<Option<Profile>> {
        let (tx, rx) = watch::channel(None);
        if let Some(package) = self.package.clone() {
            let mut revision = self.sent;
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _=tx.closed()=>break,
                        _=tokio::time::sleep(Duration::from_millis(650))=>{}
                    }
                    let name = package.clone();
                    let result = tokio::task::spawn_blocking(move || {
                        aether_emulator_bridge::profiles::load(&name)
                    })
                    .await;
                    if let Ok(Ok(Some(profile))) = result
                        && profile.revision > revision
                    {
                        revision = profile.revision;
                        if tx.send(Some(profile)).is_err() {
                            break;
                        }
                    }
                }
            });
        }
        rx
    }
}
