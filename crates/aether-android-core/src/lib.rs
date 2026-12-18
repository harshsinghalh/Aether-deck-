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
