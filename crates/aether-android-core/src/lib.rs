#![forbid(unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Shared layout declarations for the Android NDK boundary.
pub const CONTROL_SCHEMA: &str = include_str!("aetherdeck.udl");
pub const NDK_HEADER: &str = include_str!("../include/aether_jni.h");

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AetherVideoMeta {
    pub timestamp_us: u64,
    pub sequence: u32,
    pub flags: u16,
    pub codec: u8,
    pub reserved: u8,
}
const _: () = {
    assert!(size_of::<AetherVideoMeta>() == 16);
    assert!(std::mem::offset_of!(AetherVideoMeta, sequence) == 8);
    assert!(std::mem::offset_of!(AetherVideoMeta, flags) == 12);
    assert!(std::mem::offset_of!(AetherVideoMeta, codec) == 14);
};

mod audio;
mod opus;
pub use opus::OpusDecoder;
mod ffi;
mod ring;
mod session;
pub use audio::PlayoutClock;
pub use ffi::{
    Java_dev_aetherdeck_engine_NativeBridge_submitTouchFrame, aether_poll_video_nal,
    aether_pull_audio_pcm,
};
pub use session::{MAX_AUDIO_FRAMES, MAX_TOUCH_PACKET, Session};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Opus decoder unavailable")]
    CodecUnavailable,
    #[error("invalid data or format")]
    Invalid,
    #[error("no active session")]
    Offline,
    #[error("slot or session in use")]
    Full,
    #[error("destination too small")]
    TooSmall,
    #[error("could not lock memory")]
    Memory(#[from] std::io::Error),
}
impl Error {
    fn code(&self) -> i32 {
        match self {
            Self::Invalid => -1,
            Self::Offline | Self::Memory(_) | Self::CodecUnavailable => -2,
            Self::Full => -3,
            Self::TooSmall => -4,
        }
    }
}

#[cfg(feature = "network")]
mod link;
