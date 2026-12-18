use crate::{Error, Packet, PacketType, SPECTATOR_ALLOWED};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Host,
    Player,
    SpectatorReadOnly,
}
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    #[default]
    Disconnected,
    Pairing,
    Authenticated,
    Streaming,
    Closed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Begin,
    KeysConfirmed,
    Start,
    Pause,
    Close,
}
#[derive(Debug, Default)]
pub struct SessionState(State);
impl SessionState {
    pub fn state(&self) -> State {
        self.0
    }
    pub fn transition(&mut self, event: Event) -> Result<State, Error> {
        use State::*;
        self.0 = match (self.0, event) {
            (Disconnected, Event::Begin) => Pairing,
            (Pairing, Event::KeysConfirmed) | (Streaming, Event::Pause) => Authenticated,
            (Authenticated, Event::Start) => Streaming,
            (_, Event::Close) => Closed,
            _ => return Err(Error::Transition),
        };
        Ok(self.0)
    }
    /// Peer role must come from the connection capability. Treat the spectator bit as a
    /// downgrade of outgoing media restrictions only, never as a client credential.
    pub fn receive(&self, peer: Role, packet: Packet<'_>, stream: bool) -> Result<(), Error> {
        let kind = packet.kind();
        if packet.reliable() != stream {
            return Err(Error::Flags);
        }
        if peer == Role::SpectatorReadOnly {
            return Err(Error::Forbidden);
        }
        if !(self.0 == State::Streaming
            || self.0 == State::Authenticated && kind == PacketType::Control)
        {
            return Err(Error::Transition);
        }
        if (kind.input() && peer != Role::Player) || (kind.media() && peer != Role::Host) {
            return Err(Error::Forbidden);
        }
        Ok(())
    }
    pub fn can_fan_out(&self, packet: Packet<'_>) -> bool {
        self.0 == State::Streaming
            && packet.kind().media()
            && packet.header().flags & SPECTATOR_ALLOWED != 0
    }
}

/// One instance per unordered channel. Do not apply MOVE watermarks to edge streams.
#[derive(Default, Clone, Copy, Debug)]
pub struct Sequence {
    newest: Option<u32>,
}
impl Sequence {
    pub fn advance(&mut self, next: u32) -> Result<(), Error> {
        if let Some(prev) = self.newest {
            let delta = next.wrapping_sub(prev);
            if delta == 0 || delta >= 1 << 31 {
                return Err(Error::Stale);
            }
        }
        self.newest = Some(next);
        Ok(())
    }
}
