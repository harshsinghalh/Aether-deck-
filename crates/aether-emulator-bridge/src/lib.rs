#![forbid(unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Explicitly selected local emulators. No probing of arbitrary TCP ports.
mod adb;
mod apps;
pub mod profiles;
pub use apps::{
    bluestacks, connect_local, display_size, foreground_package, install_apk, launch_package,
    packages, play_store,
};
use std::{
    io,
    net::SocketAddrV4,
    path::Path,
    process::{Child, Command, Stdio},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Avd,
    BlueStacks,
    MuMu,
    LdPlayer,
    Wsa,
    Waydroid,
    Native,
}
pub fn classify(executable: &str) -> Backend {
    let file = executable.rsplit(['/', '\\']).next().unwrap_or_default();
    match file.to_ascii_lowercase().as_str() {
        "emulator.exe"
        | "qemu-system-x86_64.exe"
        | "qemu-system-aarch64.exe"
        | "qemu-system-i386.exe" => Backend::Avd,
        "hd-player.exe" | "bluestacks.exe" => Backend::BlueStacks,
        "mumuplayer.exe" | "mumuplayerglobal.exe" | "nemuplayer.exe" | "mumunxmain.exe" => {
            Backend::MuMu
        }
        "dnplayer.exe" | "ldplayer.exe" | "ldvboxheadless.exe" => Backend::LdPlayer,
        "wsaclient.exe" | "wsaservice.exe" | "wsasettings.exe" => Backend::Wsa,
        "waydroid" | "waydroid.exe" => Backend::Waydroid,
        _ => Backend::Native,
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Device {
    pub serial: String,
    /// AVD serials are console IDs. Never infer a TCP port from a custom console.
    pub endpoint: Option<SocketAddrV4>,
}

/// Use only devices already connected and authorized in the user's local ADB server.
/// In particular, do not silently redirect physical Android phones or remote targets.
pub fn inventory(lines: &str) -> Vec<Device> {
    let mut devices: Vec<_> = lines
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let serial = fields.next()?;
            if fields.next()? != "device" || fields.any(|s| s.starts_with("usb:")) {
                return None;
            }
            let endpoint = if let Some(port) = serial.strip_prefix("emulator-") {
                let value = port.parse::<u16>().ok()?;
                if !(5554..=5682).contains(&value)
                    || !value.is_multiple_of(2)
                    || port != value.to_string()
                {
                    return None;
                }
                None
            } else {
                let addr = serial.parse::<SocketAddrV4>().ok()?;
                if addr.ip().octets() != [127, 0, 0, 1] || addr.port() == 0 {
                    return None;
                }
                Some(addr)
            };
            Some(Device {
                serial: serial.to_owned(),
                endpoint,
            })
        })
        .collect();
    devices.sort();
    devices.dedup();
    devices
}
fn executable(path: &Path) -> io::Result<()> {
    if !path.is_absolute() || !path.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "select the absolute executable path",
        ));
    }
    #[cfg(windows)]
    if !path
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("exe"))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a Windows executable",
        ));
    }
    Ok(())
}
pub fn adb_devices(adb: &Path) -> io::Result<Vec<Device>> {
    executable(adb)?;
    let output = adb::run(adb::command(adb).args(["devices", "-l"]), adb::SHORT)?;
    if !output.ok {
        return Err(io::Error::other("local ADB inventory failed"));
    }
    Ok(inventory(&output.stdout))
}

/// Launch only an explicit user selection. No shell, desktop capture or privilege elevation.
/// The caller can monitor the child with try_wait. Never kill an already-running emulator.
pub fn launch(path: &Path, args: &[String]) -> io::Result<Child> {
    executable(path)?;
    Command::new(path).args(args).stdin(Stdio::null()).spawn()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub name: String,
    pub backend: Backend,
}
#[cfg(windows)]
pub fn running() -> io::Result<Vec<Process>> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::*,
    };
    // SAFETY: Process enumeration ignores the process id and grants no process access.
    let handle = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: The Win32 record contains only integers and a UTF-16 array.
    let mut item: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    item.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut result = Vec::new();
    // SAFETY: A live process snapshot and initialized, correctly sized destination.
    let mut ok = unsafe { Process32FirstW(handle, &mut item) };
    while ok != 0 {
        let n = item
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(item.szExeFile.len());
        let name = String::from_utf16_lossy(&item.szExeFile[..n]);
        let backend = classify(&name);
        if backend != Backend::Native {
            result.push(Process {
                pid: item.th32ProcessID,
                name,
                backend,
            })
        }
        // SAFETY: Reuses the same initialized buffer and owned snapshot.
        ok = unsafe { Process32NextW(handle, &mut item) };
    }
    let err = io::Error::last_os_error();
    // SAFETY: Successful snapshot creation transfers one handle that we close once.
    unsafe { CloseHandle(handle) };
    if err.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
        return Err(err);
    }
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_executable_names() {
        for (name, kind) in [
            (r"C:\Apps\HD-Player.EXE", Backend::BlueStacks),
            ("MuMuPlayer.exe", Backend::MuMu),
            ("dnplayer.exe", Backend::LdPlayer),
            ("WsaClient.exe", Backend::Wsa),
            ("qemu-system-x86_64.exe", Backend::Avd),
            ("/bin/waydroid", Backend::Waydroid),
            ("HD-Player.exe.bak", Backend::Native),
        ] {
            assert_eq!(classify(name), kind)
        }
    }
    #[test]
    fn no_implicit_remote_or_usb() {
        let list = inventory(
            "List of devices attached\r\nemulator-5554 device model:Handset\r\nemulator-5555 device\n127.0.0.1:5555 device\n127.0.0.1:5555 device\n127.0.0.1:0 device\n127.0.0.1:5559 offline\n127.0.0.1:5557 unauthorized\nFA1283 device\n192.168.1.55:5555 device\n",
        );
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].serial, "127.0.0.1:5555");
        assert_eq!(list[1].serial, "emulator-5554");
        assert!(list[1].endpoint.is_none());
    }
    #[test]
    fn reject_path_search() {
        assert!(launch(Path::new("emulator.exe"), &[]).is_err())
    }
}
