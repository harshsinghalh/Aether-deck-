use crate::{Error, TouchContactWire};
pub const MAX_TOUCHES: usize = 10;
pub const STALL_US: u64 = 150_000;
pub const DOWN: u8 = 0;
pub const MOVE: u8 = 1;
pub const UP: u8 = 2;
pub const CANCEL: u8 = 3;

#[derive(Clone, Copy, Debug)]
pub struct TouchFrame<'a>(&'a [TouchContactWire]);
impl<'a> TouchFrame<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let contacts: &[TouchContactWire] =
            bytemuck::try_cast_slice(bytes).map_err(|_| Error::Contact)?;
        Self::new(contacts)
    }
    pub fn new(contacts: &'a [TouchContactWire]) -> Result<Self, Error> {
        if !(1..=MAX_TOUCHES).contains(&contacts.len()) {
            return Err(Error::Contact);
        }
        let mut seen = 0u16;
        for c in contacts {
            if usize::from(c.pointer_id) >= MAX_TOUCHES
                || c.action > CANCEL
                || seen & (1 << c.pointer_id) != 0
                || (c.action == CANCEL && contacts.len() != 1)
            {
                return Err(Error::Contact);
            }
            seen |= 1 << c.pointer_id;
        }
        Ok(Self(contacts))
    }
    pub fn contacts(&self) -> &'a [TouchContactWire] {
        self.0
    }
    pub fn reliable(&self) -> bool {
        self.0.iter().any(|c| c.action != MOVE)
    }
    pub fn bytes(&self) -> &'a [u8] {
        bytemuck::cast_slice(self.0)
    }
}

/// Atomically validate a batch before injection. Use local receive time, never remote PTS.
#[derive(Default, Clone, Copy, Debug)]
pub struct TouchState {
    mask: u16,
    last_us: Option<u64>,
}
impl TouchState {
    pub fn active_mask(&self) -> u16 {
        self.mask
    }
    pub fn apply(&mut self, frame: TouchFrame<'_>, now_us: u64) -> Result<(), Error> {
        if self.last_us.is_some_and(|t| now_us < t) {
            return Err(Error::Stale);
        }
        let mut mask = self.mask;
        for c in frame.contacts() {
            let bit = 1u16 << c.pointer_id;
            match (c.action, mask & bit != 0) {
                (DOWN, false) => mask |= bit,
                (MOVE, true) => {}
                (UP, true) => mask &= !bit,
                (CANCEL, _) => mask = 0,
                _ => return Err(Error::Transition),
            }
        }
        self.mask = mask;
        self.last_us = Some(now_us);
        Ok(())
    }
    pub fn disconnect(&mut self) -> u16 {
        self.last_us = None;
        std::mem::take(&mut self.mask)
    }
    /// The caller must send ACTION_CANCEL to the operating system when this returns nonzero.
    pub fn expire(&mut self, now_us: u64) -> u16 {
        if self
            .last_us
            .is_some_and(|t| now_us.saturating_sub(t) > STALL_US)
        {
            self.disconnect()
        } else {
            0
        }
    }
}
