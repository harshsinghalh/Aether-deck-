#![forbid(unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod memory;
pub use memory::{LockedBytes, LockedRing};

pub mod approval;
pub mod pairing;
pub mod session;
pub mod spectator;
#[cfg(windows)]
pub mod windows_identity;

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("secure memory unavailable")]
    Memory(#[from] std::io::Error),
    #[error("operating system entropy unavailable")]
    Entropy,
    #[error("invalid message")]
    Invalid,
    #[error("authentication failed")]
    Auth,
    #[error("expired challenge or grant")]
    Expired,
    #[error("replayed or stale record")]
    Replay,
    #[error("session renewal required")]
    Exhausted,
}

type Result<T> = std::result::Result<T, Error>;

fn random(out: &mut [u8]) -> Result<()> {
    getrandom::fill(out).map_err(|_| Error::Entropy)
}

fn expand(input: &[u8], salt: &[u8], label: &[u8], out: &mut [u8]) -> Result<()> {
    hkdf::Hkdf::<sha2::Sha256>::new(Some(salt), input)
        .expand(label, out)
        .map_err(|_| Error::Invalid)
}
