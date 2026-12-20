//! Local emulator management. Keep all ADB operations on a worker thread.
use crate::{
    Device,
    adb::{self, Response},
    adb_devices,
};
use aether_proto::profile::valid_package;
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const STORE: &str = "com.android.vending";
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(30);

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn package_id(package: &str) -> io::Result<()> {
    if !valid_package(package) {
        return Err(invalid(
            "Select an Android application ID such as com.example.game.",
        ));
    }
    Ok(())
}

fn selected(adb: &Path, serial: &str, devices: &[Device]) -> io::Result<Command> {
    let device = devices
        .iter()
        .find(|device| device.serial == serial)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotConnected,
                "Selected emulator is absent or unauthorized. Refresh devices and select it again.",
            )
        })?;
    let mut cmd = adb::command(adb);
    cmd.args(["-s", &device.serial]);
    Ok(cmd)
}

// Recheck inventory before every operation. Never rely on ADB's default device.
fn target(adb: &Path, serial: &str) -> io::Result<Command> {
    selected(adb, serial, &adb_devices(adb)?)
}

fn shell(cmd: &mut Command, args: &[&str], timeout: Duration) -> io::Result<String> {
    let response = adb::run(cmd.arg("shell").args(args), timeout)?;
    let failed = response
        .stderr
        .lines()
        .chain(response.stdout.lines())
        .any(|line| {
            let text = line.trim_start();
            [
                "Error:",
                "Error type ",
                "Exception ",
                "Security exception:",
                "Failure [",
            ]
            .iter()
            .any(|prefix| text.starts_with(prefix))
        });
    if !response.ok || failed {
        return Err(io::Error::other(
            "Android rejected the request. Check that the selected emulator is running and the app is installed.",
        ));
    }
    Ok(response.stdout)
}

fn user_id(output: &str) -> io::Result<u32> {
    let id = output.trim();
    if id.bytes().all(|c| c.is_ascii_digit())
        && let Ok(value) = id.parse::<u32>()
        && value <= i32::MAX as u32
    {
        return Ok(value);
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "Android did not confirm the current user.",
    ))
}

// Android 10 pm list packages passes the symbolic 'current' user to the
// package manager as -2, which may return an empty list. Resolve it first.
fn current_user(adb: &Path, serial: &str) -> io::Result<u32> {
    user_id(&shell(
        &mut target(adb, serial)?,
        &["am", "get-current-user"],
        adb::SHORT,
    )?)
}

fn package_list(output: &str) -> io::Result<Vec<String>> {
    let mut result = Vec::new();
    for line in output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let package = line.strip_prefix("package:").ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Unexpected package list from Android.",
            )
        })?;
        if valid_package(package) {
            result.push(package.to_owned());
        }
    }
    result.sort_unstable();
    result.dedup();
    Ok(result)
}

/// Return the selected emulator's installed third-party application IDs.
/// Some packages provide services only and have no launchable activity.
pub fn packages(adb: &Path, serial: &str) -> io::Result<Vec<String>> {
    let user = current_user(adb, serial)?.to_string();
    let output = shell(
        &mut target(adb, serial)?,
        &["pm", "list", "packages", "--user", &user, "-3"],
        adb::SHORT,
    )?;
    package_list(&output)
}

fn launcher(package: &str) -> io::Result<[&str; 9]> {
    package_id(package)?;
    Ok([
        "am",
        "start",
        "-W",
        "-a",
        "android.intent.action.MAIN",
        "-c",
        "android.intent.category.LAUNCHER",
        "-p",
        package,
    ])
}

fn started(result: &str) -> io::Result<()> {
    if result.lines().any(|line| line.trim() == "Status: ok") {
        Ok(())
    } else {
        Err(io::Error::other(
            "Android did not confirm a launch. Check for a launcher activity or a pending prompt in the emulator.",
        ))
    }
}

/// Ask Android to resolve the launcher's MAIN intent inside one package.
pub fn launch_package(adb: &Path, serial: &str, package: &str) -> io::Result<()> {
    let args = launcher(package)?;
    started(&shell(&mut target(adb, serial)?, &args, LAUNCH_TIMEOUT)?)
}

/// Open Google Play in the guest. Keep sign-in, purchase and installation
/// decisions entirely within the Play Store.
pub fn play_store(adb: &Path, serial: &str, package: Option<&str>) -> io::Result<()> {
    let Some(package) = package else {
        return launch_package(adb, serial, STORE);
    };
    package_id(package)?;
    let url = format!("market://details?id={package}");
    let args = [
        "am",
        "start",
        "-W",
        "-a",
        "android.intent.action.VIEW",
        "-d",
        &url,
        "-p",
        STORE,
    ];
    started(&shell(&mut target(adb, serial)?, &args, LAUNCH_TIMEOUT)?)
}

fn resumed(output: &str) -> io::Result<String> {
    // Current Android uses topResumedActivity. Older releases use
    // mResumedActivity or ResumedActivity. Never infer focus from recents.
    let mut top = Vec::new();
    let mut resumed = Vec::new();
    for line in output.lines() {
        let Some((field, value)) = line.trim().split_once([':', '=']) else {
            continue;
        };
        let list = match field.trim() {
            "topResumedActivity" | "mTopResumedActivity" => &mut top,
            "mResumedActivity" | "ResumedActivity" => &mut resumed,
            _ => continue,
        };
        let Some(record) = value.trim().strip_prefix("ActivityRecord{") else {
            continue;
        };
        if let Some(package) = record.split_ascii_whitespace().find_map(|token| {
            let (package, class) = token.split_once('/')?;
            (valid_package(package) && !class.is_empty()).then_some(package)
        }) {
            list.push(package);
        }
    }
    let choices = if top.is_empty() { resumed } else { top };
    if let Some(&package) = choices.first()
        && choices.iter().all(|&other| other == package)
    {
        return Ok(package.to_owned());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "Unable to identify one foreground application. Bring the game to the front in the selected emulator.",
    ))
}

pub fn foreground_package(adb: &Path, serial: &str) -> io::Result<String> {
    let output = shell(
        &mut target(adb, serial)?,
        &["dumpsys", "activity", "activities"],
        adb::SHORT,
    )?;
    resumed(&output)
}

fn local_file(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return false;
        }
    }
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
}

fn validate_apk(path: &Path) -> io::Result<()> {
    if !path
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("apk"))
        || !local_file(path)
    {
        return Err(invalid("Choose an absolute path to one regular .apk file."));
    }
    // Reject obviously wrong file types early. The guest's package manager
    // performs authoritative manifest, signing and ABI checks.
    let mut file = File::open(path)?;
    let mut header = [0u8; 4];
    if file.metadata()?.len() < 22
        || file.read_exact(&mut header).is_err()
        || header != *b"PK\x03\x04"
    {
        return Err(invalid("The selected file is not an APK archive."));
    }
    Ok(())
}

fn install_command(command: &mut Command, apk: &Path, user: u32) {
    // -R disables PackageManager's default replace-existing behavior. Streaming
    // passes the path only to the local client and avoids a guest shell path.
    command
        .args(["install", "--streaming", "-R", "--user"])
        .arg(user.to_string())
        .arg(apk);
}

fn installed(response: Response) -> io::Result<()> {
    let lines = response.stdout.lines().chain(response.stderr.lines());
    let mut success = false;
    for line in lines.map(str::trim) {
        if let Some((_, description)) = line.split_once("Failure [") {
            let reason = description.split([':', ']']).next().unwrap_or_default();
            if reason.starts_with("INSTALL_")
                && reason.len() <= 96
                && reason
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            {
                return Err(io::Error::other(format!(
                    "Android rejected the APK ({reason})."
                )));
            }
            return Err(io::Error::other("Android rejected the APK."));
        }
        if line == "Success" {
            success = true;
        }
    }
    if response.ok && success {
        return Ok(());
    }
    Err(io::Error::other(
        "Installation was not confirmed. Check the emulator, free space and APK compatibility.",
    ))
}

/// Install one explicitly selected and confirmed APK in the selected guest.
/// No replacement, downgrade, test-only, signature override or permission grants.
pub fn install_apk(adb: &Path, serial: &str, apk: &Path) -> io::Result<()> {
    validate_apk(apk)?;
    let user = current_user(adb, serial)?;
    let mut command = target(adb, serial)?;
    install_command(&mut command, apk, user);
    installed(adb::run(&mut command, Duration::from_secs(180))?)
}

/// Check only conventional BlueStacks installation locations. A caller must
/// still show the path and obtain the user's launch decision.
pub fn bluestacks() -> Option<PathBuf> {
    #[cfg(windows)]
    for folder in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
        let Some(root) = std::env::var_os(folder) else {
            continue;
        };
        for edition in ["BlueStacks_nxt", "BlueStacks"] {
            let exe = Path::new(&root).join(edition).join("HD-Player.exe");
            if local_file(&exe) {
                return Some(exe);
            }
        }
    }
    None
}

/// Connect only to the exact loopback endpoint entered in the library.
/// Device selection remains a separate step, with a fresh authorization check.
pub fn connect_local(adb_path: &Path, port: u16) -> io::Result<Vec<Device>> {
    crate::executable(adb_path)?;
    if port < 1024 || port == 5037 {
        return Err(invalid(
            "Enter the emulator's ADB port, not the ADB server port.",
        ));
    }
    let endpoint = format!("127.0.0.1:{port}");
    let reply = adb::run(
        adb::command(adb_path).args(["connect", &endpoint]),
        adb::SHORT,
    )?;
    if !reply.ok {
        return Err(io::Error::other("ADB could not connect to this emulator."));
    }
    let devices = adb_devices(adb_path)?;
    if !devices.iter().any(|d| d.serial == endpoint) {
        return Err(io::Error::other(
            "Check the port and authorize the connection inside the emulator, then refresh.",
        ));
    }
    Ok(devices)
}

/// WindowManager's current display bounds include the guest's rotation and
/// logical size override. A nested emulator window can be at a different scale.
fn current_dimensions(output: &str) -> io::Result<(u16, u16)> {
    let bad = || {
        io::Error::other(
            "Android did not report a unique current size for display 0. Use PC touch or check the emulator.",
        )
    };
    let mut primary = false;
    let mut dims = None;
    for line in output.lines() {
        for token in line.split_ascii_whitespace() {
            if let Some(id) = token.strip_prefix("mDisplayId=") {
                primary = id.trim_end_matches([',', '}']) == "0";
            }
            if let Some(size) = token.strip_prefix("cur=")
                && primary
            {
                let (w, h) = size
                    .trim_end_matches([',', '}'])
                    .split_once('x')
                    .ok_or_else(bad)?;
                let pair = (
                    w.parse::<u16>().map_err(|_| bad())?,
                    h.parse::<u16>().map_err(|_| bad())?,
                );
                if pair.0 < 2 || pair.1 < 2 || dims.is_some_and(|seen| seen != pair) {
                    return Err(bad());
                }
                dims = Some(pair);
            }
        }
    }
    dims.ok_or_else(bad)
}

pub fn display_size(adb: &Path, serial: &str) -> io::Result<(u16, u16)> {
    current_dimensions(&shell(
        &mut target(adb, serial)?,
        &["dumpsys", "window", "displays"],
        adb::SHORT,
    )?)
}

#[cfg(test)]
mod display_tests {
    use super::*;
    #[test]
    fn pick_rotated_primary_display_only() -> io::Result<()> {
        assert_eq!(
            current_dimensions(
                "Display: mDisplayId=2\n init=800x600 cur=800x600\nDisplay: mDisplayId=0\n init=1080x1920 cur=1920x1080 app=1920x1050\n"
            )?,
            (1920, 1080)
        );
        for invalid in [
            "mDisplayId=3 cur=1600x900",
            "cur=200x400",
            "mDisplayId=0 cur=0x50",
            "mDisplayId=0 cur=800x600 cur=700x700",
        ] {
            assert!(current_dimensions(invalid).is_err());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn package_parsing_rejects_nonidentifiers() -> io::Result<()> {
        let list = package_list(
            "package:com.game.two\r\npackage:com.game.A_3\r\npackage:com.game.two\npackage:wrong;id\n",
        )?;
        assert_eq!(list, ["com.game.A_3", "com.game.two"]);
        for input in [
            "", "-n", "a..b", "a.b c", "a.b;id", "a.b&x", "a.b\n", "a.b/g", "a.b$(id)", "a.b%20",
        ] {
            assert!(launcher(input).is_err());
            let e = play_store(Path::new("unselected"), "emulator-5554", Some(input));
            assert!(matches!(e, Err(ref err) if err.kind() == io::ErrorKind::InvalidInput));
        }
        let args = launcher("com.dts.freefireth")?;
        assert_eq!(args[7..], ["-p", "com.dts.freefireth"]);
        assert!(package_list("User restricted").is_err());
        Ok(())
    }

    #[test]
    fn constrain_package_operations_to_one_android_user() -> io::Result<()> {
        assert_eq!(user_id("0\r\n")?, 0);
        assert_eq!(user_id("10")?, 10);
        for bad in ["", "-2", "all", "1 -g", "0;id", "0\n1", "2147483648"] {
            assert!(user_id(bad).is_err());
        }
        Ok(())
    }

    #[test]
    fn foreground_resolution_uses_resumed_record_only() -> io::Result<()> {
        let old = "  mResumedActivity: ActivityRecord{c79c u0 com.game.one/.Main t2}\r\n";
        let modern = "topResumedActivity=ActivityRecord{27d u0 com.game.two/com.studio.Play t82}";
        assert_eq!(resumed(old)?, "com.game.one");
        assert_eq!(resumed(modern)?, "com.game.two");
        assert_eq!(resumed(&format!("{old}{modern}"))?, "com.game.two");
        assert!(resumed("mLastPausedActivity: ActivityRecord{d u0 com.other.app/.A t2}").is_err());
        assert!(resumed(&format!("{old}{}", old.replace("one", "two"))).is_err());
        assert!(resumed("mResumedActivity: null").is_err());
        assert!(resumed("topResumedActivity=ActivityRecord{e u0 a.b;cmd/.C}").is_err());
        Ok(())
    }

    #[test]
    fn explicit_local_serial_and_single_apk_argument() -> io::Result<()> {
        let devices = crate::inventory(
            "emulator-5554 device\nemulator-5556 device usb:1-1\n127.0.0.1:5560 offline\n192.168.0.42:5555 device\nFA12 device\n",
        );
        let adb = Path::new("adb");
        for serial in [
            "",
            "emulator-5556",
            "emulator-5554 -e",
            "FA12",
            "127.0.0.1:5560",
            "192.168.0.42:5555",
        ] {
            assert!(selected(adb, serial, &devices).is_err());
        }
        let mut command = selected(adb, "emulator-5554", &devices)?;
        let apk = "/game library/Name & Edition.apk";
        install_command(&mut command, Path::new(apk), 10);
        let args = command.get_args().collect::<Vec<_>>();
        let expected = [
            "-H",
            "127.0.0.1",
            "-P",
            "5037",
            "-s",
            "emulator-5554",
            "install",
            "--streaming",
            "-R",
            "--user",
            "10",
            apk,
        ];
        assert_eq!(args, expected.map(OsStr::new));
        assert!(validate_apk(Path::new("relative.apk")).is_err());
        assert!(validate_apk(&std::env::current_exe()?).is_err());
        Ok(())
    }

    #[test]
    fn check_android_confirmation_and_sanitize_errors() {
        let response = |ok, stdout: &str, stderr: &str| Response {
            ok,
            stdout: stdout.into(),
            stderr: stderr.into(),
        };
        assert!(
            installed(response(
                true,
                "Performing Streamed Install\r\nSuccess\r\n",
                ""
            ))
            .is_ok()
        );
        assert!(installed(response(false, "Success", "")).is_err());
        assert!(installed(response(true, "Performing Streamed Install", "")).is_err());
        let failure = "adb: failed to install a.apk: Failure [INSTALL_FAILED_ALREADY_EXISTS: com.example.confidential]";
        let reason = installed(response(true, "Success", failure))
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            reason.as_deref(),
            Some("Android rejected the APK (INSTALL_FAILED_ALREADY_EXISTS).")
        );
        assert!(started("Starting: Intent { }\nStatus: ok\n").is_ok());
        assert!(started("Starting: Intent { }\nStatus: timeout").is_err());
        assert!(started("Error: unable to resolve Intent").is_err());
    }
}
