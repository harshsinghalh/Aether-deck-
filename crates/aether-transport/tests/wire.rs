use aether_proto::{Error, HEADER_LEN, PacketHeader, PacketType, RELIABLE};
use aether_transport::{Host, TransportError, connect, loopback_pair};
type Test = Result<(), Box<dyn std::error::Error>>;

#[tokio::test]
async fn transport_round_trip() -> Test {
    let (mut host, mut player) = loopback_pair().await?;
    assert!(host.max_payload() >= 1024);
    let mut packet = [0u8; HEADER_LEN + 1024];
    PacketHeader::new(PacketType::VideoSlice, 0, 1, 100, 1024)?
        .write(&mut packet)?
        .fill(0x5e);
    assert!(matches!(
        player.send_datagram(&packet).await,
        Err(TransportError::Protocol(Error::Forbidden))
    ));
    assert!(matches!(
        host.send_reliable(&packet).await,
        Err(TransportError::Protocol(Error::Flags))
    ));
    host.send_datagram(&packet).await?;
    assert_eq!(player.recv_datagram().await?[..], packet);
    let mut control = [0u8; HEADER_LEN + 8];
    PacketHeader::new(PacketType::MultiTouch, RELIABLE, 9, 125, 8)?.write(&mut control)?;
    player.send_reliable(&control).await?;
    assert_eq!(host.recv_reliable().await?[..], control);
    PacketHeader::new(PacketType::MultiTouch, 0, 8, 115, 8)?.write(&mut control)?[1] = 1;
    player.send_datagram(&control).await?;
    assert!(matches!(
        host.recv_datagram().await,
        Err(TransportError::Protocol(Error::Stale))
    ));
    host.close();
    Ok(())
}

#[tokio::test]
async fn wrong_cert_refused_by_tls() -> Test {
    let bind = ([127, 0, 0, 1], 0).into();
    let host = Host::bind(bind)?;
    let mut qr = aether_crypto::LockedBytes::new(host.qr().len())?;
    qr.copy_from_slice(host.qr());
    qr[54] ^= 1;
    let (_, player) = tokio::join!(host.accept(), connect(bind, &qr));
    assert!(matches!(player, Err(TransportError::Connection(_))));
    Ok(())
}

#[tokio::test]
async fn reliable_does_not_expire_behind_media() -> Test {
    let (mut host, mut player) = loopback_pair().await?;
    let mut control = [0u8; HEADER_LEN + 1];
    PacketHeader::new(PacketType::Control, RELIABLE, 12, 100, 1)?.write(&mut control)?[0] = 0xf1;
    host.send_reliable(&control).await?;
    for i in 0..150 {
        let mut wire = [0u8; HEADER_LEN + 1];
        PacketHeader::new(PacketType::VideoSlice, 0, i, 100 + i as u64, 1)?.write(&mut wire)?[0] =
            i as u8;
        host.send_datagram(&wire).await?;
        assert_eq!(player.recv_datagram().await?[..], wire);
    }
    assert_eq!(player.recv_next().await?[..], control);
    Ok(())
}
