#![forbid(unsafe_code, unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! AetherDeck binary protocol v1.
pub mod media;
pub mod packet;
pub mod profile;
pub mod session;
pub mod timing;
pub mod touch;
pub use packet::*;
pub use session::*;
pub use touch::*;
