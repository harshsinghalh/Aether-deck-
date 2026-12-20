//! Resample only on the producer thread. The AAudio callback copies and wipes.
//! The clock uses host PTS and local monotonic capture times in microseconds.
use crate::Error;
use aether_crypto::LockedBytes;
use aether_proto::timing::{Clock, ClockSample};

const SCALE: usize = 1_000_000;
const LIMIT: i32 = 1_000;

#[derive(Default)]
pub struct PlayoutClock {
    clock: Clock,
    filtered_error_us: i64,
    integral: i64,
    rate_ppm: i32,
    last_update_us: Option<u64>,
}
impl PlayoutClock {
    pub fn sync(&mut self, sample: ClockSample) {
        self.clock.push(sample)
    }
    pub fn local_pts(&self, host_us: u64) -> Option<u64> {
        self.clock.local_pts(host_us)
    }
    pub fn rate_ppm(&self) -> i32 {
        self.rate_ppm
    }
    /// Compare the audio output cursor with the displayed video PTS
    /// extrapolated to the same local instant. A positive phase error means
    /// the audio is behind. Change pitch by no more than 0.1 percent.
    pub fn observe(
        &mut self,
        video_pts: u64,
        video_at: u64,
        audio_pts: u64,
        audio_at: u64,
    ) -> Option<i32> {
        // Both PTS originate from the same host clock. Its offset cancels in
        // the difference even before the first four-timestamp exchange.
        let offset = i128::from(self.clock.best().map_or(0, |s| s.offset_us));
        let video = i128::from(video_pts) - offset;
        let audio = i128::from(audio_pts) - offset;
        if video_at.abs_diff(audio_at) > 100_000 {
            return None;
        }
        let phase = video + i128::from(audio_at) - i128::from(video_at) - audio;
        if phase.abs() > 100_000 {
            return None;
        }
        let elapsed = match self.last_update_us {
            Some(last) => audio_at.checked_sub(last)?.min(100_000),
            None => 0,
        };
        self.last_update_us = Some(audio_at);
        self.filtered_error_us += (phase as i64 - self.filtered_error_us) / 8;
        self.integral = (self.integral + self.filtered_error_us * elapsed as i64)
            .clamp(-4_000_000_000, 4_000_000_000);
        self.rate_ppm =
            ((self.filtered_error_us / 4 + self.integral / 4_000_000) as i32).clamp(-LIMIT, LIMIT);
        Some(self.rate_ppm)
    }
}

pub struct Interpolator {
    phase: usize,
    previous: LockedBytes,
}
impl Interpolator {
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            phase: SCALE,
            previous: LockedBytes::new(4)?,
        })
    }
    /// Keep one prior stereo frame and an integer fractional cursor. At zero
    /// correction the samples match bit for bit, including block boundaries.
    pub fn render(&mut self, input: &[i16], out: &mut [u8], ppm: i32) -> usize {
        let frames = input.len() / 2;
        let end = frames * SCALE;
        let mut n = 0;
        let step = (SCALE as i32 + ppm.clamp(-LIMIT, LIMIT)) as usize;
        while self.phase <= end {
            let i = self.phase / SCALE;
            let frac = (self.phase % SCALE) as i64;
            for ch in 0..2 {
                let left = if i == 0 {
                    i16::from_le_bytes([self.previous[2 * ch], self.previous[2 * ch + 1]])
                } else {
                    input[(i - 1) * 2 + ch]
                };
                let right = if i == frames { left } else { input[2 * i + ch] };
                let s =
                    i64::from(left) + (i64::from(right) - i64::from(left)) * frac / SCALE as i64;
                out[n..n + 2].copy_from_slice(&(s as i16).to_le_bytes());
                n += 2;
            }
            self.phase += step;
        }
        self.phase -= end;
        self.previous
            .copy_from_slice(bytemuck::cast_slice(&input[input.len() - 2..]));
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clock_rejects_stale_samples_and_bounds_feedback() {
        let mut p = PlayoutClock::default();
        assert_eq!(p.local_pts(12), None);
        assert_eq!(p.observe(12, 1, 13, 0), Some(0));
        p.sync(ClockSample {
            offset_us: 50,
            rtt_us: 300,
        });
        for i in 0..100 {
            let t = 5000 * i;
            assert!(p.observe(20_000 + t, t, 10_000 + t, t).is_some());
        }
        assert_eq!(p.rate_ppm(), 1_000);
        assert_eq!(p.observe(1_000_000, 10, 1_000_000, 800_000), None);
        assert_eq!(p.observe(9_000_000, 800_000, 1_000_000, 800_000), None);
        for i in 100..300 {
            let t = 5000 * i;
            assert!(p.observe(10_000 + t, t, 20_000 + t, t).is_some());
        }
        assert_eq!(p.rate_ppm(), -1_000);
    }
    #[test]
    fn interpolation_keeps_phase_across_blocks() -> Result<(), Error> {
        for rate in [-1000, 0, 1000] {
            let mut r = Interpolator::new()?;
            let input: [i16; 480] = std::array::from_fn(|i| i as i16 - 240);
            let mut out = [0u8; 964];
            let mut count = 0;
            for _ in 0..200 {
                count += r.render(&input, &mut out, rate) / 4;
                if rate == 0 {
                    assert_eq!(&out[..960], bytemuck::cast_slice::<i16, u8>(&input));
                }
            }
            assert!(
                count.abs_diff((48_000_000_000u64 / (SCALE as i32 + rate) as u64) as usize) <= 1
            );
        }
        Ok(())
    }
}
