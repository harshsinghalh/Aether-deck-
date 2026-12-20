#![forbid(unsafe_code, unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Certificate-pinned QUIC. The QR is the trust root.
use aether_crypto::session::PREFIX_LEN;
use aether_proto::{HEADER_LEN, MAX_PACKET};
const MIN_RECORD: usize = HEADER_LEN + PREFIX_LEN;
const MAX_RECORD: usize = MAX_PACKET + PREFIX_LEN;

#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error("inconsistent or invalid video block")]
    Block,
    #[error("insufficient shards for recovery")]
    InsufficientShards,
    #[error("Reed-Solomon failure")]
    Fec(#[from] reed_solomon_simd::Error),
    #[error("I/O failure")]
    Io(#[from] std::io::Error),
    #[error("authentication or record protection failure")]
    Security(#[from] aether_crypto::Error),
    #[error("invalid application packet")]
    Protocol(#[from] aether_proto::Error),
    #[error("invalid sealed record length")]
    Size,
    #[error("connection failure")]
    Connection(#[from] quinn::ConnectionError),
    #[error("could not start local connection")]
    Connect(#[from] quinn::ConnectError),
    #[error("failed to read ordered stream")]
    Read(#[from] quinn::ReadExactError),
    #[error("failed to write ordered stream")]
    Write(#[from] quinn::WriteError),
    #[error("datagram not delivered to local QUIC stack")]
    Datagram(#[from] quinn::SendDatagramError),
    #[error("invalid certificate, peer identity or TLS exporter")]
    Tls,
    #[error("connection or authentication timed out")]
    Timeout,
    #[error("endpoint not available")]
    Closed,
}
type Result<T> = std::result::Result<T, TransportError>;

mod pairing;
mod peer;
pub use pairing::{Host, PendingPeer, connect, loopback_pair};
pub use peer::Peer;
pub mod discovery;
pub mod fec;
pub use discovery::{Advertisement, DiscoveredHost, SERVICE, advertise, discover};
