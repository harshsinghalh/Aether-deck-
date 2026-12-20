//! Verify one privileged action against a previously pinned P-256 identity.
//! Every request is bound to the active Noise transcript, expected scope,
//! subject, key and a new random nonce. The caller never supplies a verdict.
use crate::{
    Error, Result, random,
    session::Session,
    spectator::{Invitation, Issuer},
};
use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

pub const CHALLENGE_LEN: usize = 117;
pub const APPROVAL_TTL: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Purpose {
    StartPrivate = 1,
    UnlockHost = 2,
    ApproveSpectator = 3,
}

/// The signing payload is deliberately immutable. Show the action and subject
/// from this same value when prompting for Windows Hello or Android biometrics.
pub struct Challenge {
    payload: [u8; CHALLENGE_LEN],
    request_id: u64,
    purpose: Purpose,
    subject_id: u64,
    issued: Instant,
}
impl Challenge {
    pub fn request_id(&self) -> u64 {
        self.request_id
    }
    pub fn purpose(&self) -> Purpose {
        self.purpose
    }
    pub fn subject_id(&self) -> u64 {
        self.subject_id
    }
    pub fn signing_payload(&self) -> &[u8; CHALLENGE_LEN] {
        &self.payload
    }
    pub fn remaining(&self) -> Duration {
        APPROVAL_TTL.saturating_sub(self.issued.elapsed())
    }
    fn check_live(&self) -> Result<()> {
        if self.remaining().is_zero() {
            Err(Error::Expired)
        } else {
            Ok(())
        }
    }
}

/// Keep one authority for the trusted device on this session. Obtain the
/// key during authenticated pairing, never from the approval response.
pub struct Authority {
    identity: VerifyingKey,
    fingerprint: [u8; 32],
    binding: [u8; 32],
    pending: Option<Challenge>,
    verified: Option<Challenge>,
}

impl Session {
    /// Public Noise transcript hash, for local challenge validation on the peer.
    pub fn approval_binding(&self) -> &[u8; 32] {
        &self.binding
    }

    pub fn authority(&self, pinned_sec1: &[u8]) -> Result<Authority> {
        Authority::new(self.binding, pinned_sec1)
    }
}

impl Authority {
    fn new(binding: [u8; 32], pinned_sec1: &[u8]) -> Result<Self> {
        if pinned_sec1.len() != 65 || pinned_sec1[0] != 4 {
            return Err(Error::Invalid);
        }
        let identity = VerifyingKey::from_sec1_bytes(pinned_sec1).map_err(|_| Error::Invalid)?;
        Ok(Self {
            identity,
            fingerprint: Sha256::digest(pinned_sec1).into(),
            binding,
            pending: None,
            verified: None,
        })
    }

    /// Starting a new approval cancels all earlier pending or verified requests.
    pub fn challenge(&mut self, purpose: Purpose, subject_id: u64) -> Result<&Challenge> {
        self.cancel();
        let mut payload = [0; CHALLENGE_LEN];
        payload[..4].copy_from_slice(b"ADA\x01");
        payload[4] = purpose as u8;
        // The frozen control ABI reserves zero for unprivileged actions.
        while payload[5..13] == [0; 8] {
            random(&mut payload[5..13])?;
        }
        let request_id = u64::from_be_bytes(payload[5..13].try_into().map_err(|_| Error::Invalid)?);
        payload[13..21].copy_from_slice(&subject_id.to_be_bytes());
        payload[21..53].copy_from_slice(&self.binding);
        payload[53..85].copy_from_slice(&self.fingerprint);
        random(&mut payload[85..])?;
        Ok(self.pending.insert(Challenge {
            payload,
            request_id,
            purpose,
            subject_id,
            issued: Instant::now(),
        }))
    }

    /// Verify a strict DER ECDSA-SHA256 signature. Every attempt is final,
    /// including a malformed signature or a mismatched request id.
    pub fn verify(&mut self, request_id: u64, signature_der: &[u8]) -> Result<()> {
        self.verified = None;
        let request = self.pending.take().ok_or(Error::Auth)?;
        request.check_live()?;
        if request_id != request.request_id || signature_der.len() > 72 {
            return Err(Error::Auth);
        }
        let sig = Signature::from_der(signature_der).map_err(|_| Error::Auth)?;
        self.identity
            .verify(&request.payload, &sig)
            .map_err(|_| Error::Auth)?;
        request.check_live()?;
        self.verified = Some(request);
        Ok(())
    }

    /// Perform exactly one matching operation. Failed dispatch also burns the approval.
    pub fn execute<T>(
        &mut self,
        session: &Session,
        request_id: u64,
        purpose: Purpose,
        subject_id: u64,
        operation: impl FnOnce() -> T,
    ) -> Result<T> {
        self.consume(session.binding, request_id, purpose, subject_id)?;
        Ok(operation())
    }

    fn consume(
        &mut self,
        binding: [u8; 32],
        request_id: u64,
        purpose: Purpose,
        subject_id: u64,
    ) -> Result<()> {
        let approved = self.verified.take().ok_or(Error::Auth)?;
        approved.check_live()?;
        if binding != self.binding
            || approved.request_id != request_id
            || approved.purpose != purpose
            || approved.subject_id != subject_id
        {
            return Err(Error::Auth);
        }
        Ok(())
    }

    /// Derive the displayed subject id from this viewer connection. Refuse to
    /// issue a grant for a different connection or a new host session.
    pub fn invite(
        &mut self,
        session: &Session,
        request_id: u64,
        issuer: &Issuer,
        viewer_exporter: &[u8; 32],
    ) -> Result<Invitation> {
        self.execute(
            session,
            request_id,
            Purpose::ApproveSpectator,
            viewer_subject(viewer_exporter),
            || issuer.issue(viewer_exporter),
        )?
    }

    pub fn cancel(&mut self) {
        self.pending = None;
        self.verified = None;
    }
}

pub fn viewer_subject(exporter: &[u8; 32]) -> u64 {
    let digest = Sha256::digest(exporter);
    let mut prefix = [0; 8];
    prefix.copy_from_slice(&digest[..8]);
    u64::from_be_bytes(prefix)
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::{SigningKey, signature::Signer};

    const SESSION: [u8; 32] = [7; 32];

    fn identity(byte: u8) -> Result<(SigningKey, Authority)> {
        let key = SigningKey::from_bytes(&[byte; 32].into()).map_err(|_| Error::Invalid)?;
        let authority =
            Authority::new(SESSION, key.verifying_key().to_sec1_point(false).as_bytes())?;
        Ok((key, authority))
    }

    fn signed(key: &SigningKey, authority: &mut Authority) -> Result<(u64, Vec<u8>)> {
        let request = authority.challenge(Purpose::StartPrivate, 41)?;
        let sig: Signature = key
            .try_sign(request.signing_payload())
            .map_err(|_| Error::Auth)?;
        Ok((request.request_id(), sig.to_der().as_bytes().to_owned()))
    }

    #[test]
    fn single_use_and_no_replay() -> Result<()> {
        let (key, mut a) = identity(1)?;
        let (id, sig) = signed(&key, &mut a)?;
        assert!(a.consume(SESSION, id, Purpose::StartPrivate, 41).is_err());
        a.verify(id, &sig)?;
        a.consume(SESSION, id, Purpose::StartPrivate, 41)?;
        assert!(a.consume(SESSION, id, Purpose::StartPrivate, 41).is_err());
        assert!(a.verify(id, &sig).is_err());
        let new_id = a.challenge(Purpose::StartPrivate, 41)?.request_id();
        assert!(a.verify(new_id, &sig).is_err());
        Ok(())
    }

    #[test]
    fn expiry_before_or_after_verification() -> Result<()> {
        let (key, mut a) = identity(2)?;
        let (id, sig) = signed(&key, &mut a)?;
        a.pending.as_mut().ok_or(Error::Invalid)?.issued -= APPROVAL_TTL;
        assert!(matches!(a.verify(id, &sig), Err(Error::Expired)));
        let (id, sig) = signed(&key, &mut a)?;
        a.verify(id, &sig)?;
        a.verified.as_mut().ok_or(Error::Invalid)?.issued -= APPROVAL_TTL;
        assert!(matches!(
            a.consume(SESSION, id, Purpose::StartPrivate, 41),
            Err(Error::Expired)
        ));
        Ok(())
    }

    #[test]
    fn reject_wrong_key_scope_subject_and_channel() -> Result<()> {
        let (key, mut a) = identity(3)?;
        let (other, _) = identity(4)?;
        let (id, sig) = signed(&other, &mut a)?;
        assert!(a.verify(id, &sig).is_err());
        for (session, purpose, subject) in [
            ([8; 32], Purpose::StartPrivate, 41),
            (SESSION, Purpose::ApproveSpectator, 41),
            (SESSION, Purpose::UnlockHost, 41),
            (SESSION, Purpose::StartPrivate, 42),
        ] {
            let (id, sig) = signed(&key, &mut a)?;
            a.verify(id, &sig)?;
            assert!(a.consume(session, id, purpose, subject).is_err());
            assert!(a.consume(SESSION, id, Purpose::StartPrivate, 41).is_err());
        }
        Ok(())
    }

    #[test]
    fn invalid_response_destroys_pending() -> Result<()> {
        let (key, mut a) = identity(5)?;
        let (id, sig) = signed(&key, &mut a)?;
        assert!(a.verify(id, &[0; 72]).is_err());
        assert!(a.verify(id, &sig).is_err());
        let (id, sig) = signed(&key, &mut a)?;
        assert!(a.verify(id ^ 1, &sig).is_err());
        assert!(a.verify(id, &sig).is_err());
        assert!(Authority::new(SESSION, &[0; 65]).is_err());
        Ok(())
    }
}
