#![forbid(unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! WASAPI process-tree loopback, sample-clock smoothing and a 5 ms locked Opus encoder.
use aether_crypto::LockedBytes;
use libloading::Library;
use std::ffi::c_void;

const RATE: u32 = 48_000;
const CHANNELS: usize = 2;
const FRAMES: usize = 240;
const SAMPLES: usize = FRAMES * CHANNELS;
const MAX_PACKET: usize = 1_100;

#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    #[error("invalid PCM shape or timestamp")]
    Invalid,
    #[error("Opus returned {0}")]
    Opus(i32),
    #[error("audio memory or path unavailable: {0}")]
    Io(#[from] std::io::Error),
    #[error("Opus runtime unavailable: {0}")]
    Library(#[from] libloading::Error),
    #[cfg(windows)]
    #[error("process loopback failed: {0}")]
    Windows(#[from] windows::core::Error),
    #[error("audio activation timeout")]
    Timeout,
}

type Size = unsafe extern "C" fn(i32) -> i32;
type Init = unsafe extern "C" fn(*mut c_void, i32, i32, i32) -> i32;
type Ctl = unsafe extern "C" fn(*mut c_void, i32, ...) -> i32;
type Encode = unsafe extern "C" fn(*mut c_void, *const i16, i32, *mut u8, i32) -> i32;

fn open_opus() -> Result<Library, AudioError> {
    #[cfg(windows)]
    {
        use libloading::os::windows::{
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library as Native,
        };
        let path = std::env::current_exe()?.with_file_name("libopus-0.dll");
        // SAFETY: Require the ABI-compatible, trusted libopus shipped beside the executable.
        // Search only its own directory and system32 for dependent DLLs.
        unsafe {
            Ok(Native::load_with_flags(
                path,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )?
            .into())
        }
    }
    #[cfg(not(windows))]
    {
        // SAFETY: Unix harness loads the system libopus ABI 0 by its versioned soname.
        unsafe { Ok(Library::new("libopus.so.0")?) }
    }
}

/// Phase-correct measured QPC stamps, with a bounded 0.1% rate adjustment.
/// A discontinuity or large reset invalidates previous partial samples.
#[derive(Default)]
struct SampleClock {
    next_ns: Option<u64>,
}
impl SampleClock {
    fn update(
        &mut self,
        observed_us: u64,
        frames: usize,
        gap: bool,
    ) -> Result<(u64, bool), AudioError> {
        let observed = observed_us.checked_mul(1_000).ok_or(AudioError::Invalid)?;
        let duration = (frames as u64)
            .checked_mul(1_000_000_000)
            .ok_or(AudioError::Invalid)?
            / u64::from(RATE);
        let predicted = self.next_ns.unwrap_or(observed);
        let reset = gap || self.next_ns.is_none() || observed.abs_diff(predicted) > 20_000_000;
        let start = if reset {
            observed
        } else {
            let limit = duration / 1_000;
            let correction = (predicted.abs_diff(observed) / 16).min(limit);
            if observed < predicted {
                predicted.saturating_sub(correction)
            } else {
                predicted.saturating_add(correction)
            }
        };
        self.next_ns = Some(start.checked_add(duration).ok_or(AudioError::Invalid)?);
        Ok((start / 1_000, reset))
    }
}

/// Non-reentrant. Retain the returned compressed bytes only in a locked transport queue.
pub struct AudioEncoder {
    state: LockedBytes,
    pcm: LockedBytes,
    packet: LockedBytes,
    used: usize,
    pts_us: u64,
    clock: SampleClock,
    encode: Encode,
    _runtime: Library,
}

impl AudioEncoder {
    pub fn new() -> Result<Self, AudioError> {
        let lib = open_opus()?;
        // SAFETY: libopus 0 ABI from opus.h. The locked state mapping is page-aligned
        // and sized by the very same DLL. The DLL outlives the copied function pointer.
        unsafe {
            let get_size = *lib.get::<Size>(c"opus_encoder_get_size")?;
            let init = *lib.get::<Init>(c"opus_encoder_init")?;
            let ctl = *lib.get::<Ctl>(c"opus_encoder_ctl")?;
            let encode = *lib.get::<Encode>(c"opus_encode")?;
            let size = get_size(CHANNELS as i32);
            if size <= 0 {
                return Err(AudioError::Opus(size));
            }
            let mut state = LockedBytes::new(size as usize)?;
            let ptr = state.as_mut_ptr().cast();
            // OPUS_APPLICATION_RESTRICTED_LOWDELAY. The 5 ms mode is CELT-only.
            let status = init(ptr, RATE as i32, CHANNELS as i32, 2051);
            if status != 0 {
                return Err(AudioError::Opus(status));
            }
            // OPUS_SET_BITRATE, OPUS_SET_INBAND_FEC, OPUS_SET_PACKET_LOSS_PERC.
            for (key, value) in [(4002, 128_000i32), (4012, 1), (4014, 5)] {
                let code = ctl(ptr, key, value);
                if code != 0 {
                    return Err(AudioError::Opus(code));
                }
            }
            Ok(Self {
                state,
                pcm: LockedBytes::new(SAMPLES * 2)?,
                packet: LockedBytes::new(MAX_PACKET)?,
                used: 0,
                pts_us: 0,
                clock: SampleClock::default(),
                encode,
                _runtime: lib,
            })
        }
    }
    /// Push one WASAPI packet. None denotes explicitly silent frames.
    pub fn push(
        &mut self,
        data: Option<&[i16]>,
        frames: usize,
        qpc_us: u64,
        gap: bool,
        mut send: impl FnMut(&[u8], u64),
    ) -> Result<usize, AudioError> {
        if frames == 0
            || frames > RATE as usize
            || data.is_some_and(|s| s.len() != frames * CHANNELS)
        {
            return Err(AudioError::Invalid);
        }
        let (start, reset) = self.clock.update(qpc_us, frames, gap)?;
        if reset {
            self.pcm.fill(0);
            self.used = 0
        }
        let mut consumed = 0;
        let mut sent = 0;
        while consumed < frames {
            if self.used == 0 {
                self.pts_us = start + (consumed as u64) * 1_000_000 / u64::from(RATE);
            }
            let count = (frames - consumed).min(FRAMES - self.used);
            let bytes = &mut self.pcm[self.used * 4..(self.used + count) * 4];
            if let Some(samples) = data {
                bytes.copy_from_slice(bytemuck::cast_slice(
                    &samples[consumed * 2..(consumed + count) * 2],
                ));
            } else {
                bytes.fill(0)
            }
            consumed += count;
            self.used += count;
            if self.used == FRAMES {
                // SAFETY: The encoder owns initialized page-aligned state and PCM, and
                // the 240-frame stereo and packet slices have exactly the passed capacities.
                let len = unsafe {
                    (self.encode)(
                        self.state.as_mut_ptr().cast(),
                        self.pcm.as_ptr().cast(),
                        FRAMES as i32,
                        self.packet.as_mut_ptr(),
                        MAX_PACKET as i32,
                    )
                };
                self.pcm.fill(0);
                self.used = 0;
                if len <= 0 || len as usize > MAX_PACKET {
                    self.packet.fill(0);
                    return Err(AudioError::Opus(len));
                }
                send(&self.packet[..len as usize], self.pts_us);
                self.packet[..len as usize].fill(0);
                sent += 1;
            }
        }
        Ok(sent)
    }
}
#[cfg(windows)]
mod native;
#[cfg(windows)]
pub use native::ProcessAudio;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stamp_controller_limits_phase_correction() -> Result<(), AudioError> {
        let mut clock = SampleClock::default();
        assert_eq!(clock.update(1_000_000, 480, false)?, (1_000_000, true));
        assert_eq!(clock.update(1_012_000, 480, false)?, (1_010_010, false));
        assert_eq!(clock.update(1_019_000, 480, false)?, (1_020_000, false));
        assert_eq!(clock.update(2_000_000, 480, false)?, (2_000_000, true));
        Ok(())
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn opus_assembles_partial_stereo_and_discards_gaps() -> Result<(), AudioError> {
        let mut encoder = AudioEncoder::new()?;
        let mut times = Vec::new();
        let mut send = |bytes: &[u8], pts: u64| {
            assert!(!bytes.is_empty() && bytes.len() <= MAX_PACKET);
            times.push(pts);
        };
        let samples: [i16; 960] = std::array::from_fn(|i| (i % 320) as i16 * 58);
        assert!(
            encoder
                .push(Some(&samples), 120, 0, false, &mut send)
                .is_err()
        );
        assert_eq!(
            encoder.push(Some(&samples[..240]), 120, 0, false, &mut send)?,
            0
        );
        assert_eq!(
            encoder.push(Some(&samples), 480, 2500, false, &mut send)?,
            2
        );
        assert_eq!(encoder.push(None, 240, 36000, true, &mut send)?, 1);
        assert_eq!(times, vec![0, 5000, 36000]);
        assert!(
            encoder
                .pcm
                .iter()
                .chain(encoder.packet.iter())
                .all(|v| *v == 0)
        );
        Ok(())
    }
}
