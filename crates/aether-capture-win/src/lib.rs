#![forbid(unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! GPU-resident capture with a hardware-only asynchronous Media Foundation encoder.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Codec {
    Av1,
    Hevc,
    Avc,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Capabilities {
    pub av1: bool,
    pub hevc: bool,
    pub avc: bool,
}
impl Capabilities {
    pub fn preference(self) -> impl Iterator<Item = Codec> {
        [
            (self.av1, Codec::Av1),
            (self.hevc, Codec::Hevc),
            (self.avc, Codec::Avc),
        ]
        .into_iter()
        .filter_map(|(supported, c)| supported.then_some(c))
    }
}

/// Exact dimensions are required. Never scale or crop a capture silently.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub hz: u32,
    pub bitrate: u32,
}
impl Mode {
    pub fn supported(&self) -> bool {
        [self.width, self.height]
            .iter()
            .all(|v| (2..=8192).contains(v) && v.is_multiple_of(2))
            && (1..=240).contains(&self.hz)
            && (2_000_000..=80_000_000).contains(&self.bitrate)
    }
}

/// Receiver feedback at 200 ms intervals. Additive growth and multiplicative
/// reduction keep the requested rate within the encoder's supported range.
#[derive(Debug, Clone, Copy)]
pub struct Controller(u32);
impl Controller {
    pub fn new(bps: u32) -> Self {
        Self(bps.clamp(2_000_000, 80_000_000))
    }
    pub fn feedback(&mut self, loss_per_mille: u16, queue_delay_us: u32) -> u32 {
        if loss_per_mille >= 20 || queue_delay_us > 8000 {
            self.0 = (self.0 * 4 / 5).max(2_000_000)
        } else if loss_per_mille < 5 && queue_delay_us < 2500 {
            self.0 = (self.0 + 250_000).min(80_000_000);
        }
        self.0
    }
}

#[cfg(windows)]
mod native;
#[cfg(windows)]
pub use native::{Capture, Progress, Source, qpc_us};

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decoder_support_and_mode_validation() {
        let codecs = Capabilities {
            av1: false,
            hevc: true,
            avc: true,
        };
        assert_eq!(
            codecs.preference().collect::<Vec<_>>(),
            [Codec::Hevc, Codec::Avc]
        );
        let mode = Mode {
            width: 1920,
            height: 1080,
            hz: 120,
            bitrate: 20_000_000,
        };
        assert!(mode.supported());
        assert!(
            !Mode {
                height: 1081,
                ..mode
            }
            .supported()
        );
        assert!(!Mode { hz: 0, ..mode }.supported());
    }
    #[test]
    fn congestion_is_bounded() {
        let mut c = Controller::new(80_000_000);
        assert_eq!(c.feedback(20, 0), 64_000_000);
        for _ in 0..100 {
            c.feedback(0, 9000);
        }
        assert_eq!(c.feedback(500, 99000), 2_000_000);
        for _ in 0..400 {
            c.feedback(0, 500);
        }
        assert_eq!(c.feedback(0, 0), 80_000_000);
    }
}
