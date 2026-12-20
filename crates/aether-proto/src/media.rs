//! Direct LAN stream profile. Size-bounded before the first codec allocation.
use crate::{END_OF_FRAME, Error, KEY_FRAME, Packet, PacketType, RELIABLE};
pub const CHUNK: usize = 1000;
pub const LIMIT: usize = 512 * 1024;
pub const READY: u8 = 4;
/// The optional v1 parity envelope holds an original's size plus its full header.
pub const READY_FEC: u8 = 6;
pub const PROTECTED_CHUNK: usize = 998;
const _: () = assert!(LIMIT.div_ceil(PROTECTED_CHUNK) <= 9 * 64);
pub const REFRESH: u8 = 5;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoMode {
    pub width: u16,
    pub height: u16,
    pub rate: u16,
    pub codec: u8,
}
impl VideoMode {
    pub fn bytes(self) -> [u8; 8] {
        let [a, b] = self.width.to_le_bytes();
        let [c, d] = self.height.to_le_bytes();
        let [e, f] = self.rate.to_le_bytes();
        [3, self.codec, a, b, c, d, e, f]
    }
    pub fn parse(packet: Packet<'_>) -> Result<Self, Error> {
        let [3, codec, a, b, c, d, e, f] = *packet.payload() else {
            return Err(Error::Length);
        };
        let m = Self {
            width: u16::from_le_bytes([a, b]),
            height: u16::from_le_bytes([c, d]),
            rate: u16::from_le_bytes([e, f]),
            codec,
        };
        if packet.kind() != PacketType::Control
            || packet.header().flags != RELIABLE
            || !(1..=3).contains(&codec)
            || ![m.width, m.height]
                .iter()
                .all(|n| (2..=8192).contains(n) && n.is_multiple_of(2))
            || ![60, 90, 120, 144].contains(&m.rate)
        {
            return Err(Error::Protocol);
        }
        Ok(m)
    }
}

/// Playout favors the newest frame. Reorder within one access unit. No
/// partial NAL units reach a hardware decoder, even with a missing first slice.
#[derive(Default)]
pub struct Assembly {
    pts: Option<u64>,
    seen: [u64; 9],
    count: usize,
    total: usize,
    key: bool,
    last: usize,
    done: bool,
}
impl Assembly {
    pub fn push(&mut self, p: Packet<'_>, out: &mut [u8]) -> Result<Option<usize>, Error> {
        self.fragment::<CHUNK>(p, out)
    }
    pub fn push_protected(
        &mut self,
        p: Packet<'_>,
        out: &mut [u8],
    ) -> Result<Option<usize>, Error> {
        self.fragment::<PROTECTED_CHUNK>(p, out)
    }
    fn fragment<const WIDTH: usize>(
        &mut self,
        p: Packet<'_>,
        out: &mut [u8],
    ) -> Result<Option<usize>, Error> {
        if p.kind() != PacketType::VideoSlice {
            return Err(Error::Channel);
        }
        let h = p.header();
        let [a, b, c, d, rest @ ..] = p.payload() else {
            return Err(Error::Length);
        };
        let index = u16::from_le_bytes([*a, *b]) as usize;
        let count = u16::from_le_bytes([*c, *d]) as usize;
        let key = h.flags & KEY_FRAME != 0;
        let last = index + 1 == count;
        let start = index * WIDTH;
        let end = start + rest.len();
        if rest.is_empty()
            || index >= count
            || count > LIMIT.div_ceil(WIDTH)
            || rest.len() > WIDTH
            || (!last && rest.len() != WIDTH)
            || last != (h.flags & END_OF_FRAME != 0)
            || end > LIMIT
            || end > out.len()
        {
            return Err(Error::Length);
        }
        if self.pts.is_none_or(|v| h.timestamp_us > v) {
            *self = Self {
                pts: Some(h.timestamp_us),
                total: count,
                key,
                ..Self::default()
            };
        }
        if self.pts != Some(h.timestamp_us) || self.done {
            return Ok(None);
        }
        if self.total != count || self.key != key {
            return Err(Error::Protocol);
        }
        let word = &mut self.seen[index / 64];
        let bit = 1u64 << (index % 64);
        if *word & bit != 0 {
            return Ok(None);
        }
        *word |= bit;
        self.count += 1;
        out[start..end].copy_from_slice(rest);
        if last {
            self.last = end
        }
        self.done = self.count == count;
        Ok(self.done.then_some(self.last))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::PacketHeader;
    #[test]
    fn no_partial_units() -> Result<(), Error> {
        let mut dst = [0; 2000];
        let mut a = Assembly::default();
        for (pts, index, expected) in [
            (10, 1, None),
            (10, 1, None),
            (11, 1, None),
            (10, 0, None),
            (11, 0, Some(1500)),
            (11, 0, None),
        ] {
            let mut bytes = [0u8; 1024];
            let len = if index == 1 { 504 } else { 1004 };
            let payload = PacketHeader::new(PacketType::VideoSlice, index * 2, 1, pts, len)?
                .write(&mut bytes)?;
            payload[..4].copy_from_slice(&[index as u8, 0, 2, 0]);
            payload[4..].fill(pts as u8);
            assert_eq!(
                a.push(Packet::parse(&bytes[..20 + len])?, &mut dst)?,
                expected
            );
        }
        assert_eq!(&dst[..1500], &[11; 1500]);
        Ok(())
    }
}
