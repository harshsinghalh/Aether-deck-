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
