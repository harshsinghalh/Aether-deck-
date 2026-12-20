#![forbid(unsafe_code, unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Phase 2 gate. Fail on a drop, wrong touch, invalid transition or decode mismatch.
mod fixture;
use aether_crypto::LockedBytes;
use aether_proto::{
    DOWN, END_OF_FRAME, HEADER_LEN, KEY_FRAME, MAX_PACKET, MOVE, Packet, PacketHeader, PacketType,
    RELIABLE, TouchContactWire, TouchFrame, TouchState, UP,
};
use std::time::Duration;
use tokio::time::{Instant, sleep_until, timeout};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
const FRAMES: usize = 120;
const CHUNK: usize = 1024;

fn touches(i: usize) -> [TouchContactWire; 10] {
    let action = if i == 0 {
        DOWN
    } else if i + 1 == FRAMES {
        UP
    } else {
        MOVE
    };
    std::array::from_fn(|id| TouchContactWire {
        pointer_id: id as u8,
        action,
        x_norm: (id * 5000 + i * 120) as u16,
        y_norm: (65_535 - id * 4500 - i * 180) as u16,
        pressure: if action == UP { 0 } else { 158 },
        touch_major: 9 + id as u8,
    })
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    let stream = fixture::Fixture::generate()?;
    let mut output = LockedBytes::new(stream.len)?;
    let (slices, elapsed, late) =
        timeout(Duration::from_secs(12), exchange(&stream, &mut output)).await??;
    if output[..] != stream.encoded[..stream.len] {
        return Err("received bitstream differs".into());
    }
    fixture::decode(&output)?;
    println!(
        "Verified 1920x1080 H.264 at 120 fps, {FRAMES} decoded frames, {slices} authenticated video datagrams, {} bytes matched.",
        stream.len
    );
    println!(
        "Verified 120 ten-contact batches (2 reliable, 118 datagrams), all released. Local transfer {:.2} ms, {late} missed frame deadlines.",
        elapsed.as_secs_f64() * 1000.
    );
    println!(
        "Local synthetic workload only. Encoding, decoding, device injection and physical scanout are outside the transfer timer."
    );
    Ok(())
}

async fn exchange(source: &fixture::Fixture, output: &mut [u8]) -> Result<(u32, Duration, usize)> {
    let (mut host, mut player) = aether_transport::loopback_pair().await?;
    if host.max_payload() < CHUNK {
        return Err("insufficient datagram MTU".into());
    }
    let mut tx = LockedBytes::new(MAX_PACKET)?;
    let mut input = LockedBytes::new(MAX_PACKET)?;
    let mut state = TouchState::default();
    let mut sequence = 0u32;
    let mut late = 0;
    let begin = Instant::now();
    for (i, unit) in source.units.iter().enumerate() {
        let pts = (i as u64) * 1_000_000 / 120;
        sleep_until(begin + Duration::from_micros(pts)).await;
        let contacts = touches(i);
        let frame = TouchFrame::new(&contacts)?;
        let flags = if frame.reliable() { RELIABLE } else { 0 };
        let header = PacketHeader::new(
            PacketType::MultiTouch,
            flags,
            i as u32,
            pts,
            frame.bytes().len(),
        )?;
        header.write(&mut input)?.copy_from_slice(frame.bytes());
        let send = &input[..HEADER_LEN + frame.bytes().len()];
        let packet = if frame.reliable() {
            player.send_reliable(send).await?;
            host.recv_reliable().await?
        } else {
            player.send_datagram(send).await?;
            host.recv_datagram().await?
        };
        if &packet[..] != send {
            return Err("touch record mismatch".into());
        }
        let now = begin.elapsed().as_micros() as u64;
        if state.expire(now) != 0 {
            return Err("input stalled".into());
        }
        state.apply(Packet::parse(&packet)?.touches()?, now)?;
        if state.active_mask() != if i + 1 == FRAMES { 0 } else { 1023 } {
            return Err("wrong active contacts".into());
        }

        let slices = unit.len().div_ceil(CHUNK);
        let first = sequence;
        let publish = async {
            for (index, slice) in source.encoded[unit.clone()].chunks(CHUNK).enumerate() {
                let flags = if index + 1 == slices { END_OF_FRAME } else { 0 }
                    | if i == 0 { KEY_FRAME } else { 0 };
                let h = PacketHeader::new(
                    PacketType::VideoSlice,
                    flags,
                    first + index as u32,
                    pts,
                    slice.len(),
                )?;
                h.write(&mut tx)?.copy_from_slice(slice);
                host.send_datagram(&tx[..HEADER_LEN + slice.len()]).await?;
            }
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        };
        let receive = async {
            let mut seen = vec![false; slices];
            for _ in 0..slices {
                let data = player.recv_datagram().await?;
                let packet = Packet::parse(&data)?;
                let h = *packet.header();
                let index = h.sequence.wrapping_sub(first) as usize;
                if packet.kind() != PacketType::VideoSlice
                    || h.timestamp_us != pts
                    || index >= slices
                    || std::mem::replace(&mut seen[index], true)
                    || (h.flags & END_OF_FRAME != 0) != (index + 1 == slices)
                {
                    return Err("duplicate or out-of-frame slice".into());
                }
                let start = unit.start + index * CHUNK;
                let end = (start + CHUNK).min(unit.end);
                if packet.payload().len() != end - start {
                    return Err("invalid slice size".into());
                }
                output[start..end].copy_from_slice(packet.payload());
            }
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        };
        tokio::try_join!(publish, receive)?;
        sequence += slices as u32;
        if begin.elapsed() > Duration::from_nanos((i as u64 + 1) * 1_000_000_000 / 120) {
            late += 1;
        }
    }
    Ok((sequence, begin.elapsed(), late))
}
