//! Host issues one consumable challenge. Only the OOB QR carries the
//! 128-bit secret. The three network messages are shareP, shareV+confirmV,
//! and confirmP, with both X25519 public keys bound in the PAKE transcript.
use crate::{Error, LockedBytes, Result, expand, random};
use chacha20::ChaCha20Rng;
use sha2::{Digest, Sha256};
use spake2plus::{
    ConfirmP, ConfirmV, Context, P256Sha256 as Suite, Prover, ProverSecret, ShareP, ShareV,
    SharedKey, Verifier, VerifierConfirming, rand_core::SeedableRng,
};
use std::{
    net::{IpAddr, Ipv6Addr, SocketAddr},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub const QR_LEN: usize = 102;
const MAGIC: &[u8; 4] = b"ADP\x01";
const TTL: Duration = Duration::from_secs(120);

fn check_age(created: Instant) -> Result<()> {
    if created.elapsed() >= TTL {
        return Err(Error::Expired);
    }
    Ok(())
}

fn local(addr: SocketAddr) -> Result<()> {
    let local = match addr.ip().to_canonical() {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local(),
    };
    if addr.port() == 0 || !local || matches!(addr, SocketAddr::V6(v6) if v6.scope_id() != 0) {
        return Err(Error::Invalid);
    }
    Ok(())
}

/// Check the address policy before connecting. Verify the pinned certificate
/// at the TLS boundary even if using a local IP address.
pub fn destination(qr: &[u8]) -> Result<(SocketAddr, [u8; 32])> {
    if qr.len() != QR_LEN || &qr[..4] != MAGIC {
        return Err(Error::Invalid);
    }
    let ip: [u8; 16] = qr[4..20].try_into().map_err(|_| Error::Invalid)?;
    let addr = SocketAddr::new(
        Ipv6Addr::from(ip).to_canonical(),
        u16::from_be_bytes([qr[20], qr[21]]),
    );
    local(addr)?;
    Ok((addr, qr[54..86].try_into().map_err(|_| Error::Invalid)?))
}

fn identity() -> Result<(LockedBytes, [u8; 32])> {
    let mut key = LockedBytes::new(32)?;
    random(&mut key)?;
    let public = x25519_dalek::x25519(
        key[..].try_into().map_err(|_| Error::Invalid)?,
        x25519_dalek::X25519_BASEPOINT_BYTES,
    );
    Ok((key, public))
}

fn rng() -> Result<ChaCha20Rng> {
    let mut seed = Zeroizing::new([0; 32]);
    random(&mut seed[..])?;
    Ok(ChaCha20Rng::from_seed(*seed))
}

fn context(qr: &[u8], client: &[u8; 32]) -> Result<([u8; 32], ProverSecret<Suite>)> {
    let hash: [u8; 32] = Sha256::new()
        .chain_update(b"AetherDeck/1 SPAKE2+ P256 SHA256")
        .chain_update(&qr[..86])
        .chain_update(client)
        .finalize()
        .into();
    // Input is uniformly random, never a human password or the short SAS.
    let mut wide = Zeroizing::new([0; 80]);
    expand(
        &qr[86..],
        &hash,
        b"AetherDeck/1 registration",
        &mut wide[..],
    )?;
    Ok((
        hash,
        ProverSecret::from_pbkdf_output(&wide[..]).map_err(|_| Error::Invalid)?,
    ))
}

fn transcript(hash: &[u8; 32]) -> Context<'_> {
    Context {
        context: hash,
        prover_id: b"handheld",
        verifier_id: b"host",
    }
}

pub struct HostOffer {
    created: Instant,
    local_key: LockedBytes,
    qr: LockedBytes,
}

impl HostOffer {
    pub fn new(addr: SocketAddr, cert_sha256: [u8; 32]) -> Result<Self> {
        local(addr)?;
        let mut qr = LockedBytes::new(QR_LEN)?;
        let (local_key, public) = identity()?;
        qr[..4].copy_from_slice(MAGIC);
        let ip = match addr.ip() {
            IpAddr::V4(v4) => v4.to_ipv6_mapped(),
            IpAddr::V6(v6) => v6,
        };
        qr[4..20].copy_from_slice(&ip.octets());
        qr[20..22].copy_from_slice(&addr.port().to_be_bytes());
        qr[22..54].copy_from_slice(&public);
        qr[54..86].copy_from_slice(&cert_sha256);
        random(&mut qr[86..])?;
        Ok(Self {
            created: Instant::now(),
            local_key,
            qr,
        })
    }

    /// Feed directly to a QR binary segment encoder. Never send over the network.
    pub fn qr(&self) -> &[u8] {
        &self.qr
    }

    /// Consumes this offer even on malformed input. Regenerate on failure.
    pub fn accept(self, hello: &[u8]) -> Result<(HostPending, [u8; 97])> {
        check_age(self.created)?;
        if hello.len() != 97 {
            return Err(Error::Invalid);
        }
        let peer = hello[..32].try_into().map_err(|_| Error::Invalid)?;
        let (hash, secret) = context(&self.qr, &peer)?;
        let (state, share) =
            Verifier::start(&secret.verifier_record(), &transcript(&hash), &mut rng()?);
        let (verify, confirm) = state
            .receive(&ShareP::from_bytes(&hello[32..]).map_err(|_| Error::Auth)?)
            .map_err(|_| Error::Auth)?;
        let mut reply = [0; 97];
        reply[..65].copy_from_slice(share.as_bytes());
        reply[65..].copy_from_slice(confirm.as_bytes());
        let pending = Pending {
            created: self.created,
            local_key: self.local_key,
            peer,
            hash,
            client: false,
        };
        Ok((HostPending { verify, pending }, reply))
    }
}

struct Pending {
    created: Instant,
    local_key: LockedBytes,
    peer: [u8; 32],
    hash: [u8; 32],
    client: bool,
}

impl Pending {
    fn complete(self, shared: SharedKey<Suite>) -> Result<Comparison> {
        check_age(self.created)?;
        let mut psk = LockedBytes::new(32)?;
        expand(
            shared.as_bytes(),
            &self.hash,
            b"AetherDeck/1 IKpsk2",
            &mut psk,
        )?;
        let mut bytes = [0; 3];
        expand(
            shared.as_bytes(),
            &self.hash,
            b"AetherDeck/1 SAS",
            &mut bytes,
        )?;
        let mut sas = [0; 6];
        let digits = b"0123456789ABCDEF";
        for (chunk, b) in sas.chunks_exact_mut(2).zip(bytes) {
            chunk[0] = digits[usize::from(b >> 4)];
            chunk[1] = digits[usize::from(b & 15)];
        }
        let paired = Paired {
            local_key: self.local_key,
            peer: self.peer,
            psk,
            client: self.client,
        };
        Ok(Comparison {
            created: self.created,
            sas,
            paired,
        })
    }
}

pub struct HostPending {
    verify: VerifierConfirming<Suite>,
    pending: Pending,
}

impl HostPending {
    pub fn finish(self, proof: &[u8]) -> Result<Comparison> {
        let proof = ConfirmP::from_bytes(proof).map_err(|_| Error::Auth)?;
        self.pending
            .complete(self.verify.finish(&proof).map_err(|_| Error::Auth)?)
    }
}

pub struct ClientOffer {
    prove: Prover<Suite>,
    pending: Pending,
}

impl ClientOffer {
    pub fn start(qr: &[u8], observed_cert_sha256: [u8; 32]) -> Result<(Self, [u8; 97])> {
        let (_, pin) = destination(qr)?;
        if !bool::from(pin.ct_eq(&observed_cert_sha256)) {
            return Err(Error::Auth);
        }
        let peer = qr[22..54].try_into().map_err(|_| Error::Invalid)?;
        let (local_key, public) = identity()?;
        let (hash, secret) = context(qr, &public)?;
        let (prove, share) = Prover::start(&secret, &transcript(&hash), &mut rng()?);
        let mut hello = [0; 97];
        hello[..32].copy_from_slice(&public);
        hello[32..].copy_from_slice(share.as_bytes());
        let pending = Pending {
            created: Instant::now(),
            local_key,
            peer,
            hash,
            client: true,
        };
        Ok((Self { prove, pending }, hello))
    }

    pub fn finish(self, reply: &[u8]) -> Result<(Comparison, [u8; 32])> {
        if reply.len() != 97 {
            return Err(Error::Invalid);
        }
        let share = ShareV::from_bytes(&reply[..65]).map_err(|_| Error::Auth)?;
        let confirm = ConfirmV::from_bytes(&reply[65..]).map_err(|_| Error::Auth)?;
        let (proof, shared) = self
            .prove
            .receive(&share)
            .and_then(|state| state.finish(&confirm))
            .map_err(|_| Error::Auth)?;
        Ok((self.pending.complete(shared)?, *proof.as_bytes()))
    }
}

pub struct Comparison {
    created: Instant,
    sas: [u8; 6],
    paired: Paired,
}

impl Comparison {
    pub fn sas(&self) -> [u8; 6] {
        self.sas
    }
    /// Require the six characters observed out of band on the other display.
    pub fn confirm(self, observed: &[u8; 6]) -> Result<Paired> {
        check_age(self.created)?;
        if !bool::from(self.sas.ct_eq(observed)) {
            return Err(Error::Auth);
        }
        Ok(self.paired)
    }
}

pub struct Paired {
    pub(crate) local_key: LockedBytes,
    pub(crate) peer: [u8; 32],
    pub(crate) psk: LockedBytes,
    pub(crate) client: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expires_even_if_qr_is_still_visible() -> Result<()> {
        let mut host = HostOffer::new(([127, 0, 0, 1], 4242).into(), [2; 32])?;
        host.created -= TTL;
        assert!(matches!(host.accept(&[]), Err(Error::Expired)));
        Ok(())
    }
}
