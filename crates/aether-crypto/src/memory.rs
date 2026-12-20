//! Dedicated anonymous mappings. Locking a subrange of a Vec could unlock
//! a neighbour's secrets when either allocation is dropped.
use std::{
    ffi::c_void,
    io,
    ops::{Deref, DerefMut},
    ptr::NonNull,
};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

struct Mapping {
    ptr: NonNull<u8>,
    len: usize,
}

// SAFETY: Mapping owns independent process-local pages, without thread
// affinity. Mutation requires unique access and destruction consumes ownership.
unsafe impl Send for Mapping {}
// SAFETY: Shared access only lends immutable bytes.
unsafe impl Sync for Mapping {}

// VirtualLock consumes the process minimum working set, including one
// entire page for each isolated small allocation. Raise it only after a
// quota failure. Never raise a hard maximum or use unlocked memory.
#[cfg(windows)]
fn provision_stream_quota() -> io::Result<()> {
    use windows_sys::Win32::System::{Memory::*, Threading::GetCurrentProcess};
    const STREAM_MIN: usize = 8 * 1024 * 1024;
    static UPDATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = UPDATE
        .lock()
        .map_err(|_| io::Error::other("quota update interrupted"))?;
    let (mut low, mut high, mut flags) = (0, 0, 0);
    // SAFETY: The pseudo-handle refers to this process only. All output
    // pointers refer to stack variables valid throughout the call.
    let process = unsafe { GetCurrentProcess() };
    // SAFETY: See above. The API retains none of the output pointers.
    if unsafe { GetProcessWorkingSetSizeEx(process, &mut low, &mut high, &mut flags) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if low >= STREAM_MIN || (flags & QUOTA_LIMITS_HARDWS_MAX_ENABLE != 0 && high < STREAM_MIN) {
        return Ok(());
    }
    let upper = if flags & QUOTA_LIMITS_HARDWS_MAX_ENABLE != 0 {
        high
    } else {
        high.max(2 * STREAM_MIN)
    };
    // SAFETY: Update only this process, preserving its existing hard limits.
    if unsafe { SetProcessWorkingSetSizeEx(process, STREAM_MIN, upper, flags) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

impl Mapping {
    #[cfg(unix)]
    fn allocate(len: usize) -> io::Result<Self> {
        // SAFETY: Private anonymous mapping requests fresh, zeroed pages.
        let p = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        if p == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let Some(ptr) = NonNull::new(p.cast::<u8>()) else {
            // SAFETY: Even a null address returned successfully must be unmapped.
            unsafe { libc::munmap(p, len) };
            return Err(io::Error::other("mapping at address zero"));
        };
        let mapping = Self { ptr, len };
        // SAFETY: The whole range belongs to this fresh, page-aligned mapping.
        if unsafe { libc::mlock(p, len) } != 0 {
            return Err(io::Error::last_os_error());
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        // SAFETY: Exclude this owned range from ELF core dumps.
        if unsafe { libc::madvise(p, len, libc::MADV_DONTDUMP) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(mapping)
    }

    #[cfg(windows)]
    fn allocate(len: usize) -> io::Result<Self> {
        use windows_sys::Win32::System::Memory::*;
        // SAFETY: A null base requests a new, zero-filled private reservation.
        let p = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                len,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_READWRITE,
            )
        };
        let ptr = NonNull::new(p.cast::<u8>()).ok_or_else(io::Error::last_os_error)?;
        let mapping = Self { ptr, len };
        // SAFETY: VirtualAlloc committed this entire range as readable/writable.
        if unsafe { VirtualLock(p, len) } == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error()
                != Some(windows_sys::Win32::Foundation::ERROR_WORKING_SET_QUOTA as i32)
            {
                return Err(error);
            }
            provision_stream_quota()?;
            // SAFETY: The mapping still owns the same committed range.
            if unsafe { VirtualLock(p, len) } == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(mapping)
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        let p = self.ptr.as_ptr().cast::<c_void>();
        #[cfg(unix)]
        // SAFETY: Matching pointer and length from mmap. No live borrows.
        // Also handles rollback if mlock or madvise failed before first use.
        unsafe {
            libc::munlock(p, self.len);
            libc::munmap(p, self.len);
        }
        #[cfg(windows)]
        // SAFETY: Base returned by VirtualAlloc. MEM_RELEASE requires zero size.
        unsafe {
            use windows_sys::Win32::System::Memory::*;
            VirtualUnlock(p, self.len);
            VirtualFree(p, 0, MEM_RELEASE);
        }
    }
}

impl Deref for Mapping {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        // SAFETY: Owned, initialized mapping of len <= isize::MAX, borrowed immutably.
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }
}
impl DerefMut for Mapping {
    fn deref_mut(&mut self) -> &mut [u8] {
        // SAFETY: As above, with exclusive access for this borrow.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }
}
impl Zeroize for Mapping {
    fn zeroize(&mut self) {
        self.deref_mut().zeroize();
    }
}

/// Non-resizable secret storage. No pageable fallback, cloning, or debug output.
/// Zeroizing wipes the contents *before* Mapping::drop unlocks and frees the pages.
pub struct LockedBytes(Zeroizing<Mapping>);

impl LockedBytes {
    pub fn new(len: usize) -> io::Result<Self> {
        if len == 0 || len > isize::MAX as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid mapping length",
            ));
        }
        Ok(Self(Zeroizing::new(Mapping::allocate(len)?)))
    }
}
impl Deref for LockedBytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}
impl DerefMut for LockedBytes {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
}
impl Zeroize for LockedBytes {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}
impl ZeroizeOnDrop for LockedBytes {}

/// Single-owner FIFO of fixed-size slots. Producers write in place.
/// An uncommitted reservation is wiped, including during unwinding.
pub struct LockedRing {
    storage: LockedBytes,
    size: usize,
    head: usize,
    used: usize,
}

pub struct Reservation<'a> {
    region: &'a mut [u8],
    used: &'a mut usize,
    committed: bool,
}
impl Reservation<'_> {
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        self.region
    }
    pub fn commit(mut self) {
        *self.used += 1;
        self.committed = true;
    }
}
impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if !self.committed {
            self.region.zeroize();
        }
    }
}

impl LockedRing {
    pub fn new(slots: usize, slot_size: usize) -> io::Result<Self> {
        let n = slots
            .checked_mul(slot_size)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "ring size overflow"))?;
        Ok(Self {
            storage: LockedBytes::new(n)?,
            size: slot_size,
            head: 0,
            used: 0,
        })
    }
    pub fn capacity(&self) -> usize {
        self.storage.len() / self.size
    }
    pub fn len(&self) -> usize {
        self.used
    }
    pub fn is_empty(&self) -> bool {
        self.used == 0
    }

    pub fn reserve(&mut self) -> Option<Reservation<'_>> {
        if self.used == self.capacity() {
            return None;
        }
        let start = ((self.head + self.used) % self.capacity()) * self.size;
        Some(Reservation {
            region: &mut self.storage[start..start + self.size],
            used: &mut self.used,
            committed: false,
        })
    }

    pub fn front(&self) -> Option<&[u8]> {
        if self.is_empty() {
            return None;
        }
        let start = self.head * self.size;
        Some(&self.storage[start..start + self.size])
    }

    pub fn pop(&mut self) -> bool {
        if self.is_empty() {
            return false;
        }
        let start = self.head * self.size;
        self.storage[start..start + self.size].zeroize();
        self.head = (self.head + 1) % self.capacity();
        self.used -= 1;
        true
    }
    pub fn clear(&mut self) {
        self.storage.zeroize();
        self.head = 0;
        self.used = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::VecDeque;

    #[test]
    fn reject_invalid_sizes_and_erase_cancelled_slots() -> io::Result<()> {
        assert!(LockedBytes::new(0).is_err());
        assert!(LockedBytes::new(usize::MAX).is_err());
        assert!(LockedRing::new(usize::MAX, 10).is_err());
        let mut ring = LockedRing::new(4, 100)?;
        if let Some(mut r) = ring.reserve() {
            r.bytes_mut().fill(42);
        }
        assert!(ring.is_empty());
        assert!(ring.storage.iter().all(|b| *b == 0));
        ring.storage.fill(17);
        ring.clear();
        assert!(ring.storage.iter().all(|b| *b == 0));
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn windows_locks_isolated_queues_and_reuses_quota() -> io::Result<()> {
        for _ in 0..64 {
            let mut buffers = (0..128)
                .map(|_| LockedBytes::new(128))
                .collect::<io::Result<Vec<_>>>()?;
            for (i, bytes) in buffers.iter_mut().enumerate() {
                assert!(bytes.iter().all(|b| *b == 0));
                bytes.fill(i as u8);
            }
            let frame = LockedBytes::new(2 * 1024 * 1024)?;
            assert_eq!(frame[0], 0);
            for (i, bytes) in buffers.iter().enumerate() {
                assert!(bytes.iter().all(|b| *b == i as u8));
            }
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_mapping_stays_locked_and_dump_excluded_after_neighbor_drops() -> io::Result<()> {
        let first = LockedBytes::new(21)?;
        let mut second = LockedBytes::new(21)?;
        second.fill(0x55);
        drop(first);
        let address = second.as_ptr() as usize;
        let maps = std::fs::read_to_string("/proc/self/smaps")?;
        let mut inside = false;
        for line in maps.lines() {
            if let Some((start, end)) = line
                .split_ascii_whitespace()
                .next()
                .and_then(|range| range.split_once('-'))
            {
                let low = usize::from_str_radix(start, 16).map_err(io::Error::other)?;
                let high = usize::from_str_radix(end, 16).map_err(io::Error::other)?;
                inside = (low..high).contains(&address);
            }
            if inside && line.starts_with("VmFlags:") {
                assert!(line.split_ascii_whitespace().any(|flag| flag == "lo"));
                assert!(line.split_ascii_whitespace().any(|flag| flag == "dd"));
                second.zeroize();
                assert!(second.iter().all(|byte| *byte == 0));
                return Ok(());
            }
        }
        Err(io::Error::other("mapping absent from procfs"))
    }

    proptest! {
        #[test]
        fn fifo_and_wipe(cap in 1usize..12, ops in prop::collection::vec(any::<Option<u8>>(), 2..200)) {
            let mut ring = LockedRing::new(cap, 1)?;
            let mut model = VecDeque::new();
            for op in ops {
                match op {
                    Some(byte) => {
                        if let Some(mut slot) = ring.reserve() {
                            prop_assert!(model.len() < cap);
                            prop_assert_eq!(slot.bytes_mut(), &[0]);
                            slot.bytes_mut()[0] = byte;
                            slot.commit();
                            model.push_back(byte);
                        } else { prop_assert_eq!(model.len(), cap); }
                    }
                    None => {
                        let index = ring.head;
                        prop_assert_eq!(ring.pop(), model.pop_front().is_some());
                        prop_assert_eq!(ring.storage[index], 0);
                    }
                }
                prop_assert_eq!(ring.front().map(|s| s[0]), model.front().copied());
                prop_assert_eq!(ring.len(), model.len());
            }
        }
    }
}
