//! Strict asset table and borrowed v1 media adapter for a trusted local HTTPS origin.
use super::Error;
use aether_proto::{
    END_OF_FRAME, Packet, PacketType, SPECTATOR_ALLOWED,
    media::{CHUNK, LIMIT},
};

pub const PATH: &str = "/watch/v1";
pub const HELLO: &[u8; 4] = b"ADW\x01";
pub const READY: &[u8; 4] = b"ADR\x01";
pub const RESPONSE_HEADERS: [(&str, &str); 6] = [
    ("Cache-Control", "no-store"),
    ("X-Content-Type-Options", "nosniff"),
    ("Referrer-Policy", "no-referrer"),
    ("Cross-Origin-Resource-Policy", "same-origin"),
    (
        "Permissions-Policy",
        "camera=(), microphone=(), geolocation=(), gamepad=()",
    ),
    (
        "Content-Security-Policy",
        "default-src 'none'; script-src 'self'; connect-src 'self'; style-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'",
    ),
];

pub struct Asset {
    pub content_type: &'static str,
    pub body: &'static [u8],
}
pub fn asset(path: &str) -> Option<Asset> {
    const JS: &str = "text/javascript; charset=utf-8";
    let (content_type, body): (&str, &[u8]) = match path {
        "/watch/" => (
            "text/html; charset=utf-8",
            include_bytes!("../../../spectator-web/index.html"),
        ),
        "/watch/viewer.css" => (
            "text/css; charset=utf-8",
            include_bytes!("../../../spectator-web/viewer.css"),
        ),
        "/watch/viewer.mjs" => (JS, include_bytes!("../../../spectator-web/viewer.mjs")),
        "/watch/wire.mjs" => (JS, include_bytes!("../../../spectator-web/wire.mjs")),
        _ => return None,
    };
    Some(Asset { content_type, body })
}

/// The browser reads the 20-byte little-endian header and exactly payload_len
/// bytes from a dedicated WebTransport stream. No repacketization or re-encode.
/// Apply only after a grant check. FEC recovery belongs upstream of this adapter.
pub fn media_record(bytes: &[u8]) -> Result<&[u8], Error> {
    let p = Packet::parse(bytes)?;
    let flags = p.header().flags;
    if flags & SPECTATOR_ALLOWED == 0 || p.payload().is_empty() {
        return Err(Error::Denied);
    }
    match p.kind() {
        PacketType::AudioOpus => {}
        PacketType::VideoSlice => {
            let [a, b, c, d, body @ ..] = p.payload() else {
                return Err(Error::Denied);
            };
            let index = usize::from(u16::from_le_bytes([*a, *b]));
            let count = usize::from(u16::from_le_bytes([*c, *d]));
            let last = index + 1 == count;
            if index >= count
                || count > LIMIT.div_ceil(CHUNK)
                || body.is_empty()
                || body.len() > CHUNK
                || index * CHUNK + body.len() > LIMIT
                || (!last && body.len() != CHUNK)
                || last != (flags & END_OF_FRAME != 0)
            {
                return Err(Error::Denied);
            }
        }
        _ => return Err(Error::Denied),
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aether_proto::{HEADER_LEN, PacketHeader};
    #[test]
    fn media_passthrough_and_scope() -> Result<(), Error> {
        let mut wire = [0; HEADER_LEN + 8];
        let shared = SPECTATOR_ALLOWED | END_OF_FRAME;
        PacketHeader::new(PacketType::VideoSlice, shared, 3, 4, 8)?
            .write(&mut wire)?
            .copy_from_slice(&[0, 0, 1, 0, 0, 0, 1, 0x65]);
        assert_eq!(media_record(&wire)?.as_ptr(), wire.as_ptr());
        wire[HEADER_LEN] = 2;
        assert!(media_record(&wire).is_err());
        for (k, f) in [
            (PacketType::VideoFec, SPECTATOR_ALLOWED),
            (PacketType::Gyro, 0),
            (PacketType::AudioOpus, 0),
        ] {
            PacketHeader::new(k, f, 0, 1, 8)?.write(&mut wire)?;
            assert!(media_record(&wire).is_err());
        }
        PacketHeader::new(PacketType::AudioOpus, SPECTATOR_ALLOWED, 0, 1, 8)?.write(&mut wire)?;
        assert_eq!(media_record(&wire)?, wire);
        Ok(())
    }
    #[test]
    fn bundled_assets_are_allowlisted() {
        for path in [
            "/watch/",
            "/watch/wire.mjs",
            "/watch/viewer.mjs",
            "/watch/viewer.css",
        ] {
            assert!(asset(path).is_some_and(|v| !v.body.is_empty()));
        }
        for path in [
            "/",
            "/watch/../Cargo.toml",
            "/watch/v1",
            "/watch/?token=secret",
        ] {
            assert!(asset(path).is_none());
        }
    }
}
