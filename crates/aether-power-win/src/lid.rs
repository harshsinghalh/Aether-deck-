//! Opt-in AC lid override. The independent watchdog owns normal rollback.
//! Host and watchdog both snapshot the same setting before the commit handshake.
use super::{Action, AwayMode, Policy, ThermalProbe, read_power};
use std::{
    io::{self, Read, Write},
    os::windows::process::CommandExt,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    ptr,
    sync::mpsc,
    thread,
    time::Duration,
};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, LocalFree, WAIT_ABANDONED, WAIT_OBJECT_0},
        System::{
            Power::*,
            SystemServices::{GUID_LIDCLOSE_ACTION, GUID_SYSTEM_BUTTON_SUBGROUP},
            Threading::*,
        },
    },
    core::{GUID, w},
};

fn checked(code: u32) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32))
    }
}
fn unavailable() -> io::Error {
    io::Error::other("temporary AC lid override unavailable")
}
fn guid_bytes(g: GUID) -> [u8; 16] {
    let mut bytes = [0; 16];
    bytes[..4].copy_from_slice(&g.data1.to_be_bytes());
    bytes[4..6].copy_from_slice(&g.data2.to_be_bytes());
    bytes[6..8].copy_from_slice(&g.data3.to_be_bytes());
    bytes[8..].copy_from_slice(&g.data4);
    bytes
}
struct Exclusive(HANDLE);
impl Exclusive {
    fn acquire() -> io::Result<Self> {
        // SAFETY: The global mutex has default security and a static UTF-16 name.
        // Success assigns ownership to the calling thread until Drop.
        unsafe {
            let handle = CreateMutexW(ptr::null(), 0, w!(r"Global\AetherDeck-Lid-AC-v1"));
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            if !matches!(
                WaitForSingleObject(handle, 0),
                WAIT_OBJECT_0 | WAIT_ABANDONED
            ) {
                CloseHandle(handle);
                return Err(io::Error::other("another AC lid session owns the lease"));
            }
            Ok(Self(handle))
        }
    }
}
impl Drop for Exclusive {
    fn drop(&mut self) {
        // SAFETY: The guard owns the mutex on this same thread.
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}
fn active() -> io::Result<GUID> {
    let mut p = ptr::null_mut();
    // SAFETY: The system returns a LocalAlloc GUID on success. Copy, then free once.
    unsafe {
        checked(PowerGetActiveScheme(ptr::null_mut(), &mut p))?;
        if p.is_null() {
            return Err(unavailable());
        }
        let id = *p;
        LocalFree(p.cast());
        Ok(id)
    }
}
#[derive(Clone, Copy)]
struct Snapshot {
    scheme: GUID,
    ac: u32,
    dc: u32,
}
impl Snapshot {
    fn read(scheme: GUID) -> io::Result<Self> {
        let (mut ac, mut dc) = (0, 0);
        // SAFETY: The null registry root is the documented default. The only IDs used are
        // the original user scheme, system button subgroup and lid action.
        unsafe {
            checked(PowerSettingAccessCheck(
                ACCESS_AC_POWER_SETTING_INDEX,
                &GUID_LIDCLOSE_ACTION,
            ))?;
            checked(PowerReadACValueIndex(
                ptr::null_mut(),
                &scheme,
                &GUID_SYSTEM_BUTTON_SUBGROUP,
                &GUID_LIDCLOSE_ACTION,
                &mut ac,
            ))?;
            checked(PowerReadDCValueIndex(
                ptr::null_mut(),
                &scheme,
                &GUID_SYSTEM_BUTTON_SUBGROUP,
                &GUID_LIDCLOSE_ACTION,
                &mut dc,
            ))?;
        }
        if ac > 3 || dc > 3 {
            return Err(unavailable());
        }
        Ok(Self { scheme, ac, dc })
    }
    fn journal(self) -> [u8; 18] {
        let mut bytes = [0; 18];
        bytes[..16].copy_from_slice(&guid_bytes(self.scheme));
        bytes[16] = self.ac as u8;
        bytes[17] = self.dc as u8;
        bytes
    }
    fn is_active(self) -> io::Result<bool> {
        Ok(guid_bytes(active()?) == guid_bytes(self.scheme))
    }
    fn set_ac(self, value: u32) -> io::Result<()> {
        // SAFETY: Only the captured AC action is written. DC is never touched.
        // Do not reactivate an obsolete power scheme after a user switch.
        unsafe {
            checked(PowerWriteACValueIndex(
                ptr::null_mut(),
                &self.scheme,
                &GUID_SYSTEM_BUTTON_SUBGROUP,
                &GUID_LIDCLOSE_ACTION,
                value,
            ))?;
            if self.is_active()? {
                checked(PowerSetActiveScheme(ptr::null_mut(), &self.scheme))?
            }
        }
        Ok(())
    }
    fn restore(self) -> io::Result<()> {
        if self.ac != 0 && Self::read(self.scheme)?.ac == 0 {
            self.set_ac(self.ac)?
        }
        Ok(())
    }
}

struct Rollback(Option<Snapshot>);
impl Rollback {
    fn restore(&mut self) -> io::Result<()> {
        if let Some(snapshot) = self.0 {
            snapshot.restore()?;
            self.0 = None;
        }
        Ok(())
    }
}
impl Drop for Rollback {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

/// An affirmative user action is required on every session. Private streaming by itself
/// must never select this mode. Pairing and strong local approval are host obligations.
pub enum Consent {
    AllowTemporaryAcLidOverride,
}

const APPROVAL: [u8; 8] = *b"ADLIDAC1";
const START: u8 = 0x43;
const BEAT: u8 = 0x51;
const STOP: u8 = 0x53;
const HEALTHY: u8 = 1;
const WARM: u8 = 2;
const RELEASED: u8 = 3;
const TIMEOUT: Duration = Duration::from_secs(4);

#[must_use = "Keep the lease only while streaming. Drop or call stop to restore the AC lid action."]
pub struct Clamshell {
    child: Child,
    command: ChildStdin,
    response: ChildStdout,
    journal: Option<Snapshot>,
}
impl Clamshell {
    /// Start the independently supervised, AC-only override. Run on a dedicated worker.
    pub fn start(_consent: Consent, policy: Policy) -> io::Result<Self> {
        let snapshot = Snapshot::read(active()?)?;
        let path = std::env::current_exe()?.with_file_name("aether-lid-watchdog.exe");
        let mut child = Command::new(path)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let command = child.stdin.take().ok_or_else(unavailable)?;
        let response = child.stdout.take().ok_or_else(unavailable)?;
        let mut lease = Self {
            child,
            command,
            response,
            journal: None,
        };
        lease.command.write_all(&APPROVAL)?;
        lease
            .command
            .write_all(&[policy.warn_c, policy.floor_percent])?;
        let mut journal = [0; 18];
        lease.response.read_exact(&mut journal)?;
        if journal != snapshot.journal() {
            return Err(unavailable());
        }
        lease.journal = Some(snapshot);
        lease.command.write_all(&[START])?;
        if lease.reply()? != Action::Continue {
            return Err(unavailable());
        }
        Ok(lease)
    }
    fn reply(&mut self) -> io::Result<Action> {
        let mut status = [0];
        self.response.read_exact(&mut status)?;
        match status[0] {
            HEALTHY => Ok(Action::Continue),
            WARM => Ok(Action::Throttle),
            RELEASED => Ok(Action::Release),
            _ => Err(unavailable()),
        }
    }
    /// Call every two seconds. On errors and critical readings the consumed guard closes.
    pub fn pulse(mut self) -> io::Result<(Action, Option<Self>)> {
        self.command.write_all(&[BEAT])?;
        let action = self.reply()?;
        Ok((action, (action != Action::Release).then_some(self)))
    }
    fn finish(&mut self) -> io::Result<()> {
        let _ = self.command.write_all(&[STOP]);
        let status = self.child.wait()?;
        if !status.success()
            && let Some(snapshot) = self.journal
        {
            let _exclusive = Exclusive::acquire()?;
            snapshot.restore()?;
        }
        self.journal = None;
        if status.success() {
            Ok(())
        } else {
            Err(unavailable())
        }
    }
    pub fn stop(mut self) -> io::Result<()> {
        self.finish()
    }
}
impl Drop for Clamshell {
    fn drop(&mut self) {
        if self.journal.is_some() {
            let _ = self.finish();
        }
    }
}

/// Watchdog entry point. Stdin and stdout are reserved for the inherited private pipes.
/// This process never receives media, keys, network data or arbitrary setting values.
pub fn run_watchdog() -> io::Result<()> {
    let mut input = io::stdin();
    let mut output = io::stdout();
    let mut header = [0u8; 8];
    input.read_exact(&mut header)?;
    if header != APPROVAL {
        return Err(unavailable());
    }
    let mut settings = [0; 2];
    input.read_exact(&mut settings)?;
    let policy = Policy::new(settings[0], settings[1]).ok_or_else(unavailable)?;
    let _exclusive = Exclusive::acquire()?;
    let snapshot = Snapshot::read(active()?)?;
    let sensors = ThermalProbe::new()?;
    let safety = || -> io::Result<Action> {
        Ok(policy.decide(read_power(Some(sensors.sample()?.hottest()), true)?))
    };
    if safety()? != Action::Continue {
        return Err(unavailable());
    }
    let (tx, rx) = mpsc::sync_channel(0);
    thread::Builder::new()
        .name("host-liveness".into())
        .spawn(move || {
            let mut b = [0];
            while input.read_exact(&mut b).is_ok() {
                if tx.send(b[0]).is_err() || b[0] == STOP {
                    break;
                }
            }
        })?;
    output.write_all(&snapshot.journal())?;
    output.flush()?;
    if rx.recv_timeout(TIMEOUT) != Ok(START)
        || !snapshot.is_active()?
        || Snapshot::read(snapshot.scheme)?.journal() != snapshot.journal()
        || safety()? != Action::Continue
    {
        return Err(unavailable());
    }
    let _away = AwayMode::acquire()?;
    let mut rollback = Rollback(Some(snapshot));
    if snapshot.ac != 0 {
        snapshot.set_ac(0)?
    }
    output.write_all(&[HEALTHY])?;
    output.flush()?;
    while let Ok(BEAT) = rx.recv_timeout(TIMEOUT) {
        if !snapshot.is_active()? || Snapshot::read(snapshot.scheme)?.ac != 0 {
            break;
        }
        let code = match safety()? {
            Action::Continue => HEALTHY,
            Action::Throttle => WARM,
            Action::Release => break,
        };
        output.write_all(&[code])?;
        output.flush()?;
    }
    rollback.restore()?;
    drop(_away);
    let _ = output.write_all(&[RELEASED]).and_then(|()| output.flush());
    Ok(())
}
