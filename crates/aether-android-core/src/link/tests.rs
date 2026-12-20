//! Linux loopback integration. No handset, GPU or physical performance claim.
//! Requires FFmpeg with libx264 and the system libopus runtime.
use super::*;
use crate::{aether_poll_video_nal, aether_pull_audio_pcm, session};
use aether_proto::media::CHUNK;
use aether_transport::Host;
use std::{
    io::Read,
    process::{Command, Stdio},
    ptr::null_mut,
};
use tokio::time::sleep;

const VIDEO: VideoMode = VideoMode {
    width: 1920,
    height: 1080,
    rate: 120,
    codec: 1,
};

fn field(index: i32) -> i64 {
    Java_dev_aetherdeck_NativeLink_read(null_mut(), null_mut(), index)
}
fn signal(action: i32) {
    Java_dev_aetherdeck_NativeLink_signal(null_mut(), null_mut(), action);
}
async fn stage(value: i64) {
    while field(0) != value {
        sleep(Duration::from_millis(1)).await;
    }
}

// Reset the same process-local values between sessions, including on failure.
struct Reset;
impl Drop for Reset {
    fn drop(&mut self) {
        for f in [&CONFIRMED, &CANCELLED, &PLAY] {
            f.store(false, SeqCst);
        }
        for v in [&STAGE, &MODE, &SAS, &RTT, &FPS, &BPS] {
            v.store(0, SeqCst);
        }
    }
}

/// A bounded in-memory Annex B fixture. Use one IDR and two predicted pictures.
fn pictures() -> Result<(LockedBytes, [usize; 4])> {
    let mut out = LockedBytes::new(LIMIT)?;
    let mut child = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1920x1080:rate=120",
            "-frames:v",
            "3",
            "-threads",
            "2",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-tune",
            "zerolatency",
            "-b:v",
            "7M",
            "-maxrate",
            "9M",
            "-bufsize",
            "1M",
            "-x264-params",
            "aud=1:keyint=120:scenecut=0:repeat-headers=1:bframes=0",
            "-f",
            "h264",
            "pipe:1",
        ])
        .stdout(Stdio::piped())
        .spawn()?;
    let mut pipe = child.stdout.take().ok_or("no fixture stream")?;
    let mut n = 0;
    while n < out.len() {
        let read = pipe.read(&mut out[n..])?;
        if read == 0 {
            break;
        }
        n += read;
    }
    drop(pipe);
    if !child.wait()?.success() || n == out.len() {
        return Err("fixture generation failed".into());
    }
    let mut offsets = [0usize; 4];
    let mut count = 0;
    for (i, start) in out[..n].windows(5).enumerate() {
        if start == [0, 0, 0, 1, 9] {
            if count == 3 {
                return Err("unexpected extra access unit".into());
            }
            offsets[count] = i;
            count += 1;
        }
    }
    if count != 3 || offsets[0] != 0 {
        return Err("expected three complete access units".into());
    }
    offsets[3] = n;
    Ok((out, offsets))
}

async fn approve(listener: Host) -> Result<Peer> {
    let pending = listener.accept().await?;
    stage(2).await;
    // Compare the two displays via process-local memory, never the network.
    let displayed = format!("{:06X}", field(1));
    let sas: &[u8; 6] = displayed.as_bytes().try_into()?;
    if sas != &pending.sas() {
        return Err("pairing comparison mismatch".into());
    }
    signal(1);
    let mut host = pending.confirm(sas).await?;
    let mut packet = [0; HEADER_LEN + 8];
    PacketHeader::new(PacketType::Control, RELIABLE, 1, 0, 8)?
        .write(&mut packet)?
        .copy_from_slice(&VIDEO.bytes());
    host.send_reliable(&packet).await?;
    stage(4).await;
    assert_eq!(field(2).to_le_bytes(), VIDEO.bytes());
    assert_eq!(field(1), 0);
    signal(2);
    let msg = host.recv_reliable().await?;
    let ready = Packet::parse(&msg)?;
    assert_eq!(ready.kind(), PacketType::Control);
    assert_eq!(ready.payload(), &[READY]);
    assert_eq!(field(0), 5);
    Ok(host)
}

async fn transfer(host: &mut Peer, source: &[u8], offsets: [usize; 4]) -> Result<()> {
    let mut packet = LockedBytes::new(MAX_PACKET)?;
    let mut received = LockedBytes::new(LIMIT)?;
    let mut seq = 0;
    for (i, bounds) in offsets.windows(2).enumerate() {
        let unit = &source[bounds[0]..bounds[1]];
        let count = unit.len().div_ceil(CHUNK);
        assert!(count >= 2);
        let pts = 1_000_000 + i as u64 * 1_000_000 / u64::from(VIDEO.rate);
        let key = if i == 0 { KEY_FRAME } else { 0 };
        // Deliver the last fragment first. Assembly must wait for all fragments
        // and set END_OF_FRAME even when the final arrival was the first slice.
        for index in (0..count).rev() {
            let start = index * CHUNK;
            let src = &unit[start..unit.len().min(start + CHUNK)];
            let flags = key | if index + 1 == count { END_OF_FRAME } else { 0 };
            let body = PacketHeader::new(PacketType::VideoSlice, flags, seq, pts, src.len() + 4)?
                .write(&mut packet)?;
            body[..2].copy_from_slice(&(index as u16).to_le_bytes());
            body[2..4].copy_from_slice(&(count as u16).to_le_bytes());
            body[4..].copy_from_slice(src);
            host.send_datagram(&packet[..HEADER_LEN + 4 + src.len()])
                .await?;
            seq += 1;
        }
        let mut meta = AetherVideoMeta {
            timestamp_us: 0,
            sequence: 0,
            flags: 0,
            codec: 0,
            reserved: 0,
        };
        let len = loop {
            // SAFETY: Both exclusive destinations are live and disjoint. The
            // locked mapping has exactly LIMIT bytes and meta is aligned.
            let len =
                unsafe { aether_poll_video_nal(received.as_mut_ptr(), LIMIT as u32, &mut meta) };
            if len != 0 {
                break len;
            }
            sleep(Duration::from_millis(1)).await;
        };
        assert_eq!(len, unit.len() as i32);
        assert_eq!(meta.timestamp_us, pts);
        assert_eq!(meta.codec, VIDEO.codec);
        assert_eq!(meta.flags, key | END_OF_FRAME);
        if received[..unit.len()] != *unit {
            return Err("access unit changed in transit".into());
        }
    }
    Ok(())
}

async fn audio(host: &mut Peer) -> Result<()> {
    // Stereo CELT full-band silence, 5 ms. Decode through the actual libopus.
    let mut packet = [0; HEADER_LEN + 3];
    PacketHeader::new(PacketType::AudioOpus, 0, 0, 1_000_000, 3)?
        .write(&mut packet)?
        .copy_from_slice(&[0xec, 0xff, 0xfe]);
    host.send_datagram(&packet).await?;
    let mut samples = LockedBytes::new(256 * 4)?;
    loop {
        // SAFETY: Page alignment satisfies i16. 256 writable stereo frames.
        let n = unsafe { aether_pull_audio_pcm(samples.as_mut_ptr().cast(), 256) };
        if n != 0 {
            assert_eq!(n, 240);
            assert!(samples[240 * 4..].iter().all(|v| *v == 0));
            break;
        }
        sleep(Duration::from_millis(1)).await;
    }
    Ok(())
}

async fn touches(host: &mut Peer) -> Result<()> {
    let mut state = TouchState::default();
    for (i, action) in [DOWN, MOVE, UP].into_iter().enumerate() {
        let contacts: [_; 10] = std::array::from_fn(|id| TouchContactWire {
            pointer_id: id as u8,
            action,
            x_norm: (id * 5000 + i * 100) as u16,
            y_norm: (65535 - id * 3000 - i * 100) as u16,
            pressure: if action == UP { 0 } else { 180 },
            touch_major: 9,
        });
        let ts = 1_000_000 + i as u64 * 4_167;
        let frame = TouchFrame::new(&contacts)?;
        session::submit_touch(frame.bytes(), ts)?;
        let wire = if frame.reliable() {
            host.recv_reliable().await?
        } else {
            host.recv_datagram().await?
        };
        let packet = Packet::parse(&wire)?;
        assert_eq!(packet.kind(), PacketType::MultiTouch);
        assert_eq!(packet.reliable(), action != MOVE);
        assert_eq!(packet.payload(), frame.bytes());
        let (seq, time) = (packet.header().sequence, packet.header().timestamp_us);
        assert_eq!((seq, time), (i as u32, ts));
        state.apply(packet.touches()?, ts)?;
        assert_eq!(state.active_mask(), if action == UP { 0 } else { 1023 });
    }
    Ok(())
}

#[test]
fn paired_android_player_media_and_ten_contacts() -> Result<()> {
    let _guard = session::SESSION_TEST
        .lock()
        .map_err(|_| "test session poisoned")?;
    let _reset = Reset;
    let (source, offsets) = pictures()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let listener = Host::bind(([127, 0, 0, 1], 0).into())?;
        let mut qr = LockedBytes::new(QR_LEN)?;
        qr.copy_from_slice(listener.qr());
        STAGE.store(1, SeqCst);
        let handheld = async {
            tokio::select! {result=player(qr)=>result,()=wait(&CANCELLED)=>Ok(())}
        };
        let desktop = async {
            let mut host = approve(listener).await?;
            transfer(&mut host, &source, offsets).await?;
            audio(&mut host).await?;
            touches(&mut host).await?;
            signal(0);
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(host)
        };
        // Keep the host alive until the player handles cancellation.
        let ((), host) = timeout(Duration::from_secs(15), async {
            tokio::try_join!(handheld, desktop)
        })
        .await??;
        host.close();
        let mut out = [1i16; 8];
        // SAFETY: Four live stereo frames, cleared on offline return.
        assert_eq!(unsafe { aether_pull_audio_pcm(out.as_mut_ptr(), 4) }, -2);
        assert_eq!(out, [0; 8]);
        Ok(())
    })
}
