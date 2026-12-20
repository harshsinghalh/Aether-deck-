#![forbid(unsafe_code, unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Inject reproducible drops and reordering before UDP submission. Measure
//! loopback port migration separately from physical Wi-Fi or USB switching.
use aether_crypto::LockedBytes;
use aether_proto::{HEADER_LEN, PacketHeader, PacketType};
use aether_transport::{
    Peer,
    fec::{Block, MAX_VIDEO_PAYLOAD},
    loopback_pair,
};
use std::time::{Duration, Instant};
use tokio::time::timeout;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const K: usize = 24;
const BLOCKS: u32 = 64;
const SHARD: usize = MAX_VIDEO_PAYLOAD + HEADER_LEN;
const LOSS_PER_MILLE: u16 = 50;

// Non-secret deterministic impairment seed for repeatable CI.
struct Loss(u32);
impl Loss {
    fn pick(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        ((u64::from(self.0) * limit as u64) >> 32) as usize
    }
}
#[derive(Debug, Default)]
struct Report {
    attempted: usize,
    dropped: usize,
    restored: usize,
    lost_blocks: usize,
    over_budget: usize,
}

async fn transfer(host: &mut Peer, player: &mut Peer, blocks: u32) -> Result<Report> {
    let mut report = Report::default();
    let mut rng = Loss(0x51a5_bef3);
    let mut scratch = LockedBytes::new(K * SHARD)?;
    let mut first = 0;
    for b in 0..blocks {
        for (i, wire) in scratch.chunks_exact_mut(SHARD).enumerate() {
            let serial = b * K as u32 + i as u32;
            let payload = PacketHeader::new(
                PacketType::VideoSlice,
                0,
                serial,
                u64::from(b) * 8333,
                MAX_VIDEO_PAYLOAD,
            )?
            .write(wire)?;
            for (offset, out) in payload.iter_mut().enumerate() {
                *out = serial.wrapping_mul(431).wrapping_add(offset as u32) as u8;
            }
        }
        let packets = scratch.chunks_exact(SHARD).collect::<Vec<_>>();
        let send = Block::encode(first, &packets, LOSS_PER_MILLE)?;
        first = first.wrapping_add(send.total() as u32);
        let mut order = (0..send.total())
            .filter(|_| rng.pick(1000) >= usize::from(LOSS_PER_MILLE))
            .collect::<Vec<_>>();
        for i in (1..order.len()).rev() {
            order.swap(i, rng.pick(i + 1))
        }
        report.attempted += send.total();
        report.dropped += send.total() - order.len();
        // Count blocks whose original packet count can no longer be met
        // independently of the receiver's parsing and recovery logic.
        report.over_budget += usize::from(order.len() < K);
        for &index in &order {
            host.send_datagram(send.wire(index).ok_or("missing shard")?)
                .await?;
        }
        if order.is_empty() {
            report.lost_blocks += 1;
            continue;
        }
        let mut recv = Block::receive(&player.recv_next().await?)?;
        for _ in 1..order.len() {
            recv.insert(&player.recv_next().await?)?;
        }
        if recv.received() < K {
            report.lost_blocks += 1;
            continue;
        }
        report.restored += recv.recover()?;
        for (i, wire) in packets.iter().enumerate() {
            if recv.original(i)? != *wire {
                return Err("invalid reconstructed bytes".into());
            }
        }
    }
    Ok(report)
}

async fn rebind(host: &mut Peer, player: &mut Peer) -> Result<Duration> {
    let initial = player.local_addr()?;
    let binding = *player.session().approval_binding();
    let mut probe = [0u8; HEADER_LEN + 8];
    PacketHeader::new(PacketType::SyncPing, 0, 1, 1, 8)?
        .write(&mut probe)?
        .copy_from_slice(b"rebindv1");
    let start = Instant::now();
    player.rebind((initial.ip(), 0).into())?;
    let address = player.local_addr()?;
    if address == initial {
        return Err("port did not change".into());
    }
    loop {
        player.send_datagram(&probe).await?;
        let Ok(data) = timeout(Duration::from_millis(20), host.recv_next()).await else {
            continue;
        };
        if data?[..] != probe {
            return Err("probe differs".into());
        }
        if host.remote_addr() == address {
            break;
        }
    }
    PacketHeader::new(PacketType::SyncPong, 0, 1, 2, 8)?.write(&mut probe)?;
    host.send_datagram(&probe).await?;
    if player.recv_next().await?[..] != probe
        || *host.session().approval_binding() != binding
        || *player.session().approval_binding() != binding
    {
        return Err("new path or session binding mismatch".into());
    }
    Ok(start.elapsed())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let (mut host, mut player) = loopback_pair().await?;
    let report = timeout(
        Duration::from_secs(30),
        transfer(&mut host, &mut player, BLOCKS),
    )
    .await??;
    println!(
        "5% configured random drop and shuffle over encrypted loopback. {} of {} datagrams dropped. {} original shards repaired. {} of {} blocks unrecoverable.",
        report.dropped, report.attempted, report.restored, report.lost_blocks, BLOCKS
    );
    if report.lost_blocks != 0 || report.restored == 0 {
        return Err("recovery test failed".into());
    }
    let elapsed = timeout(Duration::from_millis(400), rebind(&mut host, &mut player)).await??;
    println!(
        "Loopback UDP rebind and authenticated round trip in {:.2} ms. Same Noise session. Physical interfaces untested.",
        elapsed.as_secs_f64() * 1000.
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "long encrypted transport stress test"]
    async fn sustained_loss_and_reordering() -> Result<()> {
        const LONG_RUN: u32 = 32_768;
        let (mut host, mut player) = loopback_pair().await?;
        let report = timeout(
            Duration::from_secs(300),
            transfer(&mut host, &mut player, LONG_RUN),
        )
        .await??;
        println!("{LONG_RUN} blocks at 5% configured loss. {report:?}");
        assert_eq!(report.lost_blocks, report.over_budget);
        assert!(report.restored > 0);
        timeout(Duration::from_secs(2), rebind(&mut host, &mut player)).await??;
        Ok(())
    }

    #[tokio::test]
    async fn migration_while_bound_to_same_session() -> Result<()> {
        let (mut host, mut player) = loopback_pair().await?;
        timeout(Duration::from_secs(2), rebind(&mut host, &mut player)).await??;
        let report = timeout(Duration::from_secs(8), transfer(&mut host, &mut player, 4)).await??;
        assert!(report.restored > 0);
        assert_eq!(report.lost_blocks, 0);
        Ok(())
    }
}
