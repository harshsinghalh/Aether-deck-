#![forbid(unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A session-scoped Windows power request with a fail-closed thermal policy.
//! Away mode never writes power settings. AC lid override requires opt-in and a watchdog.
use std::time::Duration;
pub const POLL_INTERVAL: Duration = Duration::from_secs(2);
pub const CRITICAL_C: u8 = 95;

#[derive(Clone, Copy, Debug)]
pub struct Policy {
    warn_c: u8,
    floor_percent: u8,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            warn_c: 88,
            floor_percent: 15,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Continue,
    Throttle,
    Release,
}
#[derive(Clone, Copy, Debug)]
pub struct Reading {
    pub ac: Option<bool>,
    pub battery_percent: Option<u8>,
    pub hottest_c: Option<u8>,
    pub lid_closed: bool,
}
impl Policy {
    pub fn new(warn_c: u8, floor_percent: u8) -> Option<Self> {
        (warn_c > 0 && warn_c < CRITICAL_C && (1..=100).contains(&floor_percent)).then_some(Self {
            warn_c,
            floor_percent,
        })
    }
    pub fn decide(&self, r: Reading) -> Action {
        if r.hottest_c.is_some_and(|t| t >= CRITICAL_C)
            || (r.lid_closed
                && (r.ac != Some(true)
                    || !matches!(r.hottest_c, Some(1..))
                    || !matches!(r.battery_percent, Some(1..=100))))
        {
            return Action::Release;
        }
        if r.hottest_c.is_some_and(|t| t >= self.warn_c)
            || r.battery_percent.is_some_and(|p| p < self.floor_percent)
        {
            return Action::Throttle;
        }
        Action::Continue
    }
}

#[cfg(windows)]
pub use native::*;
#[cfg(windows)]
mod native {
    use super::*;
    use std::io;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
        System::{
            Power::*,
            SystemServices::POWER_REQUEST_CONTEXT_VERSION,
            Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0},
        },
    };

    pub fn read_power(hottest_c: Option<u8>, lid_closed: bool) -> io::Result<Reading> {
        let mut s = SYSTEM_POWER_STATUS::default();
        // SAFETY: The out parameter points to a writable structure valid for this call.
        if unsafe { GetSystemPowerStatus(&mut s) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Reading {
            ac: match s.ACLineStatus {
                0 => Some(false),
                1 => Some(true),
                _ => None,
            },
            battery_percent: (s.BatteryLifePercent <= 100).then_some(s.BatteryLifePercent),
            hottest_c,
            lid_closed,
        })
    }

    #[must_use = "dropping the guard releases both requests"]
    pub struct AwayMode {
        request: HANDLE,
        system: bool,
        away: bool,
    }
    impl AwayMode {
        /// Call only after user authorization. No display request is acquired.
        pub fn acquire() -> io::Result<Self> {
            let mut text: Vec<u16> = "AetherDeck private game stream\0".encode_utf16().collect();
            let context = REASON_CONTEXT {
                Version: POWER_REQUEST_CONTEXT_VERSION,
                Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
                Reason: REASON_CONTEXT_0 {
                    SimpleReasonString: text.as_mut_ptr(),
                },
            };
            // SAFETY: The simple-string discriminator matches the union. Its UTF-16 storage
            // remains valid and NUL-terminated until PowerCreateRequest has copied it.
            let request = unsafe { PowerCreateRequest(&context) };
            if request.is_null() || request == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            let mut guard = Self {
                request,
                system: false,
                away: false,
            };
            // SAFETY: This guard owns the open request and records only successful increments.
            unsafe {
                if PowerSetRequest(request, PowerRequestSystemRequired) == 0 {
                    return Err(io::Error::last_os_error());
                }
                guard.system = true;
                if PowerSetRequest(request, PowerRequestAwayModeRequired) == 0 {
                    return Err(io::Error::last_os_error());
                }
                guard.away = true;
            }
            Ok(guard)
        }
        /// Consume this lease on a critical reading or missing telemetry.
        pub fn check(
            self,
            policy: Policy,
            hottest_c: Option<u8>,
            lid_closed: bool,
        ) -> io::Result<(Action, Option<Self>)> {
            let action = policy.decide(read_power(hottest_c, lid_closed)?);
            Ok((action, (action != Action::Release).then_some(self)))
        }
    }
    impl Drop for AwayMode {
        fn drop(&mut self) {
            // SAFETY: Each increment is cleared once, then the sole owned handle closes.
            unsafe {
                if self.away {
                    PowerClearRequest(self.request, PowerRequestAwayModeRequired);
                }
                if self.system {
                    PowerClearRequest(self.request, PowerRequestSystemRequired);
                }
                CloseHandle(self.request);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    const NORMAL: Reading = Reading {
        hottest_c: Some(73),
        ac: Some(true),
        battery_percent: Some(84),
        lid_closed: true,
    };
    #[test]
    fn conservative_thresholds() {
        let p = Policy::default();
        assert_eq!(p.decide(NORMAL), Action::Continue);
        assert_eq!(
            p.decide(Reading {
                hottest_c: Some(88),
                ..NORMAL
            }),
            Action::Throttle
        );
        assert_eq!(
            p.decide(Reading {
                battery_percent: Some(14),
                ..NORMAL
            }),
            Action::Throttle
        );
        assert_eq!(
            p.decide(Reading {
                hottest_c: Some(95),
                lid_closed: false,
                ..NORMAL
            }),
            Action::Release
        );
        assert!(Policy::new(95, 15).is_none());
        assert!(Policy::new(88, 101).is_none());
    }
    #[test]
    fn closed_lid_needs_power_and_telemetry() {
        for reading in [
            Reading {
                ac: Some(false),
                ..NORMAL
            },
            Reading {
                battery_percent: None,
                ..NORMAL
            },
            Reading {
                hottest_c: None,
                ..NORMAL
            },
            Reading { ac: None, ..NORMAL },
        ] {
            assert_eq!(Policy::default().decide(reading), Action::Release);
        }
    }
}

#[cfg(windows)]
mod thermal;
#[cfg(windows)]
pub use thermal::{Temperatures, ThermalProbe};

#[cfg(windows)]
mod lid;
#[cfg(windows)]
pub use lid::{Clamshell, Consent, run_watchdog};
