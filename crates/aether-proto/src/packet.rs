//! The two packed layouts have alignment one. No references to scalar fields escape.
use bytemuck::{Pod, Zeroable, bytes_of, try_from_bytes};
use thiserror::Error;

#[cfg(not(target_endian = "little"))]
compile_error!("Protocol v1 borrows little-endian fields and requires a little-endian target.");

pub const MAGIC: u16 = 0xAE7D;
pub const VERSION: u8 = 1;
pub const MAX_PAYLOAD: usize = 1180;
pub const HEADER_LEN: usize = 20;
pub const MAX_PACKET: usize = HEADER_LEN + MAX_PAYLOAD;
pub const KEY_FRAME: u16 = 1;
pub const END_OF_FRAME: u16 = 2;
pub const RELIABLE: u16 = 4;
pub const SPECTATOR_ALLOWED: u16 = 8;

#[repr(C, packed)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct PacketHeader {
    pub magic: u16,
    pub version: u8,
    pub packet_type: u8,
    pub flags: u16,
    pub sequence: u32,
    pub timestamp_us: u64,
    pub payload_len: u16,
}
#[repr(C, packed)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct TouchContactWire {
    pub pointer_id: u8,
    pub action: u8,
    pub x_norm: u16,
    pub y_norm: u16,
    pub pressure: u8,
    pub touch_major: u8,
}
const _: () = assert!(size_of::<PacketHeader>() == HEADER_LEN && align_of::<PacketHeader>() == 1);
const _: () = assert!(size_of::<TouchContactWire>() == 8 && align_of::<TouchContactWire>() == 1);

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    #[error("truncated, oversized or trailing packet data")]
    Length,
    #[error("invalid protocol magic or version")]
    Protocol,
    #[error("unknown channel")]
    Channel,
    #[error("invalid flags or delivery class")]
    Flags,
    #[error("malformed touch frame")]
    Contact,
    #[error("illegal state transition")]
    Transition,
    #[error("packet disallowed for authenticated peer")]
    Forbidden,
    #[error("duplicate, ambiguous or stale sequence")]
    Stale,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PacketType {
    VideoSlice = 1,
    VideoFec = 2,
    AudioOpus = 3,
    MultiTouch = 0x10,
    Gamepad = 0x11,
    Gyro = 0x12,
    SyncPing = 0x20,
    SyncPong = 0x21,
    Control = 0x30,
}
impl TryFrom<u8> for PacketType {
    type Error = Error;
    fn try_from(v: u8) -> Result<Self, Error> {
        use PacketType::*;
        Ok(match v {
            1 => VideoSlice,
            2 => VideoFec,
            3 => AudioOpus,
            0x10 => MultiTouch,
            0x11 => Gamepad,
            0x12 => Gyro,
            0x20 => SyncPing,
            0x21 => SyncPong,
            0x30 => Control,
            _ => return Err(Error::Channel),
        })
    }
}
impl PacketType {
    pub const fn media(self) -> bool {
        matches!(self, Self::VideoSlice | Self::VideoFec | Self::AudioOpus)
    }
    pub const fn input(self) -> bool {
        matches!(self, Self::MultiTouch | Self::Gamepad | Self::Gyro)
    }
}

impl PacketHeader {
    pub fn new(
        kind: PacketType,
        flags: u16,
        sequence: u32,
        timestamp_us: u64,
        len: usize,
    ) -> Result<Self, Error> {
        let header = Self {
            magic: MAGIC,
            version: VERSION,
            packet_type: kind as u8,
            flags,
            sequence,
            timestamp_us,
            payload_len: u16::try_from(len).map_err(|_| Error::Length)?,
        };
        header.validate()?;
        Ok(header)
    }
    pub fn validate(&self) -> Result<PacketType, Error> {
        if self.magic != MAGIC || self.version != VERSION {
            return Err(Error::Protocol);
        }
        if usize::from(self.payload_len) > MAX_PAYLOAD {
            return Err(Error::Length);
        }
        let kind = PacketType::try_from(self.packet_type)?;
        use PacketType::*;
        let mask = match kind {
            VideoSlice | VideoFec => KEY_FRAME | END_OF_FRAME | SPECTATOR_ALLOWED,
            AudioOpus => SPECTATOR_ALLOWED,
            Gamepad | MultiTouch | Control => RELIABLE,
            Gyro | SyncPing | SyncPong => 0,
        };
        if self.flags & !mask != 0 || (kind == Control && self.flags != RELIABLE) {
            return Err(Error::Flags);
        }
        Ok(kind)
    }
    /// Writes only the header. A producer can fill the remaining slice in place.
    pub fn write<'a>(&self, dst: &'a mut [u8]) -> Result<&'a mut [u8], Error> {
        self.validate()?;
        let bytes = dst
            .get_mut(..HEADER_LEN + usize::from(self.payload_len))
            .ok_or(Error::Length)?;
        let (h, body) = bytes.split_at_mut(HEADER_LEN);
        h.copy_from_slice(bytes_of(self));
        Ok(body)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Packet<'a> {
    header: &'a PacketHeader,
    kind: PacketType,
    payload: &'a [u8],
}
impl<'a> Packet<'a> {
    /// Exactly one packet. Both views borrow the original buffer, even at an odd address.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let (h, payload) = bytes.split_at_checked(HEADER_LEN).ok_or(Error::Length)?;
        let header: &PacketHeader = try_from_bytes(h).map_err(|_| Error::Length)?;
        let kind = header.validate()?;
        if usize::from(header.payload_len) != payload.len() {
            return Err(Error::Length);
        }
        if kind == PacketType::MultiTouch {
            let touches = crate::TouchFrame::parse(payload)?;
            if touches.reliable() != (header.flags & RELIABLE != 0) {
                return Err(Error::Flags);
            }
        }
        Ok(Self {
            header,
            kind,
            payload,
        })
    }
    pub fn header(&self) -> &'a PacketHeader {
        self.header
    }
    pub fn kind(&self) -> PacketType {
        self.kind
    }
    pub fn payload(&self) -> &'a [u8] {
        self.payload
    }
    pub fn reliable(&self) -> bool {
        self.header.flags & RELIABLE != 0
    }
    pub fn touches(&self) -> Result<crate::TouchFrame<'a>, Error> {
        if self.kind != PacketType::MultiTouch {
            return Err(Error::Channel);
        }
        crate::TouchFrame::parse(self.payload)
    }
}
