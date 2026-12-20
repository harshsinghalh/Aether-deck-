use aether_proto::{HEADER_LEN, PacketHeader, PacketType};
use aether_transport::{
    TransportError,
    fec::{Block, MAX_VIDEO_PAYLOAD},
    loopback_pair,
};
type Test = Result<(), Box<dyn std::error::Error>>;
fn source(i: usize) -> Result<Vec<u8>, aether_proto::Error> {
    let n = MAX_VIDEO_PAYLOAD - i;
    let mut wire = vec![0; HEADER_LEN + n];
    let p =
        PacketHeader::new(PacketType::VideoSlice, 2, i as u32, i as u64, n)?.write(&mut wire)?;
    for (j, b) in p.iter_mut().enumerate() {
        *b = (i * 83 + j * 9) as u8
    }
    Ok(wire)
}
#[test]
fn locked_simd_matches_reference_and_reconstructs() -> Test {
    for n in [1, 2, 7, 16, 24] {
        let src = (0..n).map(source).collect::<Result<Vec<_>, _>>()?;
        let packets = src.iter().map(Vec::as_slice).collect::<Vec<_>>();
        for loss in [0, 50, 250] {
            let send = Block::encode(u32::MAX - 3, &packets, loss)?;
            let padded = (0..n)
                .filter_map(|i| send.wire(i))
                .map(|wire| &wire[HEADER_LEN + 8..]);
            let reference = reed_solomon_simd::encode(n, send.total() - n, padded)?;
            for (i, row) in reference.iter().enumerate() {
                assert_eq!(row, &send.wire(n + i).ok_or("no parity")?[HEADER_LEN + 8..]);
            }
            let first = send.wire(send.total() - 1).ok_or("no last")?;
            let mut recv = Block::receive(first)?;
            assert!(!recv.insert(first)?);
            if n > 1 {
                assert!(matches!(
                    recv.recover(),
                    Err(TransportError::InsufficientShards)
                ))
            }
            for i in (send.total() - n..send.total() - 1).rev() {
                recv.insert(send.wire(i).ok_or("missing")?)?;
            }
            assert_eq!(recv.recover()?, (send.total() - n).min(n));
            for (i, packet) in packets.iter().enumerate() {
                assert_eq!(recv.original(i)?, *packet)
            }
            assert!(recv.wire(usize::MAX).is_none());
        }
    }
    Ok(())
}
#[tokio::test]
async fn repair_loss_on_quic() -> Test {
    let (mut host, mut player) = loopback_pair().await?;
    let src = (0..16).map(source).collect::<Result<Vec<_>, _>>()?;
    let packets = src.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let send = Block::encode(1000, &packets, 50)?;
    for index in (0..send.total())
        .rev()
        .filter(|i| !matches!(i, 1 | 7 | 9 | 12))
    {
        host.send_datagram(send.wire(index).ok_or("missing")?)
            .await?;
    }
    let mut recv = Block::receive(&player.recv_next().await?)?;
    while recv.received() < recv.original_count() {
        recv.insert(&player.recv_next().await?)?;
    }
    assert_eq!(recv.recover()?, 4);
    for (i, packet) in packets.iter().enumerate() {
        assert_eq!(recv.original(i)?, *packet)
    }
    Ok(())
}

#[test]
fn protected_frame_boundaries_loss_and_reorder() -> Test {
    use aether_proto::media::{LIMIT, PROTECTED_CHUNK};
    use aether_transport::fec::{MAX_ORIGINALS, VideoEncoder, VideoReceiver};
    let mut encoder = VideoEncoder::new()?;
    let mut receiver = VideoReceiver::default();
    let input = (0..LIMIT)
        .map(|i| (i.wrapping_mul(139) ^ (i >> 6)) as u8)
        .collect::<Vec<_>>();
    let mut out = vec![0u8; LIMIT];
    let group = PROTECTED_CHUNK * MAX_ORIGINALS;
    assert!(encoder.encode(&[], 0, true).is_err());
    assert!(encoder.encode(&vec![0; LIMIT + 1], 0, true).is_err());
    for (i, size) in [1, 998, 999, group, group + 1, LIMIT]
        .into_iter()
        .enumerate()
    {
        let pts = (i as u64 + 1) * 8333;
        let key = i % 2 == 0;
        let mut reports = 0;
        out.fill(0);
        encoder.observe_path(((i as u64 + 1) * 1000, (i as u64 + 1) * 50));
        for block in encoder.encode(&input[..size], pts, key)?.rev() {
            let block = block?;
            let parity = block.total() - block.original_count();
            assert!(parity >= 3);
            // Drop exactly R of K + R shards. Feed each survivor twice.
            for j in (parity..block.total()).rev() {
                let shard = block.wire(j).ok_or("shard missing")?;
                if let Some(decoded) = receiver.push(shard, &mut out)? {
                    assert_eq!((decoded.size, decoded.pts, decoded.key), (size, pts, key));
                    reports += 1;
                }
                assert!(receiver.push(shard, &mut out)?.is_none());
            }
        }
        assert_eq!(reports, 1);
        assert_eq!(out[..size], input[..size]);
    }
    Ok(())
}

#[test]
fn expired_incomplete_block_never_replaces_new_frame() -> Test {
    use aether_transport::fec::{VideoEncoder, VideoReceiver};
    let mut tx = VideoEncoder::new()?;
    let mut rx = VideoReceiver::default();
    let mut out = [0; 4096];
    tx.observe_path((1000, 100));
    let old = tx
        .encode(&[1; 4000], 10, false)?
        .next()
        .ok_or("missing group")??;
    assert!(
        rx.push(old.wire(0).ok_or("missing first")?, &mut out)?
            .is_none()
    );
    tx.observe_path((0, 0));
    let new = tx
        .encode(&[2; 998], 11, true)?
        .next()
        .ok_or("missing group")??;
    assert_eq!(new.total(), 2);
    let frame = rx
        .push(new.wire(1).ok_or("missing parity")?, &mut out)?
        .ok_or("incomplete")?;
    assert_eq!(frame.pts, 11);
    for j in 1..old.total() {
        assert!(
            rx.push(old.wire(j).ok_or("missing old shard")?, &mut out)?
                .is_none()
        );
    }
    assert_eq!(out[..998], [2; 998]);
    assert!(rx.push(&[0; 4], &mut out).is_err());
    Ok(())
}
