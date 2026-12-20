//! Single-producer/single-consumer FIFO. Data stays in page-locked mappings.
//! The spare slot distinguishes empty from full. Acquire/release publication
//! makes the producer and consumer independent, including while copying a slot.
//! Each slot's checked borrow also rejects accidental concurrent access safely.
use std::sync::atomic::{
    AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};

use crate::Error;
use aether_crypto::LockedBytes;
use atomic_refcell::AtomicRefCell;
use zeroize::Zeroize;

struct Slot<T> {
    bytes: LockedBytes,
    meta: Option<T>,
    len: usize,
    position: usize,
}

pub struct Ring<T> {
    slots: Box<[AtomicRefCell<Slot<T>>]>,
    head: AtomicUsize,
    tail: AtomicUsize,
}

impl<T: Copy> Ring<T> {
    pub fn new(capacity: usize, width: usize) -> Result<Self, Error> {
        let mut slots = Vec::with_capacity(capacity + 1);
        for _ in 0..=capacity {
            slots.push(AtomicRefCell::new(Slot {
                bytes: LockedBytes::new(width)?,
                meta: None,
                len: 0,
                position: 0,
            }));
        }
        Ok(Self {
            slots: slots.into_boxed_slice(),
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        })
    }

    /// A failed reservation never mutates the producer's state. The filler
    /// must return the number of bytes initialized, excluding any spare room.
    pub fn write(
        &self,
        meta: T,
        fill: impl FnOnce(&mut [u8]) -> Result<usize, Error>,
    ) -> Result<(), Error> {
        let index = self.tail.load(Relaxed);
        let next = (index + 1) % self.slots.len();
        if next == self.head.load(Acquire) {
            return Err(Error::Full);
        }
        let mut slot = self.slots[index]
            .try_borrow_mut()
            .map_err(|_| Error::Full)?;
        if self.tail.load(Relaxed) != index || slot.meta.is_some() {
            return Err(Error::Full);
        }
        let len = match fill(&mut slot.bytes) {
            Ok(n) if n > 0 && n <= slot.bytes.len() => n,
            other => {
                slot.bytes.zeroize();
                return Err(other.err().unwrap_or(Error::Invalid));
            }
        };
        slot.len = len;
        slot.position = 0;
        slot.meta = Some(meta);
        drop(slot);
        self.tail.store(next, Release);
        Ok(())
    }

    /// The reader commits exactly the returned prefix. Errors, including an
    /// undersized codec buffer, leave the slot intact for retry.
    pub fn read(
        &self,
        take: impl FnOnce(T, &[u8], usize) -> Result<usize, Error>,
    ) -> Result<usize, Error> {
        let index = self.head.load(Relaxed);
        if index == self.tail.load(Acquire) {
            return Ok(0);
        }
        let mut slot = self.slots[index]
            .try_borrow_mut()
            .map_err(|_| Error::Full)?;
        if self.head.load(Relaxed) != index {
            return Err(Error::Full);
        }
        let Some(meta) = slot.meta else {
            return Err(Error::Full);
        };
        let start = slot.position;
        let n = take(meta, &slot.bytes[start..slot.len], start)?;
        if n > slot.len - start {
            return Err(Error::Invalid);
        }
        slot.bytes[start..start + n].zeroize();
        slot.position += n;
        if slot.position == slot.len {
            slot.meta = None;
            drop(slot);
            self.head.store((index + 1) % self.slots.len(), Release);
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backpressure_and_consumed_prefix_erasure() -> Result<(), Error> {
        let ring = Ring::new(1, 4)?;
        ring.write(5, |dst| {
            dst.fill(3);
            Ok(4)
        })?;
        assert!(matches!(ring.write(6, |_| Ok(1)), Err(Error::Full)));
        assert_eq!(
            ring.read(|meta, data, off| {
                assert_eq!((meta, data.len(), off), (5, 4, 0));
                Ok(2)
            })?,
            2
        );
        assert_eq!(
            &ring.slots[0].try_borrow().map_err(|_| Error::Full)?.bytes[..],
            &[0, 0, 3, 3]
        );
        assert_eq!(
            ring.read(|_, data, off| {
                assert_eq!((data.len(), off), (2, 2));
                Ok(2)
            })?,
            2
        );
        assert_eq!(
            &ring.slots[0].try_borrow().map_err(|_| Error::Full)?.bytes[..],
            &[0, 0, 0, 0]
        );
        ring.write(7, |_| Ok(1))?;
        Ok(())
    }
    #[test]
    fn concurrent_fifo_wraps() -> Result<(), Error> {
        let ring = Ring::new(3, 8)?;
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                for n in 0u64..10_000 {
                    loop {
                        match ring.write(n, |b| {
                            b.copy_from_slice(&n.to_le_bytes());
                            Ok(8)
                        }) {
                            Err(Error::Full) => std::thread::yield_now(),
                            r => {
                                r?;
                                break;
                            }
                        }
                    }
                }
                Ok::<(), Error>(())
            });
            for n in 0u64..10_000 {
                while ring.read(|meta, b, _| {
                    assert_eq!(n, meta);
                    assert_eq!(b, &n.to_le_bytes());
                    Ok(8)
                })? == 0
                {
                    std::thread::yield_now();
                }
            }
            writer.join().map_err(|_| Error::Invalid)?
        })
    }
}
