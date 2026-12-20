#![forbid(unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Player input for an explicitly selected emulator or foreground window.
mod adb;
mod controller;
#[cfg(windows)]
mod windows;

pub use adb::Guest;
pub use controller::{Gamepad, Gyro};
#[cfg(windows)]
pub use windows::{ForegroundWindow, VirtualPad};

use aether_proto::{Packet, Role, STALL_US, Sequence, SessionState, TouchState};
use std::{
    io,
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Debug, thiserror::Error)]
pub enum InputError {
    #[error(transparent)]
    Wire(#[from] aether_proto::Error),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("touch path closed")]
    Closed,
    #[error("target unavailable or unauthorized")]
    Target,
}

type Result<T> = std::result::Result<T, InputError>;
const DEADLINE: Duration = Duration::from_micros(STALL_US);

trait Target: Send {
    fn apply(&mut self, packet: Packet<'_>) -> Result<()>;
    fn cancel(&mut self) -> Result<()>;
}

struct Route {
    target: Option<Box<dyn Target>>,
    state: TouchState,
    edges: Sequence,
    movement: Sequence,
    expiry: Option<Instant>,
    closed: bool,
}

impl Route {
    fn close(&mut self) -> Result<()> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        self.state.disconnect();
        self.expiry = None;
        // Drop the OS or ADB lease here, even when callers keep the closed session.
        self.target.take().ok_or(InputError::Closed)?.cancel()
    }

    fn deliver(&mut self, packet: Packet<'_>, now: Instant, started: Instant) -> Result<()> {
        if self.closed {
            return Err(InputError::Closed);
        }
        if self.expiry.is_some_and(|expiry| now > expiry) {
            self.close()?;
            return Err(InputError::Closed);
        }
        let frame = packet.touches()?;
        let seq = packet.header().sequence;
        // A datagram that overtakes a transition must never suppress the edge.
        // Conversely a delayed MOVE cannot apply to a recycled ID.
        let mut watermark = if frame.reliable() {
            self.edges
        } else {
            self.movement
        };
        watermark.advance(seq)?;
        if !frame.reliable() {
            let mut after_edge = self.edges;
            after_edge.advance(seq)?;
        }
        let mut next = self.state;
        next.apply(frame, now.duration_since(started).as_micros() as u64)?;
        self.target
            .as_mut()
            .ok_or(InputError::Closed)?
            .apply(packet)?;
        if frame.reliable() {
            self.edges = watermark
        } else {
            self.movement = watermark
        }
        self.state = next;
        self.expiry = (next.active_mask() != 0).then_some(now + DEADLINE);
        Ok(())
    }
}

/// One instance per authenticated player connection. Drop before switching peers.
/// The watchdog has no dependency on transport or render callbacks.
pub struct TouchSession {
    route: Arc<(Mutex<Route>, Condvar)>,
    worker: Option<JoinHandle<Result<()>>>,
    started: Instant,
}

impl TouchSession {
    fn start(target: impl Target + 'static) -> Result<Self> {
        let route = Arc::new((
            Mutex::new(Route {
                target: Some(Box::new(target)),
                state: TouchState::default(),
                edges: Sequence::default(),
                movement: Sequence::default(),
                expiry: None,
                closed: false,
            }),
            Condvar::new(),
        ));
        let watch = Arc::clone(&route);
        let worker = thread::Builder::new()
            .name("touch-expiry".into())
            .spawn(move || {
                let (lock, wake) = &*watch;
                let mut guard = lock.lock().map_err(|_| InputError::Closed)?;
                while !guard.closed {
                    guard = match guard.expiry {
                        Some(at) => {
                            let remaining = at.saturating_duration_since(Instant::now());
                            if remaining.is_zero() {
                                return guard.close();
                            }
                            wake.wait_timeout(guard, remaining)
                                .map_err(|_| InputError::Closed)?
                                .0
                        }
                        None => wake.wait(guard).map_err(|_| InputError::Closed)?,
                    }
                }
                Ok(())
            })?;
        Ok(Self {
            route,
            worker: Some(worker),
            started: Instant::now(),
        })
    }

    /// Only pass the role authenticated by the connection and the real delivery class.
    pub fn submit(
        &mut self,
        session: &SessionState,
        peer: Role,
        bytes: &[u8],
        stream: bool,
    ) -> Result<()> {
        // A spectator cannot use a malformed reliable packet to cancel a player's gesture.
        if peer != Role::Player {
            return Err(aether_proto::Error::Forbidden.into());
        }
        let (lock, wake) = &*self.route;
        let mut route = lock.lock().map_err(|_| InputError::Closed)?;
        let was_idle = route.expiry.is_none();
        let result = (|| {
            let packet = Packet::parse(bytes)?;
            session.receive(peer, packet, stream)?;
            route.deliver(packet, Instant::now(), self.started)
        })();
        match &result {
            Err(InputError::Wire(_)) if !stream => {}
            Err(_) => {
                let closed = route.close();
                wake.notify_one();
                closed?;
            }
            Ok(()) if was_idle && route.expiry.is_some() => wake.notify_one(),
            _ => {}
        }
        result
    }

    pub fn disconnect(&mut self) -> Result<()> {
        let (lock, wake) = &*self.route;
        let release = lock.lock().map_err(|_| InputError::Closed)?.close();
        wake.notify_one();
        if let Some(worker) = self.worker.take() {
            worker.join().map_err(|_| InputError::Closed)??;
        }
        release
    }
}
impl Drop for TouchSession {
    fn drop(&mut self) {
        let _ = self.disconnect();
    }
}

#[cfg(any(windows, test))]
fn map_axis(origin: i32, extent: i32, coord: u16) -> Result<i32> {
    if extent <= 0 {
        return Err(InputError::Target);
    }
    let offset = (i64::from(coord) * i64::from(extent - 1) + 32767) / 65535;
    origin.checked_add(offset as i32).ok_or(InputError::Target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aether_proto::{
        DOWN, Event, MOVE, PacketHeader, PacketType, RELIABLE, TouchContactWire, TouchFrame, UP,
    };
    use proptest::prelude::*;
    use std::sync::mpsc;

    #[test]
    fn map_edges_and_negative_desktop_coordinates() -> Result<()> {
        assert_eq!(map_axis(-1920, 1920, 0)?, -1920);
        assert_eq!(map_axis(-1920, 1920, 65535)?, -1);
        assert_eq!(map_axis(34, 1080, 32768)?, 574);
        assert!(map_axis(20, 0, 0).is_err());
        assert!(map_axis(i32::MAX, 640, 65535).is_err());
        Ok(())
    }
    proptest! {
        #[test]
        fn normalized_never_leaves_target(origin in -90000i32..90000, extent in 1i32..65536, value in any::<u16>()){
            let result=map_axis(origin,extent,value)?;
            prop_assert!((origin..origin+extent).contains(&result));
        }
    }

    // Observe genuine routed events in memory without touching a real desktop.
    struct Trace(mpsc::Sender<Option<u32>>);
    impl Target for Trace {
        fn apply(&mut self, p: Packet<'_>) -> Result<()> {
            self.0
                .send(Some(p.header().sequence))
                .map_err(|_| InputError::Closed)
        }
        fn cancel(&mut self) -> Result<()> {
            self.0.send(None).map_err(|_| InputError::Closed)
        }
    }
    fn frame(action: u8, sequence: u32) -> Result<[u8; 100]> {
        let contacts: [_; 10] = std::array::from_fn(|id| TouchContactWire {
            pointer_id: id as u8,
            action,
            x_norm: 0,
            y_norm: 0,
            pressure: 150,
            touch_major: 3,
        });
        let mut buf = [0; 100];
        let flags = if action == MOVE { 0 } else { RELIABLE };
        PacketHeader::new(PacketType::MultiTouch, flags, sequence, u64::MAX, 80)?
            .write(&mut buf)?
            .copy_from_slice(TouchFrame::new(&contacts)?.bytes());
        Ok(buf)
    }
    fn streaming() -> Result<SessionState> {
        let mut state = SessionState::default();
        for event in [Event::Begin, Event::KeysConfirmed, Event::Start] {
            state.transition(event)?;
        }
        Ok(state)
    }
    #[test]
    fn ordered_edges_not_lost_to_motion_or_spectators() -> Result<()> {
        let session = streaming()?;
        let (tx, rx) = mpsc::channel();
        let mut path = TouchSession::start(Trace(tx))?;
        path.submit(&session, Role::Player, &frame(DOWN, 1)?, true)?;
        assert!(
            path.submit(&session, Role::SpectatorReadOnly, &frame(UP, 2)?, true)
                .is_err()
        );
        path.submit(&session, Role::Player, &frame(MOVE, 4)?, false)?;
        path.submit(&session, Role::Player, &frame(UP, 3)?, true)?;
        path.submit(&session, Role::Player, &frame(DOWN, 9)?, true)?;
        assert!(
            path.submit(&session, Role::Player, &frame(MOVE, 7)?, false)
                .is_err()
        );
        assert!(
            path.submit(&session, Role::Player, &frame(DOWN, 10)?, true)
                .is_err()
        );
        path.disconnect()?;
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            [Some(1), Some(4), Some(3), Some(9), None]
        );
        Ok(())
    }
    #[test]
    fn watchdog_wakes_without_polling() -> Result<()> {
        let session = streaming()?;
        let (tx, rx) = mpsc::channel();
        let mut path = TouchSession::start(Trace(tx))?;
        let before = Instant::now();
        path.submit(&session, Role::Player, &frame(DOWN, 1)?, true)?;
        assert_eq!(rx.try_recv(), Ok(Some(1)));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(None));
        assert!(before.elapsed() >= DEADLINE);
        assert!(
            path.submit(&session, Role::Player, &frame(MOVE, 2)?, false)
                .is_err()
        );
        path.disconnect()?;
        assert!(rx.try_recv().is_err());
        Ok(())
    }
}
