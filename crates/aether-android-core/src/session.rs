//! One active hardware pipeline per process, matching the fixed, handle-free C ABI.
//! Callbacks take a bounded, nonblocking borrow. Only lifecycle teardown waits.
use crate::{AetherVideoMeta, Error, PlayoutClock, audio::Interpolator, ring::Ring};
use aether_proto::{
    END_OF_FRAME, HEADER_LEN, KEY_FRAME, MAX_TOUCHES, PacketHeader, PacketType, RELIABLE,
    TouchContactWire, TouchFrame, TouchState, timing::ClockSample,
};
use atomic_refcell::AtomicRefCell;
use std::sync::atomic::{
    AtomicBool,
    Ordering::{Acquire, Release},
};
use std::time::Instant;

pub const MAX_TOUCH_PACKET: usize = HEADER_LEN + MAX_TOUCHES * size_of::<TouchContactWire>();
pub const MAX_AUDIO_FRAMES: usize = 240;
const VIDEO_LIMIT: usize = 4 * 1024 * 1024;
static SESSION: AtomicRefCell<Option<Queues>> = AtomicRefCell::new(None);
static RUNNING: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct TouchWriter {
    state: TouchState,
    seq: u32,
}
struct AudioWriter {
    clock: PlayoutClock,
    resampler: Interpolator,
}
#[derive(Debug, Clone, Copy)]
struct Cursor {
    pts: u64,
    at: u64,
}
struct Queues {
    origin: Instant,
    touch: Ring<()>,
    video: Ring<AetherVideoMeta>,
    audio: Ring<u64>,
    touch_writer: AtomicRefCell<TouchWriter>,
    audio_writer: AtomicRefCell<AudioWriter>,
    video_cursor: AtomicRefCell<Option<Cursor>>,
    audio_cursor: AtomicRefCell<Option<Cursor>>,
}

impl Queues {
    fn new(max_access_unit: usize) -> Result<Self, Error> {
        if !(1..=VIDEO_LIMIT).contains(&max_access_unit) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            origin: Instant::now(),
            touch: Ring::new(32, MAX_TOUCH_PACKET)?,
            video: Ring::new(3, max_access_unit)?,
            audio: Ring::new(8, (MAX_AUDIO_FRAMES + 1) * 4)?,
            touch_writer: AtomicRefCell::new(TouchWriter::default()),
            audio_writer: AtomicRefCell::new(AudioWriter {
                clock: PlayoutClock::default(),
                resampler: Interpolator::new()?,
            }),
            audio_cursor: AtomicRefCell::new(None),
            video_cursor: AtomicRefCell::new(None),
        })
    }
    fn now(&self) -> u64 {
        self.origin.elapsed().as_micros() as u64
    }
}

fn access<T>(f: impl FnOnce(&Queues) -> Result<T, Error>) -> Result<T, Error> {
    if !RUNNING.load(Acquire) {
        return Err(Error::Offline);
    }
    let guard = SESSION.try_borrow().map_err(|_| Error::Offline)?;
    f(guard.as_ref().ok_or(Error::Offline)?)
}

/// Transport-side owner. Open after authorization and before starting the
/// media callbacks. Stop both native consumers and detach touch before drop.
#[must_use]
pub struct Session {
    _private: (),
}

impl Session {
    pub fn open(max_access_unit: usize) -> Result<Self, Error> {
        let mut guard = SESSION.try_borrow_mut().map_err(|_| Error::Full)?;
        if guard.is_some() {
            return Err(Error::Full);
        }
        *guard = Some(Queues::new(max_access_unit)?);
        drop(guard);
        RUNNING.store(true, Release);
        Ok(Self { _private: () })
    }

    /// Post-authentication complete compressed access unit. The codec expects
    /// in-band configuration headers at every random access point.
    pub fn submit_video(&self, meta: AetherVideoMeta, unit: &[u8]) -> Result<(), Error> {
        if !(1..=3).contains(&meta.codec)
            || meta.reserved != 0
            || meta.timestamp_us > i64::MAX as u64
            || meta.flags & END_OF_FRAME == 0
            || meta.flags & !(END_OF_FRAME | KEY_FRAME) != 0
            || unit.is_empty()
        {
            return Err(Error::Invalid);
        }
        access(|q| q.video.write(meta, |out| copy(out, unit)))
    }

    /// Accept exactly one decoded 2.5 or 5 ms, 48 kHz stereo Opus block.
    pub fn submit_audio(&self, timestamp_us: u64, pcm: &[i16]) -> Result<(), Error> {
        if !matches!(pcm.len(), 240 | 480) {
            return Err(Error::Invalid);
        }
        access(|q| {
            let mut w = q.audio_writer.try_borrow_mut().map_err(|_| Error::Full)?;
            q.audio.write(timestamp_us, |out| {
                if let (Some(v), Some(a)) = (
                    q.video_cursor.try_borrow().ok().and_then(|c| *c),
                    q.audio_cursor.try_borrow().ok().and_then(|c| *c),
                ) {
                    let _ = w.clock.observe(v.pts, v.at, a.pts, a.at);
                }
                let ppm = w.clock.rate_ppm();
                Ok(w.resampler.render(pcm, out, ppm))
            })
        })
    }

    pub fn sync(&self, sample: ClockSample) -> Result<(), Error> {
        access(|q| {
            q.audio_writer
                .try_borrow_mut()
                .map_err(|_| Error::Full)?
                .clock
                .sync(sample);
            Ok(())
        })
    }

    pub fn rate_ppm(&self) -> Result<i32, Error> {
        access(|q| {
            Ok(q.audio_writer
                .try_borrow()
                .map_err(|_| Error::Full)?
                .clock
                .rate_ppm())
        })
    }

    /// A zero return means empty. On success parse the returned prefix as a
    /// v1 Packet and dispatch by its reliable bit. Capacity of 100 suffices.
    pub fn pop_touch(&self, out: &mut [u8]) -> Result<usize, Error> {
        access(|q| q.touch.read(|_, packet, _| copy(out, packet)))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        RUNNING.store(false, Release);
        loop {
            if let Ok(mut guard) = SESSION.try_borrow_mut() {
                let old = guard.take();
                drop(guard);
                drop(old);
                return;
            }
            std::thread::yield_now();
        }
    }
}

fn copy(out: &mut [u8], src: &[u8]) -> Result<usize, Error> {
    out.get_mut(..src.len())
        .ok_or(Error::TooSmall)?
        .copy_from_slice(src);
    Ok(src.len())
}

pub(crate) fn submit_touch(bytes: &[u8], ts: u64) -> Result<(), Error> {
    let frame = TouchFrame::parse(bytes).map_err(|_| Error::Invalid)?;
    access(|q| {
        let mut w = q.touch_writer.try_borrow_mut().map_err(|_| Error::Full)?;
        let mut candidate = w.state;
        candidate.apply(frame, ts).map_err(|_| Error::Invalid)?;
        let flags = if frame.reliable() { RELIABLE } else { 0 };
        let header = PacketHeader::new(PacketType::MultiTouch, flags, w.seq, ts, bytes.len())
            .map_err(|_| Error::Invalid)?;
        q.touch.write((), |out| {
            header
                .write(out)
                .map_err(|_| Error::Invalid)?
                .copy_from_slice(bytes);
            Ok(HEADER_LEN + bytes.len())
        })?;
        w.state = candidate;
        w.seq = w.seq.wrapping_add(1);
        Ok(())
    })
}

pub(crate) fn read_video(
    take: impl FnOnce(AetherVideoMeta, &[u8]) -> Result<usize, Error>,
) -> Result<usize, Error> {
    access(|q| q.video.read(|m, unit, _| take(m, unit)))
}

pub(crate) fn video_output(timestamp_us: u64) {
    let _ = access(|q| {
        if let Ok(mut c) = q.video_cursor.try_borrow_mut() {
            *c = Some(Cursor {
                pts: timestamp_us,
                at: q.now(),
            });
        }
        Ok(())
    });
}

pub(crate) fn read_pcm(out: &mut [i16]) -> Result<usize, Error> {
    access(|q| {
        let mut written = 0;
        let dest: &mut [u8] = bytemuck::cast_slice_mut(out);
        while written < dest.len() {
            let n = q.audio.read(|pts, b, offset| {
                if written == 0
                    && let Ok(mut c) = q.audio_cursor.try_borrow_mut()
                {
                    *c = Some(Cursor {
                        pts: pts.saturating_add((offset / 4) as u64 * 1_000_000 / 48_000),
                        at: q.now(),
                    });
                }
                let n = (dest.len() - written).min(b.len());
                dest[written..written + n].copy_from_slice(&b[..n]);
                Ok(n)
            })?;
            if n == 0 {
                break;
            }
            written += n;
        }
        Ok(written / 4)
    })
}

// The C ABI has no session handle. Serialize tests that own its global state.
#[cfg(test)]
pub(crate) static SESSION_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{aether_poll_video_nal, aether_pull_audio_pcm};
    use aether_proto::{DOWN, MOVE, Packet, UP};

    #[test]
    fn lifecycle_touch_backpressure_and_c_abi() -> Result<(), Error> {
        let _session = SESSION_TEST.lock().map_err(|_| Error::Full)?;
        assert!(matches!(Session::open(0), Err(Error::Invalid)));
        let session = Session::open(1024)?;
        assert!(matches!(Session::open(128), Err(Error::Full)));
        let mut fingers: [TouchContactWire; 10] = std::array::from_fn(|i| TouchContactWire {
            pointer_id: i as u8,
            action: DOWN,
            x_norm: 10,
            y_norm: 20,
            pressure: 90,
            touch_major: 4,
        });
        submit_touch(bytemuck::cast_slice(&fingers), 1)?;
        assert!(matches!(
            submit_touch(bytemuck::cast_slice(&fingers), 2),
            Err(Error::Invalid)
        ));
        for f in &mut fingers {
            f.action = MOVE
        }
        for t in 2..=32 {
            submit_touch(bytemuck::cast_slice(&fingers), t)?;
        }
        for f in &mut fingers {
            f.action = UP
        }
        assert!(matches!(
            submit_touch(bytemuck::cast_slice(&fingers), 33),
            Err(Error::Full)
        ));
        let mut pkt = [0u8; MAX_TOUCH_PACKET];
        assert!(matches!(
            session.pop_touch(&mut pkt[..99]),
            Err(Error::TooSmall)
        ));
        for seq in 0..32u32 {
            let n = session.pop_touch(&mut pkt)?;
            let p = Packet::parse(&pkt[..n]).map_err(|_| Error::Invalid)?;
            let actual = p.header().sequence;
            assert_eq!(actual, seq);
            assert_eq!(p.reliable(), seq == 0);
        }
        submit_touch(bytemuck::cast_slice(&fingers), 33)?;
        let meta = AetherVideoMeta {
            timestamp_us: 50,
            sequence: 3,
            flags: 3,
            codec: 1,
            reserved: 0,
        };
        assert!(matches!(
            session.submit_video(meta, &[0; 1025]),
            Err(Error::TooSmall)
        ));
        session.submit_video(meta, &[7, 8, 9])?;
        let mut buf = [0; 3];
        let mut m = AetherVideoMeta {
            sequence: 0,
            ..meta
        };
        // SAFETY: The stack buffers are separate, live and sized for both calls.
        unsafe {
            assert_eq!(aether_poll_video_nal(buf.as_mut_ptr(), 2, &mut m), -4);
            assert_eq!(aether_poll_video_nal(buf.as_mut_ptr(), 3, &mut m), 3);
            assert_eq!(aether_poll_video_nal(buf.as_mut_ptr(), 3, &mut m), 0);
        }
        assert_eq!(m, meta);
        assert_eq!(buf, [7, 8, 9]);
        session.submit_audio(0, &[44; 240])?;
        session.submit_audio(2500, &[-33; 240])?;
        let mut pcm = [0; 320];
        // SAFETY: Each call receives a writable buffer of 160 stereo frames.
        unsafe {
            assert_eq!(aether_pull_audio_pcm(pcm.as_mut_ptr(), 160), 160);
            assert_eq!(&pcm[..240], &[44; 240]);
            assert_eq!(&pcm[240..], &[-33; 80]);
            assert_eq!(aether_pull_audio_pcm(pcm.as_mut_ptr(), 160), 80);
            assert_eq!(&pcm[..160], &[-33; 160]);
            assert_eq!(&pcm[160..], &[0; 160]);
        }
        drop(session);
        // SAFETY: The buffer is still writable. A null pointer is permitted for zero frames.
        unsafe {
            assert_eq!(aether_pull_audio_pcm(pcm.as_mut_ptr(), 160), -2);
            assert_eq!(aether_pull_audio_pcm(std::ptr::null_mut(), 0), 0);
        }
        assert_eq!(pcm, [0; 320]);
        let next = Session::open(128)?;
        assert_eq!(next.pop_touch(&mut pkt)?, 0);
        Ok(())
    }
}
