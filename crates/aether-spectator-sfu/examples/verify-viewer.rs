#![forbid(unsafe_code, unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Browser interoperability probe. Hard-bound to loopback. Only the fixed
//! FFmpeg test patterns below can be sent. No desktop or file capture.
use aether_crypto::{LockedBytes, approval::Purpose, spectator::Issuer};
use aether_proto::{
    END_OF_FRAME, Event, HEADER_LEN, KEY_FRAME, PacketHeader, PacketType, SPECTATOR_ALLOWED,
    SessionState,
    media::{CHUNK, LIMIT},
};
use aether_spectator_sfu::{
    FanOut,
    webtransport::{BrowserRequest, link},
};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::{sleep, timeout};
use wtransport::{Endpoint, Identity, ServerConfig};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn fixture(video: bool) -> Result<(LockedBytes, usize)> {
    let mut child = Command::new("ffmpeg");
    child.args(["-nostdin", "-loglevel", "error", "-f", "lavfi", "-i"]);
    if video {
        child.args([
            "testsrc2=size=320x180:rate=60",
            "-frames:v",
            "1",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-tune",
            "zerolatency",
            "-x264-params",
            "repeat-headers=1",
            "-f",
            "h264",
        ]);
    } else {
        child.args([
            "sine=frequency=440:sample_rate=48000:duration=0.25",
            "-ac",
            "2",
            "-c:a",
            "libopus",
            "-frame_duration",
            "5",
            "-f",
            "opus",
        ]);
    }
    let mut child = child.arg("pipe:1").stdout(Stdio::piped()).spawn()?;
    let mut out = LockedBytes::new(LIMIT)?;
    let mut pipe = child.stdout.take().ok_or("missing pipe")?;
    let mut n = 0;
    while n < LIMIT {
        let len = pipe.read(&mut out[n..])?;
        if len == 0 {
            break;
        }
        n += len;
    }
    drop(pipe);
    if !child.wait()?.success() || n == 0 || n == LIMIT {
        return Err("fixture encoding failed".into());
    }
    Ok((out, n))
}

// FFmpeg writes Opus in Ogg. Extract complete raw packets for WebCodecs.
fn audio_packets(mut data: &[u8]) -> Result<Vec<&[u8]>> {
    let mut output = Vec::new();
    while !data.is_empty() {
        if !data.starts_with(b"OggS") || data.len() < 27 {
            return Err("invalid Ogg page".into());
        }
        let n = data[26] as usize;
        let table = data.get(27..27 + n).ok_or("invalid lacing")?;
        data = &data[27 + n..];
        let mut size = 0;
        for &len in table {
            size += usize::from(len);
            if len == 255 {
                continue;
            }
            let (frame, rest) = data.split_at_checked(size).ok_or("invalid Opus length")?;
            data = rest;
            if !frame.starts_with(b"OpusHead") && !frame.starts_with(b"OpusTags") {
                output.push(frame)
            }
            size = 0;
        }
        if size != 0 {
            return Err("split Ogg packet in test fixture".into());
        }
    }
    if output.is_empty() {
        return Err("no Opus packets".into());
    }
    Ok(output)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let (image, n) = fixture(true)?;
    let (audio, m) = fixture(false)?;
    let opus = audio_packets(&audio[..m])?;
    let id = Identity::self_signed(["127.0.0.1"])?;
    let pin = id
        .certificate_chain()
        .as_slice()
        .first()
        .ok_or("missing cert")?
        .hash();
    let server = Endpoint::server(
        ServerConfig::builder()
            .with_bind_address((Ipv4Addr::LOCALHOST, 0).into())
            .with_identity(id)
            .build(),
    )?;
    let SocketAddr::V4(addr) = server.local_addr()? else {
        return Err("expected loopback".into());
    };
    let (host, _phone) = aether_transport::loopback_pair().await?;
    let session = host.session();
    let issuer = Issuer::new()?;
    let key = SigningKey::from_bytes(&[11; 32].into())?;
    let mut approval = session.authority(key.verifying_key().to_sec1_point(false).as_bytes())?;
    println!("{}", link(addr, pin.as_ref())?);
    std::io::stdout().flush()?;
    let connect = async { server.accept().await.await };
    let request = timeout(Duration::from_secs(20), connect).await??;
    let request = BrowserRequest::accept(request, addr).await?;
    let challenge = approval.challenge(Purpose::ApproveSpectator, request.subject_id()?)?;
    let request_id = challenge.request_id();
    let sig: Signature = key.try_sign(challenge.signing_payload())?;
    approval.verify(request_id, sig.to_der().as_bytes())?;
    let fan = Mutex::new(FanOut::default());
    let mut active = request
        .authorize(&mut approval, session, request_id, &issuer, &fan)
        .await?;
    if approval
        .invite(session, request_id, &issuer, &[0; 32])
        .is_ok()
    {
        return Err("replayed approval".into());
    }
    let mut state = SessionState::default();
    for action in [Event::Begin, Event::KeysConfirmed, Event::Start] {
        state.transition(action)?;
    }
    let publish = |wire: LockedBytes| -> Result<()> {
        let written = fan
            .lock()
            .map_err(|_| "fan-out poisoned")?
            .publish(&state, Arc::new(wire))?;
        if written != 1 {
            return Err("unexpected subscriber count".into());
        }
        Ok(())
    };
    let count = n.div_ceil(CHUNK);
    for (i, part) in image[..n].chunks(CHUNK).enumerate() {
        let flags = SPECTATOR_ALLOWED | KEY_FRAME | if i + 1 == count { END_OF_FRAME } else { 0 };
        let mut packet = LockedBytes::new(HEADER_LEN + 4 + part.len())?;
        let body = PacketHeader::new(PacketType::VideoSlice, flags, i as u32, 0, 4 + part.len())?
            .write(&mut packet)?;
        body[..2].copy_from_slice(&(i as u16).to_le_bytes());
        body[2..4].copy_from_slice(&(count as u16).to_le_bytes());
        body[4..].copy_from_slice(part);
        publish(packet)?;
        if !active.send_next(&fan).await? {
            return Err("missing video".into());
        }
    }
    sleep(Duration::from_millis(90)).await;
    for (i, frame) in opus.iter().enumerate() {
        let mut packet = LockedBytes::new(HEADER_LEN + frame.len())?;
        PacketHeader::new(
            PacketType::AudioOpus,
            SPECTATOR_ALLOWED,
            i as u32,
            i as u64 * 5000,
            frame.len(),
        )?
        .write(&mut packet)?
        .copy_from_slice(frame);
        publish(packet)?;
        if !active.send_next(&fan).await? {
            return Err("missing audio".into());
        }
        sleep(Duration::from_millis(5)).await;
    }
    sleep(Duration::from_millis(1200)).await;
    active.revoke(&fan);
    if fan.lock().map_err(|_| "fan-out poisoned")?.count() != 0 {
        return Err("revocation failed".into());
    }
    server.wait_idle().await;
    println!(
        "Verified host approval, single-use grant, H.264, {} Opus packets and revocation",
        opus.len()
    );
    Ok(())
}
