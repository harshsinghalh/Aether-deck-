//! Local control settings. PC key labels are text, never commands or macros.
use crate::{Error, Packet, PacketType, RELIABLE};
pub const PROFILE: u8 = 7;
pub const APPLIED: u8 = 8;
pub const MAX_BYTES: usize = 292;
pub const SLOTS: usize = 9;
const PREFIX: usize = 11;
const SLOT_LEN: usize = 17;
const KEY_LEN: usize = 12;

pub fn valid_package(value: &str) -> bool {
    (3..=128).contains(&value.len())
        && value.contains('.')
        && value.split('.').all(|part| {
            part.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub x: u16,
    pub y: u16,
    pub key: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub package: String,
    pub revision: u32,
    pub layout: u8,
    pub size: u8,
    pub opacity: u8,
    pub deadzone: u8,
    pub bindings: [Option<Binding>; SLOTS],
}
impl Profile {
    pub fn new(package: &str) -> Self {
        Self {
            package: package.to_owned(),
            revision: 1,
            layout: 1,
            size: 100,
            opacity: 100,
            deadzone: 12,
            bindings: Default::default(),
        }
    }
    fn validate(&self) -> Result<(), Error> {
        if !valid_package(&self.package)
            || self.revision == 0
            || self.layout > 3
            || !(75..=120).contains(&self.size)
            || !(35..=100).contains(&self.opacity)
            || self.deadzone > 50
            || self
                .bindings
                .iter()
                .flatten()
                .any(|v| v.key.len() > KEY_LEN || !v.key.bytes().all(|b| (32..=126).contains(&b)))
        {
            return Err(Error::Protocol);
        }
        Ok(())
    }
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        self.validate()?;
        let offset = PREFIX + self.package.len();
        let mut out = vec![0; offset + SLOTS * SLOT_LEN];
        out[..2].copy_from_slice(&[PROFILE, 1]);
        out[2..6].copy_from_slice(&self.revision.to_le_bytes());
        out[6..PREFIX].copy_from_slice(&[
            self.layout,
            self.size,
            self.opacity,
            self.deadzone,
            self.package.len() as u8,
        ]);
        out[PREFIX..offset].copy_from_slice(self.package.as_bytes());
        for (slot, binding) in out[offset..].chunks_exact_mut(SLOT_LEN).zip(&self.bindings) {
            if let Some(b) = binding {
                slot[0] = 1;
                slot[1..3].copy_from_slice(&b.x.to_le_bytes());
                slot[3..5].copy_from_slice(&b.y.to_le_bytes());
                slot[5..5 + b.key.len()].copy_from_slice(b.key.as_bytes());
            }
        }
        Ok(out)
    }
    pub fn decode(input: &[u8]) -> Result<Self, Error> {
        if input.len() < PREFIX || input.len() > MAX_BYTES || input[..2] != [PROFILE, 1] {
            return Err(Error::Protocol);
        }
        let offset = PREFIX + input[10] as usize;
        if input.len() != offset + SLOTS * SLOT_LEN {
            return Err(Error::Length);
        }
        let mut profile = Self {
            package: std::str::from_utf8(&input[PREFIX..offset])
                .map_err(|_| Error::Protocol)?
                .to_owned(),
            revision: u32::from_le_bytes([input[2], input[3], input[4], input[5]]),
            layout: input[6],
            size: input[7],
            opacity: input[8],
            deadzone: input[9],
            bindings: Default::default(),
        };
        for (slot, binding) in input[offset..]
            .chunks_exact(SLOT_LEN)
            .zip(&mut profile.bindings)
        {
            if slot[0] == 0 && slot.iter().all(|b| *b == 0) {
                continue;
            }
            if slot[0] != 1 {
                return Err(Error::Protocol);
            }
            let key = std::str::from_utf8(&slot[5..])
                .map_err(|_| Error::Protocol)?
                .trim_end_matches('\0');
            *binding = Some(Binding {
                x: u16::from_le_bytes([slot[1], slot[2]]),
                y: u16::from_le_bytes([slot[3], slot[4]]),
                key: key.to_owned(),
            });
        }
        profile.validate()?;
        Ok(profile)
    }
    pub fn receive(packet: Packet<'_>, previous: Option<&Self>) -> Result<Self, Error> {
        if packet.kind() != PacketType::Control || packet.header().flags != RELIABLE {
            return Err(Error::Channel);
        }
        let next = Self::decode(packet.payload())?;
        if let Some(prev) = previous {
            if prev.package != next.package {
                return Err(Error::Forbidden);
            }
            if next.revision <= prev.revision {
                return Err(Error::Stale);
            }
        }
        Ok(next)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MAX_PACKET, PacketHeader};
    fn fixture() -> Profile {
        let mut p = Profile::new("com.dts.freefireth");
        p.bindings[3] = Some(Binding {
            x: 65535,
            y: 32768,
            key: "Space".into(),
        });
        p
    }
    #[test]
    fn canonical_encoding() -> Result<(), Error> {
        let p = fixture();
        let buf = p.encode()?;
        let i = PREFIX + p.package.len() + 3 * SLOT_LEN;
        assert_eq!(&buf[i..i + 10], b"\x01\xff\xff\x00\x80Space");
        assert_eq!(Profile::decode(&buf)?, p);
        for n in 0..buf.len() {
            assert!(Profile::decode(&buf[..n]).is_err());
        }
        for (at, value) in [
            (0, 0),
            (1, 2),
            (2, 0),
            (6, 4),
            (7, 74),
            (8, 0),
            (9, 51),
            (10, 128),
            (i - 1, 1),
            (i, 2),
            (i + 5, 0),
            (i + 7, 13),
        ] {
            let mut bad = buf.clone();
            bad[at] = value;
            assert!(Profile::decode(&bad).is_err());
        }
        Ok(())
    }
    #[test]
    fn rejects_stale_or_wrong_game() -> Result<(), Error> {
        let p = fixture();
        let bytes = p.encode()?;
        let mut packet = [0; MAX_PACKET];
        PacketHeader::new(PacketType::Control, RELIABLE, 2, 0, bytes.len())?
            .write(&mut packet)?
            .copy_from_slice(&bytes);
        let view = Packet::parse(&packet[..crate::HEADER_LEN + bytes.len()])?;
        assert_eq!(Profile::receive(view, None)?, p);
        assert_eq!(Profile::receive(view, Some(&p)), Err(Error::Stale));
        assert_eq!(
            Profile::receive(view, Some(&Profile::new("com.other"))),
            Err(Error::Forbidden)
        );
        Ok(())
    }
    #[test]
    fn no_paths_or_commands() {
        for s in [
            "",
            "adb",
            "com..pkg",
            "../other",
            "a.P;rm",
            "com.pkg\n",
            "a.2b",
            "a.-b",
            "x.hello/world",
        ] {
            assert!(!valid_package(s));
        }
        assert!(valid_package("com.example_game.Foo42"));
    }
}
