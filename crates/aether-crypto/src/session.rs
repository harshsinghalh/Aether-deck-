//! Noise IKpsk2 over a pinned QUIC connection. Use a fresh TLS exporter for
//! every connection, and never resume at 0-RTT. The authenticated second
//! Noise message transports a random traffic secret. Session records are
//! encrypted in place, including the entire inner AetherDeck header.
use std::time::{Duration, Instant};

use chacha20poly1305::{ChaCha20Poly1305, KeyInit, aead::AeadInOut};
use snow::{Builder, HandshakeState};

use crate::{Error, LockedBytes, Result, expand, pairing::Paired, random};

pub const EXPORTER_LABEL: &[u8] = b"AetherDeck/1 Noise";
pub const PREFIX_LEN: usize = 28;
pub const ROTATE_BYTES: u64 = 100_000_000;
pub const ROTATE_TIME: Duration = Duration::from_secs(60);
const PATTERN: &str = "Noise_IKpsk2_25519_ChaChaPoly_SHA256";
const AAD: &[u8] = b"AetherDeck/1 record";

impl Paired {
    fn builder<'a>(&'a self, exporter: &'a [u8; 32]) -> Result<Builder<'a>> {
        let psk = self.psk[..].try_into().map_err(|_| Error::Invalid)?;
        Builder::new(PATTERN.parse().map_err(|_| Error::Invalid)?)
            .local_private_key(&self.local_key)
            .and_then(|b| b.psk(2, psk))
            .and_then(|b| b.prologue(exporter))
            .map_err(|_| Error::Invalid)
    }

    pub fn initiate(&self, exporter: &[u8; 32]) -> Result<(Initiator, [u8; 96])> {
        if !self.client {
            return Err(Error::Auth);
        }
        let mut state = self
            .builder(exporter)?
            .remote_public_key(&self.peer)
            .and_then(Builder::build_initiator)
            .map_err(|_| Error::Auth)?;
        let mut hello = [0; 96];
        if state
            .write_message(&[], &mut hello)
            .map_err(|_| Error::Auth)?
            != hello.len()
        {
            return Err(Error::Invalid);
        }
        Ok((Initiator(state), hello))
    }

    pub fn respond(&self, exporter: &[u8; 32], hello: &[u8]) -> Result<(Session, [u8; 80])> {
        if self.client || hello.len() != 96 {
            return Err(Error::Invalid);
        }
        let mut state = self
            .builder(exporter)?
            .build_responder()
            .map_err(|_| Error::Auth)?;
        state
            .read_message(hello, &mut [])
            .map_err(|_| Error::Auth)?;
        if state.get_remote_static() != Some(self.peer.as_slice()) {
            return Err(Error::Auth);
        }
        let mut secret = LockedBytes::new(32)?;
        random(&mut secret)?;
        let mut reply = [0; 80];
        if state
            .write_message(&secret, &mut reply)
            .map_err(|_| Error::Auth)?
            != reply.len()
        {
            return Err(Error::Invalid);
        }
        Ok((Session::derive(&secret, &state, false)?, reply))
    }
}

pub struct Initiator(HandshakeState);

impl Initiator {
    pub fn finish(mut self, reply: &[u8]) -> Result<Session> {
        if reply.len() != 80 {
            return Err(Error::Invalid);
        }
        let mut secret = LockedBytes::new(32)?;
        if self
            .0
            .read_message(reply, &mut secret)
            .map_err(|_| Error::Auth)?
            != secret.len()
        {
            return Err(Error::Invalid);
        }
        Session::derive(&secret, &self.0, true)
    }
}

#[derive(Clone, Copy, Default)]
struct Replay {
    highest: u64,
    seen: u128,
}

impl Replay {
    /// Calculate the update without committing it until AEAD verification.
    fn advance(self, seq: u64) -> Result<Self> {
        if seq > self.highest {
            let shift = (seq - self.highest).min(128);
            let seen = self.seen.checked_shl(shift as u32).unwrap_or(0) | 1;
            return Ok(Self { highest: seq, seen });
        }
        let diff = self.highest - seq;
        if diff >= 128 || self.seen & (1 << diff) != 0 {
            return Err(Error::Replay);
        }
        Ok(Self {
            highest: self.highest,
            seen: self.seen | (1 << diff),
        })
    }
}

struct Direction {
    key: LockedBytes,
    scratch: LockedBytes,
    epoch: u32,
    bytes: u64,
}

impl Direction {
    fn new(secret: &[u8], salt: &[u8], label: &[u8]) -> Result<Self> {
        let mut key = LockedBytes::new(32)?;
        expand(secret, salt, label, &mut key)?;
        Ok(Self {
            key,
            scratch: LockedBytes::new(32)?,
            epoch: 0,
            bytes: 0,
        })
    }
    fn prepare(&mut self) -> Result<()> {
        let next = self.epoch.checked_add(1).ok_or(Error::Exhausted)?;
        expand(
            &self.key,
            &next.to_be_bytes(),
            b"AetherDeck/1 ratchet",
            &mut self.scratch,
        )
    }
    fn commit(&mut self) {
        use zeroize::Zeroize;
        self.key.zeroize();
        std::mem::swap(&mut self.key, &mut self.scratch);
        self.epoch += 1;
        self.bytes = 0;
    }
}

pub struct Session {
    pub(crate) binding: [u8; 32],
    datagram: Records,
    ordered: Records,
}

struct Records {
    outbound: Direction,
    inbound: Direction,
    started: Instant,
    sequence: u64,
    replay: Replay,
}

impl Session {
    fn derive(seed: &[u8], state: &HandshakeState, client: bool) -> Result<Self> {
        if !state.is_handshake_finished() {
            return Err(Error::Auth);
        }
        let salt = state.get_handshake_hash();
        Ok(Self {
            binding: salt.try_into().map_err(|_| Error::Invalid)?,
            datagram: Records::new(
                client,
                Direction::new(seed, salt, b"AetherDeck/1 handheld to host")?,
                Direction::new(seed, salt, b"AetherDeck/1 host to handheld")?,
            ),
            ordered: Records::new(
                client,
                Direction::new(seed, salt, b"AetherDeck/1 stream handheld to host")?,
                Direction::new(seed, salt, b"AetherDeck/1 stream host to handheld")?,
            ),
        })
    }

    /// Seal a datagram. The returned prefix precedes the encrypted payload.
    pub fn seal(&mut self, payload: &mut [u8]) -> Result<[u8; PREFIX_LEN]> {
        self.datagram.seal(payload)
    }

    pub fn open(&mut self, prefix: &[u8], payload: &mut [u8]) -> Result<()> {
        self.datagram.open(prefix, payload)
    }

    /// Reliable records have independent keys, counters and replay windows.
    /// A burst of datagrams must not invalidate a delayed touch release.
    pub fn seal_reliable(&mut self, payload: &mut [u8]) -> Result<[u8; PREFIX_LEN]> {
        self.ordered.seal(payload)
    }

    pub fn open_reliable(&mut self, prefix: &[u8], payload: &mut [u8]) -> Result<()> {
        self.ordered.open(prefix, payload)
    }
}

impl Records {
    fn new(client: bool, up: Direction, down: Direction) -> Self {
        let (outbound, inbound) = if client { (up, down) } else { (down, up) };
        Self {
            outbound,
            inbound,
            started: Instant::now(),
            sequence: 0,
            replay: Replay::default(),
        }
    }

    /// Returns the epoch, sequence, and detached tag. Place these 28 bytes
    /// before the now-encrypted packet. Counting includes the record prefix.
    pub fn seal(&mut self, payload: &mut [u8]) -> Result<[u8; PREFIX_LEN]> {
        if payload.len() > u16::MAX as usize {
            return Err(Error::Invalid);
        }
        let cost = (payload.len() + PREFIX_LEN) as u64;
        let dir = &mut self.outbound;
        if dir.bytes + cost > ROTATE_BYTES || self.started.elapsed() >= ROTATE_TIME {
            dir.prepare()?;
            dir.commit();
            self.started = Instant::now();
            self.sequence = 0;
        }
        let mut nonce = [0; 12];
        nonce[..4].copy_from_slice(&dir.epoch.to_be_bytes());
        nonce[4..].copy_from_slice(&self.sequence.to_be_bytes());
        self.sequence = self.sequence.checked_add(1).ok_or(Error::Exhausted)?;
        let tag = ChaCha20Poly1305::new_from_slice(&dir.key)
            .map_err(|_| Error::Invalid)?
            .encrypt_inout_detached((&nonce).into(), AAD, payload.into())
            .map_err(|_| Error::Auth)?;
        dir.bytes += cost;
        let mut prefix = [0; PREFIX_LEN];
        prefix[..12].copy_from_slice(&nonce);
        prefix[12..].copy_from_slice(&tag);
        Ok(prefix)
    }

    /// Never dispatch a payload unless this succeeds. Retired epochs are
    /// immediately forgotten. A forged future epoch cannot advance the ratchet.
    pub fn open(&mut self, prefix: &[u8], payload: &mut [u8]) -> Result<()> {
        if prefix.len() != PREFIX_LEN || payload.len() > u16::MAX as usize {
            return Err(Error::Invalid);
        }
        let nonce: &[u8; 12] = prefix[..12].try_into().map_err(|_| Error::Invalid)?;
        let tag: &[u8; 16] = prefix[12..].try_into().map_err(|_| Error::Invalid)?;
        let epoch = u32::from_be_bytes(nonce[..4].try_into().map_err(|_| Error::Invalid)?);
        let sequence = u64::from_be_bytes(nonce[4..].try_into().map_err(|_| Error::Invalid)?);
        let cost = (payload.len() + PREFIX_LEN) as u64;
        let dir = &mut self.inbound;
        let rotate = dir.epoch.checked_add(1) == Some(epoch);
        let (window, key) = if rotate {
            dir.prepare()?;
            (Replay::default(), &dir.scratch)
        } else if dir.epoch == epoch && dir.bytes + cost <= ROTATE_BYTES {
            (self.replay, &dir.key)
        } else {
            return Err(Error::Replay);
        };
        let replay = window.advance(sequence)?;
        ChaCha20Poly1305::new_from_slice(key)
            .map_err(|_| Error::Invalid)?
            .decrypt_inout_detached(nonce.into(), AAD, payload.into(), tag.into())
            .map_err(|_| Error::Auth)?;
        if rotate {
            dir.commit();
        }
        self.replay = replay;
        dir.bytes += cost;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pairing::{ClientOffer, HostOffer};
    use proptest::prelude::*;

    fn pair() -> Result<(Session, Session)> {
        let host = HostOffer::new(([127, 0, 0, 1], 5481).into(), [3; 32])?;
        let (client, hello) = ClientOffer::start(host.qr(), [3; 32])?;
        let (pending, reply) = host.accept(&hello)?;
        let (client, proof) = client.finish(&reply)?;
        let host = pending.finish(&proof)?;
        assert_eq!(client.sas(), host.sas());
        let sas = host.sas();
        let client = client.confirm(&sas)?;
        let host = host.confirm(&sas)?;
        let (initiator, hello) = client.initiate(&[5; 32])?;
        assert!(host.respond(&[4; 32], &hello).is_err());
        let (host, reply) = host.respond(&[5; 32], &hello)?;
        Ok((initiator.finish(&reply)?, host))
    }

    #[test]
    fn reject_tamper_and_replay_allow_reorder() -> Result<()> {
        let (mut client, mut host) = pair()?;
        let mut a = [1; 1200];
        let mut b = [2; 1200];
        let tag_a = client.seal(&mut a)?;
        let tag_b = client.seal(&mut b)?;
        let mut forged = tag_a;
        forged[3] = 1;
        assert!(host.open(&forged, &mut { a }).is_err());
        let mut forged = a;
        forged[10] ^= 4;
        assert!(host.open(&tag_a, &mut forged).is_err());
        let mut replay = a;
        assert!(client.open(&tag_a, &mut replay).is_err());
        host.open(&tag_b, &mut b)?;
        host.open(&tag_a, &mut a)?;
        assert_eq!(b, [2; 1200]);
        assert_eq!(a, [1; 1200]);
        assert!(matches!(host.open(&tag_a, &mut replay), Err(Error::Replay)));
        let response = host.seal(&mut b)?;
        client.open(&response, &mut b)?;
        assert_eq!(b, [2; 1200]);
        Ok(())
    }

    #[test]
    fn byte_and_time_rotation() -> Result<()> {
        let (mut client, mut host) = pair()?;
        let mut a = [7; 32];
        client.datagram.outbound.bytes = ROTATE_BYTES - 60;
        let initial = client.seal(&mut a)?;
        assert_eq!(&initial[..4], &[0, 0, 0, 0]);
        host.open(&initial, &mut a)?;
        let next = client.seal(&mut a)?;
        assert_eq!(&next[..4], &[0, 0, 0, 1]);
        host.open(&next, &mut a)?;
        assert!(host.open(&initial, &mut a).is_err());
        client.datagram.started -= ROTATE_TIME;
        let after = client.seal(&mut a)?;
        assert_eq!(&after[..4], &[0, 0, 0, 2]);
        host.open(&after, &mut a)?;
        assert_eq!(a, [7; 32]);
        assert!(host.datagram.inbound.scratch.iter().all(|b| *b == 0));
        Ok(())
    }

    #[test]
    fn ordered_records_survive_datagram_burst_and_rekey() -> Result<()> {
        let (mut client, mut host) = pair()?;
        let mut control = [5; 32];
        let prefix = client.seal_reliable(&mut control)?;
        assert!(host.open(&prefix, &mut { control }).is_err());
        for _ in 0..200 {
            let mut bytes = [9; 32];
            let tag = client.seal(&mut bytes)?;
            host.open(&tag, &mut bytes)?;
        }
        client.datagram.started -= ROTATE_TIME;
        let mut bytes = [8; 32];
        let tag = client.seal(&mut bytes)?;
        host.open(&tag, &mut bytes)?;
        host.open_reliable(&prefix, &mut control)?;
        assert_eq!(control, [5; 32]);
        assert!(host.open_reliable(&prefix, &mut control).is_err());
        Ok(())
    }

    #[test]
    fn viewer_grant_requires_matching_signed_request() -> Result<()> {
        use crate::{
            approval::{Purpose, viewer_subject},
            spectator::Issuer,
        };
        use p256::ecdsa::{Signature, SigningKey, signature::Signer};
        let (client, host) = pair()?;
        let key = SigningKey::from_bytes(&[2; 32].into()).map_err(|_| Error::Invalid)?;
        let mut authority = host.authority(key.verifying_key().to_sec1_point(false).as_bytes())?;
        let viewer = [6; 32];
        let issuer = Issuer::new()?;
        for link in [[5; 32], viewer] {
            let challenge =
                authority.challenge(Purpose::ApproveSpectator, viewer_subject(&viewer))?;
            assert_eq!(
                &challenge.signing_payload()[21..53],
                client.approval_binding()
            );
            let id = challenge.request_id();
            let signature: Signature = key
                .try_sign(challenge.signing_payload())
                .map_err(|_| Error::Auth)?;
            authority.verify(id, signature.to_der().as_bytes())?;
            let invitation = authority.invite(&host, id, &issuer, &link);
            if link != viewer {
                assert!(invitation.is_err());
                continue;
            }
            let invitation = invitation?;
            let token = *invitation.token();
            let (grant, revocation) = issuer.redeem(invitation, &token, &viewer)?;
            assert!(grant.is_active());
            assert!(authority.invite(&host, id, &issuer, &link).is_err());
            revocation.revoke();
            assert!(!grant.is_active());
        }
        Ok(())
    }

    proptest! {
        #[test]
        fn replay_matches_set(seqs in prop::collection::vec(0u64..300, 1..200)) {
            let mut window = Replay::default();
            let mut seen = std::collections::HashSet::new();
            let mut high = 0;
            for s in seqs {
                let allowed = high < s+128 && !seen.contains(&s);
                let update = window.advance(s);
                prop_assert_eq!(update.is_ok(), allowed);
                if let Ok(next) = update {
                    window = next;
                    high = high.max(s);
                    seen.insert(s);
                }
            }
        }
    }
}
