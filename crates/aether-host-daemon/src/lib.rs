#![forbid(unsafe_code, unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Local window stream profile. Only encoded data crosses this boundary.
pub mod controls;
use aether_crypto::LockedBytes;
use aether_proto::{
    media::{CHUNK, LIMIT, READY, READY_FEC, VideoMode},
    *,
};
use aether_transport::{Peer, fec::VideoEncoder};
use qrcode::{EcLevel, QrCode, Version, bits::Bits, render::unicode::Dense1x2};
use zeroize::Zeroizing;
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub fn display_code(qr: &[u8]) -> Result<Zeroizing<String>> {
    if qr.len() != aether_crypto::pairing::QR_LEN {
        return Err("invalid offer".into());
    }
    let mut bits = Bits::new(Version::Normal(7));
    bits.push_byte_data(qr)?;
    bits.push_terminator(EcLevel::M)?;
    let code = QrCode::with_bits(bits, EcLevel::M)?;
    Ok(Zeroizing::new(
        code.render::<Dense1x2>()
            .dark_color(Dense1x2::Light)
            .light_color(Dense1x2::Dark)
            .quiet_zone(true)
            .build(),
    ))
}

pub async fn configure(peer: &mut Peer, mode: VideoMode) -> Result<Sender> {
    configure_at(peer, mode, 1).await
}
async fn configure_at(peer: &mut Peer, mode: VideoMode, serial: u32) -> Result<Sender> {
    let mut data = [0u8; HEADER_LEN + 8];
    PacketHeader::new(PacketType::Control, RELIABLE, serial, 0, 8)?
        .write(&mut data)?
        .copy_from_slice(&mode.bytes());
    VideoMode::parse(Packet::parse(&data)?)?;
    peer.send_reliable(&data).await?;
    let ack = peer.recv_reliable().await?;
    let p = Packet::parse(&ack)?;
    if p.kind() != PacketType::Control {
        return Err("player did not confirm decoder readiness".into());
    }
    match p.payload() {
        [READY] => Sender::new(None),
        [READY_FEC] => Sender::new(Some(VideoEncoder::new()?)),
        _ => Err("unsupported video protection profile".into()),
    }
}

pub struct Sender {
    scratch: LockedBytes,
    protection: Option<VideoEncoder>,
    video: u32,
    audio: u32,
}
impl Sender {
    fn new(protection: Option<VideoEncoder>) -> Result<Self> {
        Ok(Self {
            protection,
            scratch: LockedBytes::new(MAX_PACKET)?,
            video: 0,
            audio: 0,
        })
    }
    pub async fn video(&mut self, peer: &mut Peer, pts: u64, unit: &[u8], key: bool) -> Result<()> {
        if unit.is_empty() || unit.len() > LIMIT {
            return Err("access unit size outside negotiated bounds".into());
        }
        if let Some(encoder) = &mut self.protection {
            encoder.observe_path(peer.path_packets());
            for group in encoder.encode(unit, pts, key)? {
                let group = group?;
                for index in 0..group.total() {
                    let shard = group.wire(index).ok_or("incomplete parity group")?;
                    peer.send_datagram(shard).await?;
                }
            }
            return Ok(());
        }
        let n = unit.len().div_ceil(CHUNK);
        for (i, chunk) in unit.chunks(CHUNK).enumerate() {
            let flags =
                (if key { KEY_FRAME } else { 0 }) | (if i + 1 == n { END_OF_FRAME } else { 0 });
            let body = PacketHeader::new(
                PacketType::VideoSlice,
                flags,
                self.video,
                pts,
                4 + chunk.len(),
            )?
            .write(&mut self.scratch)?;
            self.video = self.video.wrapping_add(1);
            body[..2].copy_from_slice(&(i as u16).to_le_bytes());
            body[2..4].copy_from_slice(&(n as u16).to_le_bytes());
            body[4..].copy_from_slice(chunk);
            peer.send_datagram(&self.scratch[..HEADER_LEN + 4 + chunk.len()])
                .await?;
        }
        Ok(())
    }
    pub async fn audio(&mut self, peer: &mut Peer, pts: u64, opus: &[u8]) -> Result<()> {
        PacketHeader::new(PacketType::AudioOpus, 0, self.audio, pts, opus.len())?
            .write(&mut self.scratch)?
            .copy_from_slice(opus);
        self.audio = self.audio.wrapping_add(1);
        peer.send_datagram(&self.scratch[..HEADER_LEN + opus.len()])
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn qr_is_a_single_byte_segment() -> Result<()> {
        let image = display_code(&[0; 102])?;
        assert_eq!(image.lines().count(), 27);
        assert!(display_code(&[0; 101]).is_err());
        Ok(())
    }
    #[tokio::test]
    async fn transport_profile_roundtrip() -> Result<()> {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let (mut host, mut player) = aether_transport::loopback_pair().await?;
            let mode = VideoMode {
                width: 1920,
                height: 1080,
                rate: 120,
                codec: 1,
            };
            let accept = async {
                let init = player.recv_reliable().await?;
                assert_eq!(VideoMode::parse(Packet::parse(&init)?)?, mode);
                let mut ack = [0; HEADER_LEN + 1];
                PacketHeader::new(PacketType::Control, RELIABLE, 1, 0, 1)?.write(&mut ack)?[0] =
                    READY;
                player.send_reliable(&ack).await?;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
            };
            let (mut tx, ()) = tokio::try_join!(configure(&mut host, mode), accept)?;
            let unit = [0x4a; 2504];
            tx.video(&mut host, 44, &unit, true).await?;
            let mut assembler = media::Assembly::default();
            let mut decoded = [0; 2504];
            for i in 0..3 {
                let data = player.recv_datagram().await?;
                let p = Packet::parse(&data)?;
                assert_eq!(
                    assembler.push(p, &mut decoded)?,
                    (i == 2).then_some(unit.len())
                );
            }
            assert_eq!(decoded, unit);
            tx.audio(&mut host, 55, &[0xfc, 0xff, 0xfe]).await?;
            let data = player.recv_datagram().await?;
            assert_eq!(Packet::parse(&data)?.payload(), [0xfc, 0xff, 0xfe]);
            Ok(())
        })
        .await?
    }

    #[tokio::test]
    async fn protected_stream_survives_missing_original() -> Result<()> {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let (mut host, mut player) = aether_transport::loopback_pair().await?;
            let mode = VideoMode {
                width: 1920,
                height: 1080,
                rate: 120,
                codec: 1,
            };
            let accept = async {
                let init = player.recv_reliable().await?;
                assert_eq!(VideoMode::parse(Packet::parse(&init)?)?, mode);
                let mut ack = [0; HEADER_LEN + 1];
                PacketHeader::new(PacketType::Control, RELIABLE, 1, 0, 1)?.write(&mut ack)?[0] =
                    READY_FEC;
                player.send_reliable(&ack).await?;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
            };
            let (mut tx, ()) = tokio::try_join!(configure(&mut host, mode), accept)?;
            let unit = [0xab; 2504];
            tx.video(&mut host, 200, &unit, true).await?;
            let mut receiver = aether_transport::fec::VideoReceiver::default();
            let mut out = [0; 2504];
            let mut published = 0;
            for _ in 0..4 {
                let data = player.recv_datagram().await?;
                if Packet::parse(&data)?.header().sequence == 1 {
                    continue;
                }
                if let Some(frame) = receiver.push(&data, &mut out)? {
                    assert_eq!((frame.size, frame.pts, frame.key), (unit.len(), 200, true));
                    published += 1;
                }
            }
            assert_eq!(published, 1);
            assert_eq!(out, unit);
            Ok(())
        })
        .await?
    }
}
