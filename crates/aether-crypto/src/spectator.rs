//! Single-use Ed25519 capabilities. One issuer per host session. The protected
//! role is a literal in the signed transcript, never a client-supplied enum.
//! The TLS exporter comes from the authenticated viewer connection itself.
use crate::{Error, LockedBytes, Result, random};
use ed25519_dalek::{Signature, Signer, SigningKey};
use sha2::{Digest, Sha256};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const SCOPE: &[u8; 16] = b"AD/1 viewer only";
pub const TOKEN_LEN: usize = 128;
const INVITE_TTL: Duration = Duration::from_secs(60);

pub struct Issuer {
    seed: LockedBytes,
}

pub struct Invitation {
    deadline: Instant,
    id: [u8; 16],
    token: [u8; TOKEN_LEN],
}

impl Invitation {
    pub fn token(&self) -> &[u8; TOKEN_LEN] {
        &self.token
    }
    pub fn id(&self) -> [u8; 16] {
        self.id
    }
}

pub struct ReadOnlyGrant {
    id: [u8; 16],
    revoked: Arc<AtomicBool>,
}
impl ReadOnlyGrant {
    pub fn id(&self) -> [u8; 16] {
        self.id
    }
    pub fn is_active(&self) -> bool {
        !self.revoked.load(Ordering::Acquire)
    }
}

/// Keep on the host. Dropping this handle invalidates the grant.
pub struct Revocation(Arc<AtomicBool>);
impl Revocation {
    pub fn revoke(&self) {
        self.0.store(true, Ordering::Release);
    }
}
impl Drop for Revocation {
    fn drop(&mut self) {
        self.revoke();
    }
}

impl Issuer {
    pub fn new() -> Result<Self> {
        let mut seed = LockedBytes::new(32)?;
        random(&mut seed)?;
        Ok(Self { seed })
    }

    fn signing_key(&self) -> Result<SigningKey> {
        Ok(SigningKey::from_bytes(
            self.seed[..].try_into().map_err(|_| Error::Invalid)?,
        ))
    }

    /// Call only after a trusted approval. Send the token to that connection
    /// and retain the invitation here until redemption or cancellation.
    pub fn issue(&self, tls_exporter: &[u8; 32]) -> Result<Invitation> {
        let mut id = [0; 16];
        random(&mut id)?;
        let mut token = [0; TOKEN_LEN];
        token[..16].copy_from_slice(SCOPE);
        token[16..32].copy_from_slice(&id);
        token[32..64].copy_from_slice(&Sha256::digest(tls_exporter));
        let sig = self.signing_key()?.sign(&token[..64]);
        token[64..].copy_from_slice(&sig.to_bytes());
        Ok(Invitation {
            deadline: Instant::now() + INVITE_TTL,
            id,
            token,
        })
    }

    pub fn redeem(
        &self,
        invite: Invitation,
        received: &[u8],
        tls_exporter: &[u8; 32],
    ) -> Result<(ReadOnlyGrant, Revocation)> {
        if Instant::now() >= invite.deadline {
            return Err(Error::Expired);
        }
        if received.len() != TOKEN_LEN
            || &received[..16] != SCOPE
            || received[16..32] != invite.id
            || received[32..64] != Sha256::digest(tls_exporter)[..]
        {
            return Err(Error::Auth);
        }
        let sig = Signature::from_slice(&received[64..]).map_err(|_| Error::Auth)?;
        self.signing_key()?
            .verifying_key()
            .verify_strict(&received[..64], &sig)
            .map_err(|_| Error::Auth)?;
        let revoked = Arc::new(AtomicBool::new(false));
        Ok((
            ReadOnlyGrant {
                id: invite.id,
                revoked: revoked.clone(),
            },
            Revocation(revoked),
        ))
    }
}
