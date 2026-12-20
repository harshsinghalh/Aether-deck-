#![forbid(unsafe_code, unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Host-local bounded fan-out. One physical allocation regardless of viewer count.
//! A grant is already bound to a viewer by the TLS exporter used at redemption.
//! The writer must submit data only on that same authenticated connection.
use aether_crypto::{LockedBytes, spectator::ReadOnlyGrant};
use aether_proto::{Packet, SessionState};
use std::{collections::VecDeque, sync::Arc};

pub mod viewer;
#[cfg(feature = "webtransport")]
pub mod webtransport;

pub const MAX_VIEWERS: usize = 4;
const QUEUE_DEPTH: usize = 48;
pub type ViewerId = [u8; 16];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("spectator limit reached")]
    Full,
    #[error("viewer permission missing or revoked")]
    Revoked,
    #[error("packet not authorized for spectators")]
    Denied,
    #[error("invalid packet")]
    Invalid(#[from] aether_proto::Error),
}
struct Viewer {
    grant: ReadOnlyGrant,
    media: VecDeque<Arc<LockedBytes>>,
    dropped: u64,
}

#[derive(Default)]
pub struct FanOut {
    viewers: Vec<Viewer>,
}
impl FanOut {
    fn prune(&mut self) {
        self.viewers.retain(|v| v.grant.is_active());
    }
    pub fn count(&self) -> usize {
        self.viewers.iter().filter(|v| v.grant.is_active()).count()
    }
    pub fn subscribe(&mut self, grant: ReadOnlyGrant) -> Result<ViewerId, Error> {
        self.prune();
        if !grant.is_active() {
            return Err(Error::Revoked);
        }
        let id = grant.id();
        if self.viewers.len() >= MAX_VIEWERS {
            return Err(Error::Full);
        }
        if self.viewers.iter().any(|v| v.grant.id() == id) {
            return Err(Error::Denied);
        }
        self.viewers.push(Viewer {
            grant,
            media: VecDeque::with_capacity(QUEUE_DEPTH),
            dropped: 0,
        });
        Ok(id)
    }
    pub fn remove(&mut self, id: ViewerId) {
        self.viewers
            .retain(|v| v.grant.id() != id && v.grant.is_active())
    }
    pub fn clear(&mut self) {
        self.viewers.clear()
    }
    /// Call only on the trusted host media path, never on incoming client data.
    /// Dropping the oldest datagram bounds latency for a slow viewer.
    pub fn publish(
        &mut self,
        state: &SessionState,
        wire: Arc<LockedBytes>,
    ) -> Result<usize, Error> {
        self.prune();
        if !state.can_fan_out(Packet::parse(&wire)?) {
            return Err(Error::Denied);
        }
        for viewer in &mut self.viewers {
            if viewer.media.len() == QUEUE_DEPTH {
                viewer.media.pop_front();
                viewer.dropped = viewer.dropped.saturating_add(1);
            }
            viewer.media.push_back(Arc::clone(&wire));
        }
        Ok(self.viewers.len())
    }
    pub fn dropped(&self, id: ViewerId) -> Option<u64> {
        self.viewers
            .iter()
            .find(|v| v.grant.id() == id && v.grant.is_active())
            .map(|v| v.dropped)
    }
    /// Scoped, nonblocking submission. No queued buffer can escape this method.
    /// Revocation stops subsequent submissions. It cannot retract prior network sends.
    pub fn submit<T>(
        &mut self,
        id: ViewerId,
        send: impl FnOnce(&[u8]) -> T,
    ) -> Result<Option<T>, Error> {
        Ok(self.take(id)?.map(|bytes| send(&bytes)))
    }

    fn take(&mut self, id: ViewerId) -> Result<Option<Arc<LockedBytes>>, Error> {
        self.prune();
        let viewer = self
            .viewers
            .iter_mut()
            .find(|v| v.grant.id() == id)
            .ok_or(Error::Revoked)?;
        let Some(bytes) = viewer.media.pop_front() else {
            return Ok(None);
        };
        if !viewer.grant.is_active() {
            viewer.media.clear();
            return Err(Error::Revoked);
        }
        Ok(Some(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aether_crypto::spectator::{Issuer, Revocation};
    use aether_proto::{Event, HEADER_LEN, PacketHeader, PacketType, SPECTATOR_ALLOWED};
    type Test = Result<(), Box<dyn std::error::Error>>;
    fn grant(issuer: &Issuer) -> Result<(ReadOnlyGrant, Revocation), aether_crypto::Error> {
        let exporter = [8; 32];
        let invitation = issuer.issue(&exporter)?;
        let token = *invitation.token();
        issuer.redeem(invitation, &token, &exporter)
    }
    fn packet(
        kind: PacketType,
        flags: u16,
    ) -> Result<Arc<LockedBytes>, Box<dyn std::error::Error>> {
        let mut wire = LockedBytes::new(HEADER_LEN + 4)?;
        PacketHeader::new(kind, flags, 0, 1, 4)?
            .write(&mut wire)?
            .copy_from_slice(&[9, 8, 7, 6]);
        Ok(Arc::new(wire))
    }
    #[test]
    fn shared_storage_cap_revocation_and_backpressure() -> Test {
        let mut fan = FanOut::default();
        let issuer = Issuer::new()?;
        let mut handles = Vec::new();
        for _ in 0..MAX_VIEWERS {
            let (grant, handle) = grant(&issuer)?;
            let id = fan.subscribe(grant)?;
            handles.push((id, handle));
        }
        let (fifth, _keep) = grant(&issuer)?;
        assert!(matches!(fan.subscribe(fifth), Err(Error::Full)));
        let mut state = SessionState::default();
        let shared = packet(PacketType::VideoSlice, SPECTATOR_ALLOWED)?;
        assert!(fan.publish(&state, shared.clone()).is_err());
        for e in [Event::Begin, Event::KeysConfirmed, Event::Start] {
            state.transition(e)?;
        }
        assert!(
            fan.publish(&state, packet(PacketType::AudioOpus, 0)?)
                .is_err()
        );
        assert!(fan.publish(&state, packet(PacketType::Gyro, 0)?).is_err());
        assert_eq!(fan.publish(&state, shared.clone())?, MAX_VIEWERS);
        assert_eq!(Arc::strong_count(&shared), 5);
        for (id, _) in &handles {
            assert_eq!(
                fan.submit(*id, |wire| wire.as_ptr())?,
                Some(shared.as_ptr())
            );
        }
        assert_eq!(Arc::strong_count(&shared), 1);
        for _ in 0..QUEUE_DEPTH + 1 {
            fan.publish(&state, shared.clone())?;
        }
        let (id, handle) = &handles[0];
        assert_eq!(fan.dropped(*id), Some(1));
        handle.revoke();
        assert!(matches!(fan.submit(*id, |_| 42), Err(Error::Revoked)));
        assert_eq!(fan.count(), 3);
        drop(handles);
        assert_eq!(fan.count(), 0);
        fan.clear();
        assert_eq!(Arc::strong_count(&shared), 1);
        Ok(())
    }
}
