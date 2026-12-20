use super::{MAX_RECORD, MIN_RECORD, Result, TransportError};
use aether_crypto::{
    LockedBytes,
    session::{PREFIX_LEN, Session},
};
use aether_proto::{
    Event, HEADER_LEN, MAX_PAYLOAD, Packet, PacketHeader, PacketType, RELIABLE, Role, Sequence,
    SessionState,
};
use bytes::Bytes;
use quinn::{Connection, Endpoint, RecvStream, SendStream};
use std::time::Duration;

struct Record(LockedBytes);
impl AsRef<[u8]> for Record {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// Partially consuming a length-prefixed reliable frame must never leave
/// the stream usable at an unknown boundary, even when a task is cancelled.
struct StreamGuard<'a>(Option<&'a Connection>);
impl Drop for StreamGuard<'_> {
    fn drop(&mut self) {
        if let Some(c) = self.0 {
            c.close(1u32.into(), b"ordered channel interrupted");
        }
    }
}

#[derive(Default)]
struct Watermarks {
    moves: Sequence,
    edges: Sequence,
    controller: Sequence,
    gyro: Sequence,
}
impl Watermarks {
    fn accept(&mut self, packet: Packet<'_>) -> Result<()> {
        let serial = packet.header().sequence;
        match packet.kind() {
            PacketType::MultiTouch if packet.reliable() => {
                self.edges.advance(serial)?;
                // Motion can overtake reliable edges. Never move this watermark
                // backwards or let a later MOVE suppress a required release.
                let _ = self.moves.advance(serial);
            }
            PacketType::MultiTouch => self.moves.advance(serial)?,
            PacketType::Gamepad if !packet.reliable() => self.controller.advance(serial)?,
            PacketType::Gyro => self.gyro.advance(serial)?,
            _ => {}
        }
        Ok(())
    }
}

// The read cursor and ciphertext reside on Peer, outside the selectable
// future. A short read followed by a timer or datagram never loses bytes.
#[derive(Default)]
struct Reader {
    len: [u8; 2],
    filled: usize,
    body: Option<LockedBytes>,
}
impl Reader {
    async fn next(&mut self, rx: &mut RecvStream) -> Result<LockedBytes> {
        while self.filled < 2 {
            self.filled += rx
                .read(&mut self.len[self.filled..])
                .await
                .map_err(quinn::ReadExactError::ReadError)?
                .ok_or(TransportError::Closed)?;
        }
        let len = usize::from(u16::from_be_bytes(self.len));
        if !(MIN_RECORD..=MAX_RECORD).contains(&len) {
            return Err(TransportError::Size);
        }
        if self.body.is_none() {
            self.body = Some(LockedBytes::new(len)?);
        }
        let body = self.body.as_mut().ok_or(TransportError::Closed)?;
        while self.filled < 2 + len {
            self.filled += rx
                .read(&mut body[self.filled - 2..])
                .await
                .map_err(quinn::ReadExactError::ReadError)?
                .ok_or(TransportError::Closed)?;
        }
        self.filled = 0;
        self.body.take().ok_or(TransportError::Closed)
    }
}
pub struct Peer {
    endpoint: Endpoint,
    connection: Connection,
    tx: SendStream,
    rx: RecvStream,
    local: Role,
    remote: Role,
    state: SessionState,
    keys: Session,
    marks: Watermarks,
    reader: Reader,
}

impl Peer {
    pub(crate) async fn start(
        endpoint: Endpoint,
        connection: Connection,
        tx: SendStream,
        rx: RecvStream,
        local: Role,
        keys: Session,
    ) -> Result<Self> {
        let remote = match local {
            Role::Host => Role::Player,
            Role::Player => Role::Host,
            Role::SpectatorReadOnly => return Err(TransportError::Tls),
        };
        let mut state = SessionState::default();
        state.transition(Event::Begin)?;
        state.transition(Event::KeysConfirmed)?;
        let mut link = Self {
            endpoint,
            connection,
            tx,
            rx,
            local,
            remote,
            state,
            keys,
            marks: Watermarks::default(),
            reader: Reader::default(),
        };
        // Prove receipt of the Noise response before releasing media to a client.
        let mut hello = [0; HEADER_LEN + 1];
        PacketHeader::new(PacketType::Control, RELIABLE, 0, 0, 1)?.write(&mut hello)?[0] = 1;
        let mut ack = hello;
        ack[HEADER_LEN] = 2;
        if local == Role::Player {
            link.send_reliable(&hello).await?;
            if link.recv_reliable().await?[..] != ack {
                return Err(TransportError::Tls);
            }
        } else {
            if link.recv_reliable().await?[..] != hello {
                return Err(TransportError::Tls);
            }
            link.send_reliable(&ack).await?;
        }
        link.state.transition(Event::Start)?;
        Ok(link)
    }

    /// Bind approval challenges to the negotiated peer without exposing key material.
    pub fn session(&self) -> &Session {
        &self.keys
    }

    /// Migrate only the client UDP endpoint to another approved local address.
    /// The caller must still verify reachability using an authenticated probe.
    /// This requires an IP route to the same server, including over USB.
    pub fn rebind(&mut self, local: std::net::SocketAddr) -> Result<()> {
        if self.local != Role::Player
            || !crate::pairing::local(local.ip())
            || local.is_ipv4() != self.remote_addr().is_ipv4()
        {
            return Err(aether_proto::Error::Forbidden.into());
        }
        let socket = std::net::UdpSocket::bind(local)?;
        socket.set_nonblocking(true)?;
        self.endpoint.rebind(socket)?;
        Ok(())
    }
    pub fn max_payload(&self) -> usize {
        self.connection
            .max_datagram_size()
            .unwrap_or(0)
            .saturating_sub(MIN_RECORD)
            .min(MAX_PAYLOAD)
    }
    /// Cumulative QUIC packet counters on this connection's current path.
    pub fn path_packets(&self) -> (u64, u64) {
        let path = self.connection.stats().path;
        (path.sent_packets, path.lost_packets)
    }
    pub fn rtt(&self) -> Duration {
        self.connection.rtt()
    }
    pub fn local_addr(&self) -> Result<std::net::SocketAddr> {
        Ok(self.endpoint.local_addr()?)
    }
    pub fn remote_addr(&self) -> std::net::SocketAddr {
        self.connection.remote_address()
    }

    fn record(&mut self, plain: &[u8], stream: bool) -> Result<LockedBytes> {
        let packet = Packet::parse(plain)?;
        self.state.receive(self.local, packet, stream)?;
        if !stream && packet.payload().len() > self.max_payload() {
            return Err(TransportError::Size);
        }
        let mut output = LockedBytes::new(PREFIX_LEN + plain.len())?;
        let (prefix, cipher) = output.split_at_mut(PREFIX_LEN);
        cipher.copy_from_slice(plain);
        let tag = if stream {
            self.keys.seal_reliable(cipher)?
        } else {
            self.keys.seal(cipher)?
        };
        prefix.copy_from_slice(&tag);
        Ok(output)
    }

    fn decode(
        &mut self,
        prefix: &[u8],
        mut plain: LockedBytes,
        stream: bool,
    ) -> Result<LockedBytes> {
        if stream {
            self.keys.open_reliable(prefix, &mut plain)?
        } else {
            self.keys.open(prefix, &mut plain)?
        }
        let packet = Packet::parse(&plain)?;
        self.state.receive(self.remote, packet, stream)?;
        self.marks.accept(packet)?;
        Ok(plain)
    }

    pub async fn send_datagram(&mut self, packet: &[u8]) -> Result<()> {
        let record = self.record(packet, false)?;
        self.connection
            .send_datagram_wait(Bytes::from_owner(Record(record)))
            .await?;
        Ok(())
    }
    pub async fn recv_datagram(&mut self) -> Result<LockedBytes> {
        let record = self.connection.read_datagram().await?;
        self.unpack(&record, false)
    }
    fn unpack(&mut self, record: &[u8], stream: bool) -> Result<LockedBytes> {
        if !(MIN_RECORD..=MAX_RECORD).contains(&record.len()) {
            return Err(TransportError::Size);
        }
        let (prefix, cipher) = record.split_at(PREFIX_LEN);
        let mut plain = LockedBytes::new(cipher.len())?;
        plain.copy_from_slice(cipher);
        self.decode(prefix, plain, stream)
    }

    pub async fn send_reliable(&mut self, packet: &[u8]) -> Result<()> {
        let record = self.record(packet, true)?;
        let len = (record.len() as u16).to_be_bytes();
        let mut guard = StreamGuard(Some(&self.connection));
        self.tx.write_all(&len).await?;
        self.tx.write_all(&record).await?;
        guard.0 = None;
        Ok(())
    }

    /// Receive either class. Cancellation-safe even midway through a stream record.
    pub async fn recv_next(&mut self) -> Result<LockedBytes> {
        tokio::select! {
            record=self.reader.next(&mut self.rx)=> self.finish_read(record),
            record=self.connection.read_datagram()=>self.unpack(&record?,false),
        }
    }
    pub async fn recv_reliable(&mut self) -> Result<LockedBytes> {
        let record = self.reader.next(&mut self.rx).await;
        self.finish_read(record)
    }
    fn finish_read(&mut self, record: Result<LockedBytes>) -> Result<LockedBytes> {
        let result = record.and_then(|bytes| self.unpack(&bytes, true));
        if result.is_err() {
            self.connection
                .close(1u32.into(), b"ordered channel interrupted")
        }
        result
    }
    pub fn close(self) {
        self.connection.close(0u32.into(), b"session closed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn cancelled_stream_resumes_at_partial_header() -> Result<()> {
        let (mut host, mut player) = crate::loopback_pair().await?;
        let mut control = [0u8; HEADER_LEN + 2];
        PacketHeader::new(PacketType::Control, RELIABLE, 1, 2, 2)?
            .write(&mut control)?
            .copy_from_slice(&[3, 4]);
        let record = host.record(&control, true)?;
        let len = (record.len() as u16).to_be_bytes();
        host.tx.write_all(&len[..1]).await?;
        // A selectable read can be abandoned after only part of the prefix arrived.
        assert!(
            tokio::time::timeout(Duration::from_millis(100), player.recv_next())
                .await
                .is_err()
        );
        assert_eq!(player.reader.filled, 1);
        host.tx.write_all(&len[1..]).await?;
        host.tx.write_all(&record).await?;
        assert_eq!(player.recv_next().await?[..], control);
        Ok(())
    }
}
