//! Win32 calls are isolated here. The HWND is never treated as an address to dereference.
use super::{Gamepad, InputError, Packet, Result, Target, TouchSession, map_axis};
use aether_proto::{CANCEL, DOWN, MAX_TOUCHES, UP};
use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
};
use vigem_client::{Client, DS4Report, DualShock4Wired, TargetId, XGamepad, Xbox360Wired};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::ClientToScreen,
    UI::{HiDpi::*, Input::Pointer::*, WindowsAndMessaging::*},
};

#[derive(Clone, Copy)]
struct Selection {
    handle: isize,
    pid: u32,
}
impl Selection {
    fn focused(self) -> Result<HWND> {
        let hwnd = self.handle as HWND;
        let mut pid = 0;
        // SAFETY: A stale or invalid window handle is rejected by USER32.
        // The only output pointer is a live local u32.
        let valid = unsafe {
            !hwnd.is_null()
                && self.pid != 0
                && GetForegroundWindow() == hwnd
                && GetWindowThreadProcessId(hwnd, &mut pid) != 0
                && pid == self.pid
        };
        if valid {
            Ok(hwnd)
        } else {
            Err(InputError::Target)
        }
    }
    fn bounds(self) -> Result<RECT> {
        let hwnd = self.focused()?;
        let mut rect = RECT::default();
        let mut origin = POINT::default();
        // SAFETY: The DPI context is returned by the calling thread. Output
        // buffers are initialized local values. The OS validates hwnd.
        let valid = unsafe {
            GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext())
                == DPI_AWARENESS_PER_MONITOR_AWARE
                && GetClientRect(hwnd, &mut rect) != 0
                && ClientToScreen(hwnd, &mut origin) != 0
        };
        if !valid || rect.right <= 0 || rect.bottom <= 0 {
            return Err(InputError::Target);
        }
        Ok(RECT {
            left: origin.x,
            top: origin.y,
            right: origin.x.checked_add(rect.right).ok_or(InputError::Target)?,
            bottom: origin
                .y
                .checked_add(rect.bottom)
                .ok_or(InputError::Target)?,
        })
    }
}

#[derive(Clone, Copy, Default)]
struct Finger {
    x: i32,
    y: i32,
    pressure: u8,
    radius: u8,
}

static IN_USE: AtomicBool = AtomicBool::new(false);

pub struct ForegroundWindow {
    selection: Selection,
    fingers: [Option<Finger>; MAX_TOUCHES],
}

impl ForegroundWindow {
    /// The caller must be per-monitor DPI aware. A hidden, obscured or unfocused
    /// target is ineligible for this fallback. Only one instance per process.
    pub fn connect(hwnd: isize, pid: u32) -> Result<TouchSession> {
        let selection = Selection { handle: hwnd, pid };
        selection.bounds()?;
        if IN_USE.swap(true, Ordering::AcqRel) {
            return Err(InputError::Target);
        }
        let target = Self {
            selection,
            fingers: [None; MAX_TOUCHES],
        };
        // SAFETY: Ten contacts are within the documented USER32 limit.
        if unsafe { InitializeTouchInjection(MAX_TOUCHES as u32, TOUCH_FEEDBACK_NONE) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        TouchSession::start(target)
    }

    fn dispatch(
        &self,
        fingers: &[Option<Finger>; MAX_TOUCHES],
        down: u16,
        up: u16,
        area: Option<RECT>,
    ) -> Result<()> {
        let mut events = [POINTER_TOUCH_INFO::default(); MAX_TOUCHES];
        let mut count = 0usize;
        for (id, finger) in fingers.iter().enumerate() {
            let Some(f) = finger else { continue };
            let contact = &mut events[count];
            let pt = POINT { x: f.x, y: f.y };
            let bit = 1u16 << id;
            contact.pointerInfo.pointerId = (id + 1) as u32;
            contact.pointerInfo.pointerType = PT_TOUCH;
            contact.pointerInfo.ptPixelLocation = pt;
            contact.pointerInfo.pointerFlags = if let Some(bounds) = area {
                // SAFETY: These APIs consume a POINT by value and OS-validated
                // handles. Reject overlap, off-target pixels and stale touches.
                let root = unsafe { GetAncestor(WindowFromPoint(pt), GA_ROOT) };
                if root != self.selection.handle as HWND
                    || pt.x < bounds.left
                    || pt.x >= bounds.right
                    || pt.y < bounds.top
                    || pt.y >= bounds.bottom
                {
                    return Err(InputError::Target);
                }
                let r = i32::from(f.radius).max(1);
                contact.touchMask = TOUCH_MASK_CONTACTAREA | TOUCH_MASK_PRESSURE;
                contact.rcContact = RECT {
                    left: bounds.left.max(pt.x.saturating_sub(r)),
                    top: bounds.top.max(pt.y.saturating_sub(r)),
                    right: bounds.right.min(pt.x.saturating_add(r)),
                    bottom: bounds.bottom.min(pt.y.saturating_add(r)),
                };
                contact.pressure = (u32::from(f.pressure) * 1024 + 127) / 255;
                if up & bit != 0 {
                    POINTER_FLAG_UP
                } else {
                    let action = if down & bit != 0 {
                        POINTER_FLAG_DOWN
                    } else {
                        POINTER_FLAG_UPDATE
                    };
                    POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT | action
                }
            } else {
                POINTER_FLAG_CANCELED | POINTER_FLAG_UP
            };
            count += 1;
        }
        if count == 0 {
            return Ok(());
        }
        if area.is_some() {
            self.selection.focused()?;
        }
        // SAFETY: count is bounded by the ten slots. USER32 reads the prefix
        // synchronously and stores no reference to this stack allocation.
        if unsafe { InjectTouchInput(count as u32, events.as_ptr()) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }
}

impl Target for ForegroundWindow {
    fn apply(&mut self, packet: Packet<'_>) -> Result<()> {
        let frame = packet.touches()?;
        let mut down = 0u16;
        let mut up = 0u16;
        let bounds = self.selection.bounds()?;
        let mut next = self.fingers;
        for c in frame.contacts() {
            let id = usize::from(c.pointer_id);
            if c.action == CANCEL {
                return self.cancel();
            }
            // USER32 requires an UP at the exact last accepted pixel.
            if c.action == UP {
                up |= 1 << id;
                continue;
            }
            if c.action == DOWN {
                down |= 1 << id
            }
            next[id] = Some(Finger {
                x: map_axis(bounds.left, bounds.right - bounds.left, c.x_norm)?,
                y: map_axis(bounds.top, bounds.bottom - bounds.top, c.y_norm)?,
                pressure: c.pressure,
                radius: c.touch_major,
            });
        }
        self.dispatch(&next, down, up, Some(bounds))?;
        for (id, slot) in next.iter_mut().enumerate() {
            if up & (1 << id) != 0 {
                *slot = None
            }
        }
        self.fingers = next;
        Ok(())
    }
    fn cancel(&mut self) -> Result<()> {
        self.dispatch(&self.fingers, 0, 0, None)?;
        self.fingers.fill(None);
        Ok(())
    }
}
impl Drop for ForegroundWindow {
    fn drop(&mut self) {
        let _ = self.cancel();
        IN_USE.store(false, Ordering::Release);
    }
}

enum Pad {
    Xbox(Xbox360Wired<Client>),
    DualShock(DualShock4Wired<Client>),
}

/// ViGEmBus is an optional, separately installed driver. Its device is visible
/// system-wide. Use only under explicit authorization for the selected process.
pub struct VirtualPad {
    selection: Selection,
    target: Pad,
}

fn driver(e: vigem_client::Error) -> InputError {
    io::Error::other(e).into()
}
impl VirtualPad {
    pub fn xbox(hwnd: isize, pid: u32) -> Result<Self> {
        let selection = Selection { handle: hwnd, pid };
        selection.focused()?;
        let mut pad =
            Xbox360Wired::new(Client::connect().map_err(driver)?, TargetId::XBOX360_WIRED);
        pad.plugin().map_err(driver)?;
        pad.wait_ready().map_err(driver)?;
        Ok(Self {
            selection,
            target: Pad::Xbox(pad),
        })
    }
    pub fn dualshock(hwnd: isize, pid: u32) -> Result<Self> {
        let selection = Selection { handle: hwnd, pid };
        selection.focused()?;
        let mut pad = DualShock4Wired::new(
            Client::connect().map_err(driver)?,
            TargetId::DUALSHOCK4_WIRED,
        );
        pad.plugin().map_err(driver)?;
        pad.wait_ready().map_err(driver)?;
        Ok(Self {
            selection,
            target: Pad::DualShock(pad),
        })
    }
    /// Only update from an authenticated, currently streaming player.
    pub fn update(
        &mut self,
        session: &aether_proto::SessionState,
        peer: aether_proto::Role,
        pad: Gamepad,
    ) -> Result<()> {
        if peer != aether_proto::Role::Player {
            return Err(aether_proto::Error::Forbidden.into());
        }
        if session.state() != aether_proto::State::Streaming || self.selection.focused().is_err() {
            self.release()?;
            return Err(InputError::Target);
        }
        self.report(pad)
    }
    pub fn release(&mut self) -> Result<()> {
        self.report(Gamepad::default())
    }
    fn report(&mut self, pad: Gamepad) -> Result<()> {
        match &mut self.target {
            Pad::Xbox(x) => x.update(&XGamepad {
                buttons: pad.buttons.into(),
                thumb_lx: pad.left[0],
                thumb_ly: pad.left[1],
                thumb_rx: pad.right[0],
                thumb_ry: pad.right[1],
                left_trigger: pad.triggers[0],
                right_trigger: pad.triggers[1],
            }),
            Pad::DualShock(ds) => {
                let axis = |v: i16| ((i32::from(v) + 32768) >> 8) as u8;
                let (buttons, special) = pad.ds4_buttons();
                ds.update(&DS4Report {
                    buttons,
                    special,
                    thumb_lx: axis(pad.left[0]),
                    thumb_ly: axis(pad.left[1].saturating_neg()),
                    thumb_rx: axis(pad.right[0]),
                    thumb_ry: axis(pad.right[1].saturating_neg()),
                    trigger_l: pad.triggers[0],
                    trigger_r: pad.triggers[1],
                })
            }
        }
        .map_err(driver)
    }
}
impl Drop for VirtualPad {
    fn drop(&mut self) {
        let _ = self.release();
    }
}
