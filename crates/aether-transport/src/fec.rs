//! Small systematic Reed-Solomon blocks. Metadata and coefficients are public.
//! Feed only basis vectors to the library's heap-backed matrix builder. Apply
//! its coefficients to media in locked pages via the same SIMD field engine.
use super::{Result, TransportError};
use aether_crypto::LockedBytes;
use aether_proto::{HEADER_LEN, Packet, PacketHeader, PacketType};
use reed_solomon_simd::engine::{DefaultEngine, Engine, tables};

const META: usize = 8;
const BODY: usize = 1024;
const OFFSET: usize = HEADER_LEN + META;
pub const WIRE_LEN: usize = OFFSET + BODY;
pub const MAX_VIDEO_PAYLOAD: usize = BODY - 2 - HEADER_LEN;
pub const MAX_ORIGINALS: usize = 24;
const MAX_PARITY: usize = 8;
const _: () = assert!(MAX_ORIGINALS + MAX_PARITY <= 32);

/// Each GF(2^16) element spans i and 32+i in a 64-byte SIMD chunk.
fn basis(i: usize) -> [u8; 64] {
    let mut unit = [0; 64];
    unit[i] = 1;
    unit
}

/// Adaptive redundancy. Leave one parity shard for a clean link, then
/// reserve a two-shard burst margin plus twice the expected erasures.
fn budget(count: usize, loss_per_mille: u16) -> usize {
    if loss_per_mille == 0 {
        1
    } else {
        (2 + (count * 2 * usize::from(loss_per_mille)).div_ceil(1000)).min(MAX_PARITY)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    first: u32,
    pts: u64,
    originals: usize,
    parity: usize,
}
impl Layout {
    fn total(self) -> usize {
        self.originals + self.parity
    }
    fn kind(self, index: usize) -> PacketType {
        if index < self.originals {
            PacketType::VideoSlice
        } else {
            PacketType::VideoFec
        }
    }
    fn parse(packet: &[u8]) -> Result<(Self, usize)> {
        if packet.len() != WIRE_LEN {
            return Err(TransportError::Block);
        }
        let packet = Packet::parse(packet)?;
        let h = packet.header();
        let p = packet.payload();
        let layout = Self {
            first: u32::from_le_bytes([p[0], p[1], p[2], p[3]]),
            pts: h.timestamp_us,
            originals: usize::from(p[4]),
            parity: usize::from(p[5]),
        };
        let index = usize::from(p[6]);
        if !(1..=MAX_ORIGINALS).contains(&layout.originals)
            || !(1..=MAX_PARITY).contains(&layout.parity)
            || index >= layout.total()
            || p[7] != 1
            || packet.kind() != layout.kind(index)
            || h.flags != 0
            || h.sequence != layout.first.wrapping_add(index as u32)
        {
            return Err(TransportError::Block);
        }
        Ok((layout, index))
    }
}

pub struct Block {
    layout: Layout,
    bytes: LockedBytes,
    present: u32,
}
impl Block {
    fn new(layout: Layout) -> Result<Self> {
        let mut bytes = LockedBytes::new(layout.total() * WIRE_LEN)?;
        for (index, wire) in bytes.chunks_exact_mut(WIRE_LEN).enumerate() {
            let h = PacketHeader::new(
                layout.kind(index),
                0,
                layout.first.wrapping_add(index as u32),
                layout.pts,
                META + BODY,
            )?;
            let payload = h.write(wire)?;
            payload[..4].copy_from_slice(&layout.first.to_le_bytes());
            payload[4..8].copy_from_slice(&[
                layout.originals as u8,
                layout.parity as u8,
                index as u8,
                1,
            ]);
        }
        Ok(Self {
            layout,
            bytes,
            present: 0,
        })
    }
    /// Original packets must be complete v1 video slices. Give this block
    /// a unique first serial, advancing by total() for the next block.
    pub fn encode(first: u32, packets: &[&[u8]], loss_per_mille: u16) -> Result<Self> {
        let n = packets.len();
        if !(1..=MAX_ORIGINALS).contains(&n) || loss_per_mille > 1000 {
            return Err(TransportError::Block);
        }
        let pts = Packet::parse(packets[0])?.header().timestamp_us;
        let parity = budget(n, loss_per_mille);
        let mut block = Self::new(Layout {
            first,
            pts,
            originals: n,
            parity,
        })?;
        for (i, source) in packets.iter().enumerate() {
            if source.len() > BODY - 2 || Packet::parse(source)?.kind() != PacketType::VideoSlice {
                return Err(TransportError::Block);
            }
            let dst = block.body_mut(i);
            dst[..2].copy_from_slice(&(source.len() as u16).to_le_bytes());
            dst[2..2 + source.len()].copy_from_slice(source);
            block.present |= 1 << i;
        }
        let matrix = reed_solomon_simd::encode(n, parity, (0..n).map(basis))?;
        let engine = DefaultEngine::new();
        let mut scratch = LockedBytes::new(BODY)?;
        for (i, row) in matrix.iter().enumerate() {
            block.combine(n + i, row, &engine, &mut scratch)?;
        }
        Ok(block)
    }
    /// Start a block from any authenticated datagram, including a parity shard.
    pub fn receive(packet: &[u8]) -> Result<Self> {
        let (layout, _) = Layout::parse(packet)?;
        let mut block = Self::new(layout)?;
        block.insert(packet)?;
        Ok(block)
    }
    /// Returns false for an exact duplicate. Reject conflicting duplicates.
    pub fn insert(&mut self, packet: &[u8]) -> Result<bool> {
        let (layout, index) = Layout::parse(packet)?;
        if layout != self.layout {
            return Err(TransportError::Block);
        }
        if let Some(old) = self.wire(index) {
            return if old == packet {
                Ok(false)
            } else {
                Err(TransportError::Block)
            };
        }
        self.body_mut(index).copy_from_slice(&packet[OFFSET..]);
        self.present |= 1 << index;
        Ok(true)
    }

    fn body_mut(&mut self, index: usize) -> &mut [u8] {
        &mut self.bytes[index * WIRE_LEN + OFFSET..(index + 1) * WIRE_LEN]
    }
    /// Coefficients from the library are independent of media data. All
    /// nonzero factors refer to known slots and never to the output slot.
    fn combine(
        &mut self,
        dst: usize,
        row: &[u8],
        engine: &DefaultEngine,
        scratch: &mut [u8],
    ) -> Result<()> {
        if row.len() != 64 || scratch.len() != BODY || self.wire(dst).is_some() {
            return Err(TransportError::Block);
        }
        self.body_mut(dst).fill(0);
        for i in 0..self.total() {
            let factor = u16::from_le_bytes([row[i], row[32 + i]]);
            if factor == 0 {
                continue;
            }
            let source = self.wire(i).ok_or(TransportError::Block)?;
            scratch.copy_from_slice(&source[OFFSET..]);
            let log = tables::get_exp_log().log[usize::from(factor)];
            engine.mul(scratch.as_chunks_mut::<64>().0, log);
            for (out, add) in self.body_mut(dst).iter_mut().zip(scratch.iter()) {
                *out ^= *add
            }
        }
        self.present |= 1 << dst;
        Ok(())
    }
    pub fn total(&self) -> usize {
        self.layout.total()
    }
    pub fn original_count(&self) -> usize {
        self.layout.originals
    }
    pub fn received(&self) -> usize {
        self.present.count_ones() as usize
    }
    pub fn wire(&self, index: usize) -> Option<&[u8]> {
        if index >= self.total() || self.present & (1 << index) == 0 {
            return None;
        }
        Some(&self.bytes[index * WIRE_LEN..(index + 1) * WIRE_LEN])
    }
    pub fn original(&self, index: usize) -> Result<&[u8]> {
        if index >= self.original_count() {
            return Err(TransportError::Block);
        }
        let body = &self.wire(index).ok_or(TransportError::Block)?[OFFSET..];
        let n = usize::from(u16::from_le_bytes([body[0], body[1]]));
        let plain = body.get(2..2 + n).ok_or(TransportError::Block)?;
        if Packet::parse(plain)?.kind() != PacketType::VideoSlice {
            return Err(TransportError::Block);
        }
        Ok(plain)
    }
    pub fn recover(&mut self) -> Result<usize> {
        let n = self.original_count();
        if self.received() < n {
            return Err(TransportError::InsufficientShards);
        }
        if (0..n).all(|i| self.wire(i).is_some()) {
            return Ok(0);
        }
        let known = (0..n)
            .filter(|&i| self.wire(i).is_some())
            .map(|i| (i, basis(i)));
        let parity = (n..self.total())
            .filter(|&i| self.wire(i).is_some())
            .map(|i| (i - n, basis(i)));
        let rows = reed_solomon_simd::decode(n, self.layout.parity, known, parity)?;
        let engine = DefaultEngine::new();
        let mut scratch = LockedBytes::new(BODY)?;
        for (&index, row) in &rows {
            self.combine(index, row, &engine, &mut scratch)?;
            self.original(index)?;
        }
        Ok(rows.len())
    }
}

mod video;
pub use video::{VideoEncoder, VideoReceiver, VideoUnit};
