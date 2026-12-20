use super::{RATES, command, networks, valid_mode};
use aether_emulator_bridge::{Backend, running};
use std::{
    cell::RefCell,
    io,
    net::Ipv4Addr,
    os::windows::ffi::OsStrExt,
    ptr::{null, null_mut},
    rc::Rc,
};
use windows::{
    Graphics::Capture::GraphicsCaptureItem,
    Win32::System::WinRT::{
        Graphics::Capture::IGraphicsCaptureItemInterop, RO_INIT_SINGLETHREADED, RoInitialize,
        RoUninitialize,
    },
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::{LibraryLoader::GetModuleHandleW, Threading::*},
        UI::{
            Controls::*,
            HiDpi::*,
            Input::KeyboardAndMouse::{EnableWindow, SetFocus},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};
mod editor;
mod games;
mod library;
mod paint;

fn pick(owner: HWND, kind: &str) -> io::Result<Option<std::path::PathBuf>> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    let (title, filter) = match kind {
        "adb" => (
            "Choose a trusted Android SDK or BlueStacks ADB executable",
            "ADB (adb.exe, HD-Adb.exe)\0adb.exe;HD-Adb.exe\0",
        ),
        "apk" => (
            "Choose an APK for this emulator",
            "Android package (*.apk)\0*.apk\0",
        ),
        "cfg" => (
            "Import a BlueStacks control scheme",
            "BlueStacks controls (*.cfg, *.json)\0*.cfg;*.json\0",
        ),
        _ => return Err(err("Unknown file type.")),
    };
    let mut path = vec![0u16; 32768];
    let filter = wide(filter);
    let title = wide(title);
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        lpstrTitle: title.as_ptr(),
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    // SAFETY: The dialog is synchronous and all referenced UTF-16 buffers
    // are live until it returns. nMaxFile is measured in UTF-16 units.
    unsafe {
        if GetOpenFileNameW(&mut dialog) == 0 {
            return if CommDlgExtendedError() == 0 {
                Ok(None)
            } else {
                Err(err("Unable to open the local file dialog."))
            };
        }
    }
    let len = path
        .iter()
        .position(|v| *v == 0)
        .ok_or_else(|| err("Invalid filename."))?;
    let file = std::path::PathBuf::from(std::ffi::OsString::from_wide(&path[..len]));
    if !file.is_absolute()
        || !file.is_file()
        || file.as_os_str().as_encoded_bytes().starts_with(b"\\\\")
    {
        return Err(err("Select a file on a local drive."));
    }
    if kind == "adb"
        && !file.file_name().is_some_and(|v| {
            v.eq_ignore_ascii_case("adb.exe") || v.eq_ignore_ascii_case("HD-Adb.exe")
        })
    {
        return Err(err("Choose adb.exe or HD-Adb.exe."));
    }
    Ok(Some(file))
}

const REFRESH: u32 = 20;
const FIRST: u32 = 30;
const LAST: u32 = 33;
const PREV: u32 = 40;
const NEXT: u32 = 41;
const NETWORK: u32 = 50;
const SIZE: u32 = 51;
const RATE: u32 = 60;
const MAX_RATE: u32 = 63;
const PAIR: u32 = 70;
const APPS: u32 = 71;
const PROFILE_MENU: u32 = 72;
const EDIT: u32 = 73;
const IMPORT: u32 = 74;
const INPUT: u32 = 75;
const WIDTH: i32 = 804;
const HEIGHT: i32 = 684;
const PAGE: usize = 4;
const CONTROLS: [(u32, i32, i32, i32, i32); 19] = [
    (REFRESH, 675, 84, 99, 35),
    (FIRST, 43, 148, 397, 60),
    (31, 43, 215, 397, 60),
    (32, 43, 282, 397, 60),
    (LAST, 43, 349, 397, 60),
    (PREV, 43, 425, 90, 32),
    (NEXT, 350, 425, 90, 32),
    (NETWORK, 491, 185, 262, 48),
    (SIZE, 491, 277, 262, 48),
    (RATE, 491, 375, 61, 43),
    (61, 558, 375, 61, 43),
    (62, 625, 375, 61, 43),
    (MAX_RATE, 692, 375, 61, 43),
    (APPS, 438, 20, 163, 38),
    (PROFILE_MENU, 43, 524, 292, 42),
    (EDIT, 347, 524, 133, 42),
    (IMPORT, 492, 524, 128, 42),
    (INPUT, 632, 524, 129, 42),
    (PAIR, 548, 605, 226, 55),
];
fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}
fn show(hwnd: HWND, body: &str, flags: MESSAGEBOX_STYLE) -> i32 {
    // SAFETY: Both strings remain valid through this synchronous modal call.
    unsafe { MessageBoxW(hwnd, wide(body).as_ptr(), w!("AetherDeck"), flags) }
}
pub fn fatal(body: &str) {
    show(null_mut(), body, MB_ICONERROR);
}
fn ask(hwnd: HWND, message: &str) -> bool {
    show(hwnd, message, MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) == IDYES
}
fn err(value: &str) -> io::Error {
    io::Error::other(value.to_string())
}
fn win_err(value: windows::core::Error) -> io::Error {
    io::Error::other(value.to_string())
}
fn title_safe(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .collect()
}

#[derive(Clone)]
struct Target {
    id: isize,
    pid: u32,
    title: String,
    kind: &'static str,
}
impl Target {
    fn hwnd(&self) -> HWND {
        self.id as HWND
    }
    fn validate(&self) -> io::Result<()> {
        let mut pid = 0;
        // SAFETY: The HWND is borrowed. Win32 validates it and writes only to a live u32.
        unsafe {
            GetWindowThreadProcessId(self.hwnd(), &mut pid);
            if pid != self.pid
                || pid == 0
                || IsWindowVisible(self.hwnd()) == 0
                || IsIconic(self.hwnd()) != 0
            {
                return Err(err(
                    "The selected window is minimized, closed or changed owner. Restore it and refresh.",
                ));
            }
        }
        Ok(())
    }
    fn measure(&self) -> io::Result<(u32, u32)> {
        self.validate()?;
        let factory = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(win_err)?;
        // SAFETY: This uses the validated top-level window on the UI apartment. Reading
        // the WGC item's dimensions never starts a capture session.
        let item: GraphicsCaptureItem =
            unsafe { factory.CreateForWindow(windows::Win32::Foundation::HWND(self.hwnd())) }
                .map_err(win_err)?;
        let size = item.Size().map_err(win_err)?;
        if size.Width <= 0 || size.Height <= 0 {
            return Err(err("Windows could not report a capture size."));
        }
        Ok((size.Width as u32, size.Height as u32))
    }
    fn resize(&self, want: (u32, u32)) -> io::Result<()> {
        let current = self.measure()?;
        let mut rect = RECT::default();
        // SAFETY: The UI runs at physical pixel DPI. Only resize the window selected by the
        // user. This call preserves its position, z order and activation.
        unsafe {
            if IsZoomed(self.hwnd()) != 0 {
                return Err(err("Restore the maximized game window before resizing."));
            }
            if GetWindowRect(self.hwnd(), &mut rect) == 0 {
                return Err(io::Error::last_os_error());
            }
            let w = rect.right - rect.left + want.0 as i32 - current.0 as i32;
            let h = rect.bottom - rect.top + want.1 as i32 - current.1 as i32;
            if !(64..=16384).contains(&w) || !(64..=16384).contains(&h) {
                return Err(err("Unsupported window bounds."));
            }
            let flags = SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER;
            if SetWindowPos(self.hwnd(), null_mut(), 0, 0, w, h, flags) == 0 {
                return Err(io::Error::last_os_error());
            }
            DwmFlush();
            if self.measure().ok() != Some(want) {
                if self.validate().is_ok() {
                    SetWindowPos(
                        self.hwnd(),
                        null_mut(),
                        0,
                        0,
                        rect.right - rect.left,
                        rect.bottom - rect.top,
                        flags,
                    );
                    DwmFlush();
                }
                return Err(err(
                    "The game did not accept these exact dimensions. Check the size in the game, then refresh.",
                ));
            }
        }
        Ok(())
    }
}

unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> i32 {
    // SAFETY: EnumWindows supplies top-level handles synchronously. data points to the
    // caller's unique Vec<Target> and title storage is bounded by its UTF-16 capacity.
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0
            || pid == std::process::id()
            || IsWindowVisible(hwnd) == 0
            || IsIconic(hwnd) != 0
            || GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOOLWINDOW as isize != 0
        {
            return 1;
        }
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast(),
            4,
        );
        if cloaked != 0 {
            return 1;
        }
        let mut title = [0u16; 256];
        let n = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32);
        if n > 0 {
            let text = title_safe(&String::from_utf16_lossy(&title[..n as usize]));
            if !text.trim().is_empty() {
                (*(data as *mut Vec<Target>)).push(Target {
                    id: hwnd as isize,
                    pid,
                    title: text,
                    kind: "Windows",
                });
            }
        }
    }
    1
}
fn targets() -> io::Result<Vec<Target>> {
    let mut list: Vec<Target> = vec![];
    // SAFETY: The callback is synchronous and receives exclusive access to list.
    if unsafe { EnumWindows(Some(collect), (&mut list as *mut Vec<Target>) as isize) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let processes = running()?;
    for item in &mut list {
        item.kind = match processes
            .iter()
            .find(|p| p.pid == item.pid)
            .map(|p| p.backend)
        {
            Some(Backend::Avd) => "Android Virtual Device",
            Some(Backend::BlueStacks) => "BlueStacks",
            Some(Backend::MuMu) => "MuMu",
            Some(Backend::LdPlayer) => "LDPlayer",
            Some(Backend::Wsa) => "WSA",
            Some(Backend::Waydroid) => "Waydroid",
            _ => "Windows",
        };
    }
    list.sort_by_key(|v| v.kind == "Windows");
    Ok(list)
}
struct Terminal(HANDLE);
impl Drop for Terminal {
    fn drop(&mut self) {
        // SAFETY: This handle is owned by the launcher and closed exactly once.
        unsafe {
            CloseHandle(self.0);
        }
    }
}
impl Terminal {
    fn start(args: &str) -> io::Result<Self> {
        let path = std::env::current_exe()?.with_file_name("aether-host-daemon.exe");
        if !path.is_file() {
            return Err(err(
                "Install aether-host-daemon.exe beside this application.",
            ));
        }
        if !path.with_file_name("libopus-0.dll").is_file() {
            return Err(err("Install libopus-0.dll beside the host executable."));
        }
        let app: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut line = wide(args);
        let mut title = wide("AetherDeck pairing and stream");
        let start = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpTitle: title.as_mut_ptr(),
            dwFlags: STARTF_USESHOWWINDOW | STARTF_USECOUNTCHARS,
            wShowWindow: SW_SHOW as u16,
            dwXCountChars: 110,
            dwYCountChars: 96,
            ..Default::default()
        };
        let mut process = PROCESS_INFORMATION::default();
        // SAFETY: Absolute application path and fixed validated arguments. Use a new visible
        // console with its own standard handles. No command shell or inherited GUI handles.
        unsafe {
            if CreateProcessW(
                app.as_ptr(),
                line.as_mut_ptr(),
                null(),
                null(),
                0,
                CREATE_NEW_CONSOLE,
                null(),
                null(),
                &start,
                &mut process,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            CloseHandle(process.hThread);
            Ok(Self(process.hProcess))
        }
    }
    fn exit(&self) -> Option<u32> {
        let mut status = 1;
        // SAFETY: The child handle remains open for both non-blocking queries.
        unsafe {
            if WaitForSingleObject(self.0, 0) == WAIT_TIMEOUT {
                return None;
            }
            GetExitCodeProcess(self.0, &mut status);
        }
        Some(status)
    }
}

#[derive(Clone)]
struct View {
    dpi: i32,
    sources: Vec<Target>,
    selected: Option<usize>,
    size: Option<(u32, u32)>,
    page: usize,
    interfaces: Vec<(Ipv4Addr, String)>,
    lan: usize,
    hz: u32,
    terminal: Option<Rc<Terminal>>,
    status: String,
    package: Option<String>,
    app: Option<library::Selection>,
    guest: bool,
}
impl Default for View {
    fn default() -> Self {
        Self {
            dpi: 96,
            sources: vec![],
            selected: None,
            size: None,
            page: 0,
            interfaces: vec![],
            lan: 0,
            hz: 60,
            terminal: None,
            status: String::new(),
            package: None,
            app: None,
            guest: false,
        }
    }
}
impl View {
    fn target(&self) -> Option<&Target> {
        self.sources.get(self.selected?)
    }
    fn ip(&self) -> Option<Ipv4Addr> {
        self.interfaces.get(self.lan).map(|x| x.0)
    }
    fn source_index(&self, id: u32) -> usize {
        self.page * PAGE + (id - FIRST) as usize
    }
    fn page_count(&self) -> usize {
        self.sources.len().div_ceil(PAGE).max(1)
    }
    fn choose(&mut self, index: usize) {
        self.selected = Some(index);
        self.size = self.target().and_then(|t| t.measure().ok());
        self.status.clear()
    }
    fn refresh(&mut self) -> io::Result<()> {
        let old = self.target().map(|t| (t.id, t.pid));
        let ip = self.ip();
        let sources = targets()?;
        let interfaces = networks()?;
        self.interfaces = interfaces;
        self.lan = self
            .interfaces
            .iter()
            .position(|v| Some(v.0) == ip)
            .unwrap_or(0);
        self.sources = sources;
        self.selected = None;
        self.size = None;
        self.page = 0;
        self.status.clear();
        if let Some(i) = self.sources.iter().position(|t| Some((t.id, t.pid)) == old) {
            self.choose(i);
            self.page = i / PAGE
        }
        Ok(())
    }
    fn eligible(&self) -> bool {
        self.ip().is_some()
            && self.target().is_some()
            && self.size.is_some_and(|(w, h)| valid_mode(w, h, self.hz))
    }
    fn hint(&self) -> &str {
        if self.terminal.is_some() {
            if self.status.starts_with("Saved revision") {
                &self.status
            } else {
                "Use Ctrl+C in the terminal to stop."
            }
        } else if self.ip().is_none() {
            "Connect to a private IPv4 network, then refresh."
        } else if self.selected.is_none() {
            "Choose the window to share."
        } else if self.size.is_none() {
            "Windows could not measure this window."
        } else if !self.eligible() {
            "Choose even dimensions between 2 and 8192 pixels."
        } else if !self.status.is_empty() {
            &self.status
        } else {
            "Confirm video, app audio and touch in the terminal."
        }
    }
    fn caption(&self, id: u32) -> String {
        match id {
            APPS => "Android apps".into(),
            PROFILE_MENU => self
                .package
                .clone()
                .unwrap_or_else(|| "Phone controls only".into()),
            EDIT => "Edit controls".into(),
            IMPORT => "Import CFG".into(),
            INPUT => if self.guest {
                "Guest touch"
            } else {
                "PC touch"
            }
            .into(),
            REFRESH => "Refresh".into(),
            FIRST..=LAST => self
                .sources
                .get(self.source_index(id))
                .map(|t| format!("{}  ·  {}  ·  PID {}", t.title, t.kind, t.pid))
                .unwrap_or_default(),
            PREV => "Previous".into(),
            NEXT => "Next".into(),
            NETWORK => self
                .ip()
                .map_or_else(|| "No private IPv4".into(), |ip| ip.to_string()),
            SIZE => self
                .size
                .map_or_else(|| "Select a window".into(), |(w, h)| format!("{w} × {h}")),
            RATE..=MAX_RATE => RATES[(id - RATE) as usize].to_string(),
            PAIR if self.terminal.is_some() => "Terminal open".into(),
            PAIR => "Pair handheld".into(),
            _ => String::new(),
        }
    }
    fn enabled(&self, id: u32) -> bool {
        if self.terminal.is_some() {
            return matches!(id, EDIT | IMPORT) && self.package.is_some();
        }
        match id {
            INPUT => self.app.is_some(),
            IMPORT => self.package.is_some(),
            PAIR => self.eligible(),
            PREV => self.page > 0,
            NEXT => self.page + 1 < self.page_count(),
            NETWORK => self.ip().is_some(),
            SIZE => self.target().is_some(),
            FIRST..=LAST => self.source_index(id) < self.sources.len(),
            _ => true,
        }
    }
}
thread_local! { static UI:RefCell<View>=RefCell::new(View::default());}
fn read() -> View {
    UI.with(|state| state.borrow().clone())
}
fn px(dpi: i32, n: i32) -> i32 {
    (dpi * n + 48) / 96
}
fn update(hwnd: HWND, state: View) {
    UI.with(|ui| *ui.borrow_mut() = state.clone());
    // SAFETY: Only controls owned by the live UI window are modified. UI storage is
    // released before entering any synchronous Win32 calls which might re-enter us.
    unsafe {
        for (id, _, _, _, _) in CONTROLS {
            let button = GetDlgItem(hwnd, id as i32);
            if button.is_null() {
                continue;
            }
            let caption = state.caption(id);
            SetWindowTextW(button, wide(&caption).as_ptr());
            ShowWindow(
                button,
                if caption.is_empty() {
                    SW_HIDE
                } else {
                    SW_SHOWNA
                },
            );
            EnableWindow(button, state.enabled(id).into());
            InvalidateRect(button, null(), 0);
        }
        InvalidateRect(hwnd, null(), 0);
    }
}

fn choices(hwnd: HWND, id: u32, labels: &[String], checked: Option<usize>) -> Option<usize> {
    // SAFETY: Popup menu labels are copied on append. TrackPopupMenu finishes before
    // destruction. Only one of the supplied numeric commands is accepted.
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        let mut anchor = RECT::default();
        if GetWindowRect(GetDlgItem(hwnd, id as i32), &mut anchor) == 0 {
            DestroyMenu(menu);
            return None;
        }
        for (i, s) in labels.iter().enumerate() {
            let label = title_safe(s).replace('&', "&&");
            let flags = if checked == Some(i) {
                MF_CHECKED
            } else {
                MF_STRING
            };
            AppendMenuW(menu, flags, i + 1, wide(&label).as_ptr());
        }
        let result = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_LEFTALIGN,
            anchor.left,
            anchor.bottom,
            0,
            hwnd,
            null(),
        );
        DestroyMenu(menu);
        usize::try_from(result)
            .ok()?
            .checked_sub(1)
            .filter(|&i| i < labels.len())
    }
}

fn click(hwnd: HWND, id: u32, state: &mut View) -> io::Result<()> {
    if !state.enabled(id) {
        return Ok(());
    }
    match id {
        APPS..=INPUT => games::action(hwnd, id, state)?,
        REFRESH => state.refresh()?,
        FIRST..=LAST => state.choose(state.source_index(id)),
        PREV => state.page -= 1,
        NEXT => state.page += 1,
        RATE..=MAX_RATE => state.hz = RATES[(id - RATE) as usize],
        NETWORK => {
            let labels: Vec<_> = state
                .interfaces
                .iter()
                .map(|(ip, name)| format!("{ip}    {name}"))
                .collect();
            if let Some(i) = choices(hwnd, id, &labels, Some(state.lan)) {
                state.lan = i
            }
        }
        SIZE => {
            let source = state.target().ok_or_else(|| err("Select a window."))?;
            let measured = source.measure()?;
            let mut presets = vec![measured];
            presets.extend(
                [
                    (1280, 720),
                    (1600, 720),
                    (1920, 1080),
                    (2400, 1080),
                    (2560, 1440),
                ]
                .into_iter()
                .filter(|v| *v != measured),
            );
            let labels: Vec<_> = presets
                .iter()
                .enumerate()
                .map(|(i, (w, h))| {
                    if i == 0 {
                        format!("{w} × {h}    Current window")
                    } else {
                        format!("Resize to {w} × {h}")
                    }
                })
                .collect();
            if let Some(i) = choices(hwnd, id, &labels, Some(0))
                && i != 0
            {
                let size = presets[i];
                if ask(
                    hwnd,
                    &format!(
                        "Resize “{}” to {} × {} pixels?\n\nThis changes the selected window on the PC. It stays at the new size until you resize it again.",
                        source.title, size.0, size.1
                    ),
                ) {
                    source.resize(size)?;
                }
            }
            state.size = source.measure().ok();
        }
        PAIR => {
            let t = state.target().ok_or_else(|| err("Select a window."))?;
            let ip = state.ip().ok_or_else(|| err("Select a private network."))?;
            let size = t.measure()?;
            if Some(size) != state.size {
                return Err(err(
                    "The window dimensions changed. Refresh and check its new size.",
                ));
            }
            let mut args = command(ip, t.id, t.pid, size, state.hz)?;
            let controls = games::prepare(state, &mut args)?;
            let prompt = format!(
                "Open pairing for “{}”?\n\n{}  ·  PID {}  ·  {} × {}  ·  {} Hz\nHost address  {}\n\n{controls}\n\nThe phone will receive video and process audio and can send touch input. Compare both codes in the new terminal. After approval, bring the game to the foreground within 15 seconds.\n\nPress Ctrl+C in the terminal to stop.",
                t.title, t.kind, t.pid, size.0, size.1, state.hz, ip
            );
            if !ask(hwnd, &prompt) {
                return Ok(());
            }
            if t.measure()? != size
                || !networks()?.iter().any(|v| v.0 == ip)
                || !targets()?
                    .iter()
                    .any(|v| v.id == t.id && v.pid == t.pid && v.title == t.title)
            {
                return Err(err(
                    "The source or network changed. Refresh and select again.",
                ));
            }
            state.terminal = Some(Rc::new(Terminal::start(&args)?));
            state.status.clear();
            // SAFETY: This timer belongs to our top-level window and has no raw callback.
            unsafe {
                SetTimer(hwnd, 1, 500, None);
            }
        }
        _ => {}
    }
    Ok(())
}

unsafe extern "system" fn dispatch(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: Windows supplies the documented message-specific pointers for the
    // duration of this call. No message parameters are stored or held across threads.
    unsafe {
        match msg {
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                if !dc.is_null() {
                    paint::background(dc, &read())
                }
                EndPaint(hwnd, &ps);
                0
            }
            WM_DRAWITEM if lp != 0 => {
                let item = &*(lp as *const DRAWITEMSTRUCT);
                if item.CtlType == ODT_BUTTON && CONTROLS.iter().any(|v| v.0 == item.CtlID) {
                    paint::button(item, &read());
                    1
                } else {
                    DefWindowProcW(hwnd, msg, wp, lp)
                }
            }
            WM_COMMAND if lp != 0 && (wp >> 16) == BN_CLICKED as usize => {
                let id = (wp & 0xffff) as u32;
                if !CONTROLS.iter().any(|c| c.0 == id) || GetDlgItem(hwnd, id as i32) != lp as HWND
                {
                    return 0;
                }
                let mut state = read();
                if let Err(e) = click(hwnd, id, &mut state) {
                    show(hwnd, &e.to_string(), MB_ICONWARNING);
                    if state.terminal.is_none() {
                        let _ = state.refresh();
                    }
                }
                // A nested dialog may have dispatched the terminal exit timer.
                if matches!(id, EDIT | IMPORT) && state.terminal.is_some() {
                    state.terminal = read().terminal;
                }
                update(hwnd, state);
                0
            }
            WM_TIMER if wp == 1 => {
                let mut state = read();
                if let Some(status) = state.terminal.as_ref().and_then(|t| t.exit()) {
                    KillTimer(hwnd, 1);
                    state.terminal = None;
                    let _ = state.refresh();
                    state.status = if status == 0 {
                        "Terminal closed. Ready to pair again.".into()
                    } else {
                        format!("Host exited with code {status}. Check the device and window.")
                    };
                    update(hwnd, state);
                }
                0
            }
            WM_CLOSE => {
                if read().terminal.is_none()
                    || ask(
                        hwnd,
                        "Close this launcher and leave the host terminal running?\n\nUse Ctrl+C in the host terminal to end the session.",
                    )
                {
                    DestroyWindow(hwnd);
                }
                0
            }
            WM_DESTROY => {
                KillTimer(hwnd, 1);
                UI.with(|state| *state.borrow_mut() = View::default());
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

pub fn run() -> io::Result<()> {
    // SAFETY: This GUI thread owns and balances its own WinRT apartment.
    unsafe { RoInitialize(RO_INIT_SINGLETHREADED).map_err(win_err)? }
    let result = window();
    // SAFETY: The message loop is finished and all temporary capture items are released.
    unsafe { RoUninitialize() }
    result
}

fn window() -> io::Result<()> {
    // SAFETY: Register and dispatch a native GUI class on one thread. String inputs
    // are NUL-terminated, rects and MSG storage remain local, and all HWNDs are owned by
    // this thread. Control IDs are numeric child identifiers, not menu handles.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE);
        let dpi = GetDpiForSystem().clamp(96, 480);
        let mut work = RECT::default();
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut work as *mut RECT).cast(), 0) == 0 {
            return Err(io::Error::last_os_error());
        }
        let d = (dpi as i32)
            .min((work.bottom - work.top - 64) * 96 / HEIGHT)
            .min((work.right - work.left - 32) * 96 / WIDTH)
            .max(48);
        let p = |v| px(d, v);
        let instance = GetModuleHandleW(null());
        let class = w!("AetherDeckNativeHostV1");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(dispatch),
            hInstance: instance,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: LoadIconW(null_mut(), IDI_APPLICATION),
            lpszClassName: class,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(io::Error::last_os_error());
        }
        let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: p(WIDTH),
            bottom: p(HEIGHT),
        };
        if AdjustWindowRectExForDpi(&mut rect, style, 0, 0, dpi) == 0 {
            return Err(io::Error::last_os_error());
        }
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        let hwnd = CreateWindowExW(
            0,
            class,
            w!("AetherDeck  ·  Windows host"),
            style,
            (work.left + work.right - w) / 2,
            (work.top + work.bottom - h) / 2,
            w,
            h,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error());
        }
        for (attribute, value) in [
            (DWMWA_USE_IMMERSIVE_DARK_MODE, 1u32),
            (DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND as u32),
            (DWMWA_CAPTION_COLOR, 0x14120c),
            (DWMWA_BORDER_COLOR, 0x342d26),
        ] {
            DwmSetWindowAttribute(hwnd, attribute as u32, (&value as *const u32).cast(), 4);
        }
        for (id, x, y, bw, bh) in CONTROLS {
            let button = CreateWindowExW(
                0,
                w!("BUTTON"),
                w!(""),
                WS_CHILD | WS_TABSTOP | BS_OWNERDRAW as u32,
                p(x),
                p(y),
                p(bw),
                p(bh),
                hwnd,
                id as HMENU,
                instance,
                null(),
            );
            if button.is_null() {
                return Err(io::Error::last_os_error());
            }
        }
        let mut state = View {
            dpi: d,
            ..Default::default()
        };
        if let Err(e) = state.refresh() {
            show(hwnd, &e.to_string(), MB_ICONWARNING);
        }
        update(hwnd, state);
        ShowWindow(hwnd, SW_SHOW);
        SetFocus(GetDlgItem(hwnd, REFRESH as i32));
        let mut msg = MSG::default();
        loop {
            let result = GetMessageW(&mut msg, null_mut(), 0, 0);
            if result < 0 {
                return Err(io::Error::last_os_error());
            }
            if result == 0 {
                break;
            }
            if IsDialogMessageW(hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        Ok(())
    }
}
