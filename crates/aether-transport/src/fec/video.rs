//! Access-unit scheduling for the negotiated v1 protection profile.
use super::{Block, Layout, MAX_ORIGINALS, MAX_VIDEO_PAYLOAD, Result, TransportError};
use aether_crypto::LockedBytes;
use aether_proto::{
    END_OF_FRAME, HEADER_LEN, KEY_FRAME, Packet, PacketHeader, PacketType,
    media::{Assembly, LIMIT, PROTECTED_CHUNK},
};
const STRIDE: usize = HEADER_LEN + MAX_VIDEO_PAYLOAD;
const GROUP: usize = MAX_ORIGINALS * PROTECTED_CHUNK;
const MAX_BLOCKS: usize = LIMIT.div_ceil(GROUP);
const _: () = assert!(PROTECTED_CHUNK + 4 == MAX_VIDEO_PAYLOAD);

pub struct VideoEncoder {
    scratch: LockedBytes,
    outer: u32,
    inner: u32,
    sample: (u64, u64),
    loss: u16,
}

impl VideoEncoder {
    pub fn new() -> Result<Self> {
        Ok(Self {
            scratch: LockedBytes::new(STRIDE * MAX_ORIGINALS)?,
            outer: 0,
            inner: 0,
            sample: (0, 0),
            loss: 0,
        })
    }
    /// Sample over at least 128 packets. Clamp delayed loss reports and reset
    /// the estimator when QUIC migrates to a new path with smaller counters.
    pub fn observe_path(&mut self, packets: (u64, u64)) {
        if packets.0 < self.sample.0 || packets.1 < self.sample.1 {
            self.sample = packets;
            self.loss = 0;
            return;
        }
        let sent = packets.0 - self.sample.0;
        if sent >= 128 {
            let lost = packets.1 - self.sample.1;
            let measured = lost.saturating_mul(1000).div_ceil(sent).min(1000) as u16;
            self.loss = measured.max(self.loss / 2);
            self.sample = packets;
        }
    }

    /// Iteration borrows the source. At most one group is encoded at a time.
    pub fn encode<'a>(
        &'a mut self,
        unit: &'a [u8],
        pts: u64,
        key: bool,
    ) -> Result<impl DoubleEndedIterator<Item = Result<Block>> + 'a> {
        if unit.is_empty() || unit.len() > LIMIT {
            return Err(TransportError::Size);
        }
        let count = unit.len().div_ceil(PROTECTED_CHUNK);
        let start = self.inner;
        self.inner = self.inner.wrapping_add(count as u32);
        Ok(unit.chunks(GROUP).enumerate().map(move |(group, data)| {
            let mut packets: [&[u8]; MAX_ORIGINALS] = [&[]; MAX_ORIGINALS];
            let n = data.len().div_ceil(PROTECTED_CHUNK);
            for (i, (chunk, slot)) in data
                .chunks(PROTECTED_CHUNK)
                .zip(self.scratch.chunks_exact_mut(STRIDE))
                .enumerate()
            {
                let index = group * MAX_ORIGINALS + i;
                let flags = (if key { KEY_FRAME } else { 0 })
                    | (if index + 1 == count { END_OF_FRAME } else { 0 });
                let body = PacketHeader::new(
                    PacketType::VideoSlice,
                    flags,
                    start.wrapping_add(index as u32),
                    pts,
                    4 + chunk.len(),
                )?
                .write(slot)?;
                body[..2].copy_from_slice(&(index as u16).to_le_bytes());
                body[2..4].copy_from_slice(&(count as u16).to_le_bytes());
                body[4..].copy_from_slice(chunk);
                packets[i] = &slot[..HEADER_LEN + 4 + chunk.len()];
            }
            let block = Block::encode(self.outer, &packets[..n], self.loss)?;
            self.outer = self.outer.wrapping_add(block.total() as u32);
            Ok(block)
        }))
    }
}

#[derive(Debug)]
pub struct VideoUnit {
    pub size: usize,
    pub pts: u64,
    pub key: bool,
    pub sequence: u32,
}

#[derive(Default)]
pub struct VideoReceiver {
    latest: Option<u64>,
    groups: Vec<(u32, Option<Block>)>,
    assembly: Assembly,
    complete: bool,
}
impl VideoReceiver {
    /// Accept only authenticated datagrams. Keep a bounded set of groups for
    /// one timestamp. Release locked shards immediately after reconstruction.
    pub fn push(&mut self, wire: &[u8], out: &mut [u8]) -> Result<Option<VideoUnit>> {
        let (layout, _) = Layout::parse(wire)?;
        if self.latest.is_some_and(|pts| pts > layout.pts) {
            return Ok(None);
        }
        if self.latest != Some(layout.pts) {
            self.groups.clear();
            self.latest = Some(layout.pts);
            self.complete = false;
        }
        if self.complete {
            return Ok(None);
        }
        let slot = if let Some(i) = self
            .groups
            .iter()
            .position(|(first, _)| *first == layout.first)
        {
            let Some(block) = self.groups[i].1.as_mut() else {
                return Ok(None);
            };
            block.insert(wire)?;
            i
        } else {
            if self.groups.len() >= MAX_BLOCKS {
                return Err(TransportError::Block);
            }
            self.groups
                .push((layout.first, Some(Block::receive(wire)?)));
            self.groups.len() - 1
        };
        let group = &mut self.groups[slot].1;
        let block = group.as_mut().ok_or(TransportError::Block)?;
        if block.received() < block.original_count() {
            return Ok(None);
        }
        block.recover()?;
        let mut ready = None;
        for i in 0..block.original_count() {
            let packet = Packet::parse(block.original(i)?)?;
            let header = packet.header();
            if header.timestamp_us != layout.pts {
                return Err(TransportError::Block);
            }
            if let Some(size) = self.assembly.push_protected(packet, out)? {
                ready = Some(VideoUnit {
                    size,
                    pts: layout.pts,
                    key: header.flags & KEY_FRAME != 0,
                    sequence: header.sequence,
                });
            }
        }
        *group = None;
        if ready.is_some() {
            self.complete = true;
            self.groups.clear();
        }
        Ok(ready)
    }
}
