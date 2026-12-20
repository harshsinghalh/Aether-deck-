//! Local emulator chooser. All ADB jobs run off the UI thread. Only this modal's
//! message loop owns the lists and the selected serial, including during refresh.
use super::*;
use aether_emulator_bridge as bridge;
use std::{path::PathBuf, sync::mpsc};

#[derive(Clone)]
pub(super) struct Selection {
    pub adb: PathBuf,
    pub serial: String,
    pub package: String,
}

const W: i32 = 722;
const H: i32 = 562;
const ACTION: u32 = WM_APP + 116;
const PLAYER: u32 = 101;
const ADB: u32 = 102;
const DEVICE: u32 = 103;
const SCAN: u32 = 104;
const SEARCH: u32 = 105;
const LIST: u32 = 106;
const START: u32 = 107;
const CURRENT: u32 = 108;
const STORE: u32 = 109;
const INSTALL: u32 = 110;
const BACK: u32 = 111;
const STATUS: u32 = 112;
const PATH: u32 = 113;
const PORT: u32 = 114;
const CONNECT: u32 = 115;
const BUTTONS: [(u32, i32, i32, i32, i32, &str); 10] = [
    (PLAYER, 526, 25, 170, 38, "Open BlueStacks"),
    (ADB, 42, 101, 136, 36, "Choose ADB…"),
    (DEVICE, 195, 101, 357, 36, "Choose emulator"),
    (SCAN, 568, 101, 110, 36, "Refresh"),
    (CONNECT, 568, 144, 110, 29, "Connect"),
    (START, 478, 236, 199, 43, "Launch and select"),
    (CURRENT, 478, 289, 199, 39, "Use running app"),
    (STORE, 478, 386, 199, 37, "Open Play Store"),
    (INSTALL, 478, 432, 199, 37, "Install APK…"),
    (BACK, 583, 505, 112, 36, "Cancel"),
];

fn child(hwnd: HWND, id: u32) -> HWND {
    // SAFETY: A failed lookup yields a null handle, never a borrowed Rust pointer.
    unsafe { GetDlgItem(hwnd, id as i32) }
}
fn label(hwnd: HWND, id: u32, value: &str) {
    // SAFETY: The control copies the NUL-terminated label synchronously.
    unsafe {
        SetWindowTextW(child(hwnd, id), wide(value).as_ptr());
    }
}
fn text_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: UTF-16 output capacity includes the terminator.
    let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}
fn enable(hwnd: HWND, id: u32, value: bool) {
    // SAFETY: All child handles belong to the modal on this GUI thread.
    unsafe {
        EnableWindow(child(hwnd, id), value.into());
    }
}

enum ResultView {
    Devices(Vec<bridge::Device>),
    Apps(Vec<String>),
    Selected(String),
    Installed,
    Store,
}

#[derive(Default)]
struct Library {
    adb: Option<PathBuf>,
    serial: String,
    devices: Vec<String>,
    apps: Vec<String>,
    visible: Vec<usize>,
    pending: Option<mpsc::Receiver<io::Result<ResultView>>>,
}
impl Library {
    fn target(&self) -> io::Result<(PathBuf, String)> {
        let adb = self
            .adb
            .clone()
            .ok_or_else(|| err("Choose your ADB executable first."))?;
        if !self.devices.contains(&self.serial) {
            return Err(err("Choose an authorized local emulator."));
        }
        Ok((adb, self.serial.clone()))
    }
    fn selected(&self, hwnd: HWND) -> Option<&String> {
        // SAFETY: The listbox returns a numeric index. LB_ERR cannot convert.
        let row = unsafe { SendMessageW(child(hwnd, LIST), LB_GETCURSEL, 0, 0) };
        self.apps
            .get(*self.visible.get(usize::try_from(row).ok()?)?)
    }
    fn update(&self, hwnd: HWND) {
        let idle = self.pending.is_none();
        let on = idle && self.devices.contains(&self.serial);
        for id in [PLAYER, ADB] {
            enable(hwnd, id, idle);
        }
        enable(hwnd, DEVICE, idle && !self.devices.is_empty());
        for id in [SCAN, PORT, CONNECT] {
            enable(hwnd, id, idle && self.adb.is_some());
        }
        for id in [CURRENT, STORE, INSTALL, SEARCH, LIST] {
            enable(hwnd, id, on);
        }
        enable(hwnd, START, on && self.selected(hwnd).is_some());
        label(hwnd, BACK, if idle { "Cancel" } else { "Close" });
        label(
            hwnd,
            DEVICE,
            if self.serial.is_empty() {
                "Choose emulator"
            } else {
                &self.serial
            },
        );
    }
    fn filter(&mut self, hwnd: HWND) {
        let filter = text_of(child(hwnd, SEARCH)).to_ascii_lowercase();
        let list = child(hwnd, LIST);
        self.visible.clear();
        // SAFETY: All messages are synchronous. The listbox owns copies of its strings.
        unsafe {
            SendMessageW(list, WM_SETREDRAW, 0, 0);
            SendMessageW(list, LB_RESETCONTENT, 0, 0);
            for (i, name) in self.apps.iter().enumerate() {
                if !name.to_ascii_lowercase().contains(&filter) {
                    continue;
                }
                let row = SendMessageW(list, LB_ADDSTRING, 0, wide(name).as_ptr() as isize);
                if row < 0 {
                    break;
                }
                self.visible.push(i);
            }
            SendMessageW(list, WM_SETREDRAW, 1, 0);
            InvalidateRect(list, null(), 1);
        }
        if self.pending.is_none() && !self.serial.is_empty() {
            let msg = if self.apps.is_empty() {
                "No third-party packages listed. Open the store or install an APK.".into()
            } else if self.visible.is_empty() {
                "No matching package. Try a shorter search.".into()
            } else {
                format!(
                    "{} of {} apps. Select the game's Android package.",
                    self.visible.len(),
                    self.apps.len()
                )
            };
            label(hwnd, STATUS, &msg);
        }
    }
    fn job(
        &mut self,
        hwnd: HWND,
        hint: &str,
        run: impl FnOnce() -> io::Result<ResultView> + Send + 'static,
    ) -> io::Result<()> {
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("Emulator library".into())
            .spawn(move || {
                let _ = tx.send(run());
            })?;
        self.pending = Some(rx);
        label(hwnd, STATUS, hint);
        Ok(())
    }
    fn scan(&mut self, hwnd: HWND) -> io::Result<()> {
        let path = self
            .adb
            .clone()
            .ok_or_else(|| err("Choose your ADB executable first."))?;
        self.devices.clear();
        self.apps.clear();
        self.filter(hwnd);
        label(hwnd, PATH, &title_safe(&path.to_string_lossy()));
        self.job(
            hwnd,
            "Looking for authorized local emulators…",
            move || bridge::adb_devices(&path).map(ResultView::Devices),
        )
    }
    fn read_apps(&mut self, hwnd: HWND, hint: &str) -> io::Result<()> {
        let (adb, serial) = self.target()?;
        self.apps.clear();
        self.filter(hwnd);
        self.job(hwnd, hint, move || {
            bridge::packages(&adb, &serial).map(ResultView::Apps)
        })
    }
    fn poll(&mut self, hwnd: HWND) -> io::Result<Option<Selection>> {
        let Some(receiver) = &self.pending else {
            return Ok(None);
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err(err("The emulator worker stopped.")),
        };
        self.pending = None;
        match result? {
            ResultView::Devices(rows) => {
                self.devices = rows.into_iter().map(|d| d.serial).collect();
                if !self.devices.contains(&self.serial) {
                    self.serial.clear();
                }
                if self.devices.is_empty() {
                    label(
                        hwnd,
                        STATUS,
                        "No emulator found. Connect it to local ADB, then refresh.",
                    );
                } else if !self.serial.is_empty() {
                    self.read_apps(hwnd, "Refreshing installed apps…")?;
                } else {
                    label(
                        hwnd,
                        STATUS,
                        "Choose an emulator by its authorized ADB serial.",
                    );
                    enable(hwnd, DEVICE, true);
                    // SAFETY: The control belongs to the current input queue.
                    unsafe {
                        SetFocus(child(hwnd, DEVICE));
                    }
                }
            }
            ResultView::Apps(apps) => {
                self.apps = apps;
                self.filter(hwnd);
            }
            ResultView::Selected(package) => {
                let (adb, serial) = self.target()?;
                return Ok(Some(Selection {
                    adb,
                    serial,
                    package,
                }));
            }
            ResultView::Store => label(
                hwnd,
                STATUS,
                "Finish in the emulator’s Play Store, then refresh here.",
            ),
            ResultView::Installed => {
                label(hwnd, SEARCH, "");
                self.read_apps(hwnd, "APK installed. Refreshing installed apps…")?;
            }
        }
        Ok(None)
    }
    fn act(&mut self, hwnd: HWND, id: u32) -> io::Result<()> {
        if self.pending.is_some() {
            return Ok(());
        }
        match id {
            PLAYER => {
                let exe = bridge::bluestacks().ok_or_else(|| err("BlueStacks was not found in its standard install folders. Start your emulator manually, then connect it to local ADB."))?;
                if ask(
                    hwnd,
                    &format!(
                        "Start BlueStacks from this file?\n\n{}",
                        title_safe(&exe.to_string_lossy())
                    ),
                ) {
                    let _child = bridge::launch(&exe, &[])?;
                    label(
                        hwnd,
                        STATUS,
                        "After the emulator connects to local ADB, choose ADB or refresh.",
                    );
                }
            }
            ADB => {
                if let Some(exe) = pick(hwnd, "adb")? {
                    let path = exe.to_string_lossy();
                    if title_safe(&path) != path {
                        return Err(err(
                            "Select an ADB path without hidden direction or control characters.",
                        ));
                    }
                    if ask(
                        hwnd,
                        &format!(
                            "Use this copy of ADB?\n\n{path}\n\nContinue only if you trust this executable."
                        ),
                    ) {
                        self.serial.clear();
                        self.adb = Some(exe);
                        self.scan(hwnd)?;
                    }
                }
            }
            SCAN => self.scan(hwnd)?,
            CONNECT => {
                let adb = self.adb.clone().ok_or_else(|| err("Choose ADB first."))?;
                let port = text_of(child(hwnd, PORT))
                    .trim()
                    .parse::<u16>()
                    .map_err(|_| {
                        err("Enter the local port shown in your emulator’s ADB settings.")
                    })?;
                if port < 1024 || port == 5037 {
                    return Err(err(
                        "Enter the emulator’s ADB port, not the ADB server port.",
                    ));
                }
                if ask(
                    hwnd,
                    &format!(
                        "Connect to the emulator at 127.0.0.1:{port}?\n\nVerify the port in the emulator settings first. Only authorize your own local emulator."
                    ),
                ) {
                    self.serial.clear();
                    self.devices.clear();
                    self.apps.clear();
                    self.filter(hwnd);
                    self.job(hwnd, "Connecting to the selected ADB port…", move || {
                        bridge::connect_local(&adb, port).map(ResultView::Devices)
                    })?;
                }
            }
            DEVICE => {
                let index = self.devices.iter().position(|v| v == &self.serial);
                if let Some(i) = choices(hwnd, DEVICE, &self.devices, index) {
                    self.serial.clone_from(&self.devices[i]);
                    label(hwnd, SEARCH, "");
                    self.read_apps(hwnd, "Reading installed apps…")?;
                }
            }
            SEARCH => self.filter(hwnd),
            LIST => {
                if let Some(package) = self.selected(hwnd) {
                    label(hwnd, STATUS, package);
                }
            }
            START | STORE | CURRENT | INSTALL => {
                let (adb, serial) = self.target()?;
                match id {
                    START => {
                        let Some(name) = self.selected(hwnd).cloned() else {
                            return Ok(());
                        };
                        self.job(hwnd, "Launching the selected app…", move || {
                            bridge::launch_package(&adb, &serial, &name)?;
                            Ok(ResultView::Selected(name))
                        })?;
                    }
                    CURRENT => self.job(hwnd, "Reading the foreground package…", move || {
                        bridge::foreground_package(&adb, &serial).map(ResultView::Selected)
                    })?,
                    STORE => self.job(
                        hwnd,
                        "Opening the Play Store in the emulator…",
                        move || {
                            bridge::play_store(&adb, &serial, None)?;
                            Ok(ResultView::Store)
                        },
                    )?,
                    INSTALL => {
                        if let Some(apk) = pick(hwnd, "apk")? {
                            let path = apk.to_string_lossy();
                            if title_safe(&path) != path {
                                return Err(err(
                                    "Rename the APK to remove hidden direction or control characters.",
                                ));
                            }
                            if ask(
                                hwnd,
                                &format!(
                                    "Install this APK on {serial}?\n\n{path}\n\nOnly install Android apps from a source you trust. This action can change the emulator. Existing packages will be preserved."
                                ),
                            ) {
                                self.job(
                                    hwnd,
                                    "Installing the APK in the selected emulator…",
                                    move || {
                                        bridge::install_apk(&adb, &serial, &apk)?;
                                        Ok(ResultView::Installed)
                                    },
                                )?;
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        Ok(())
    }
}

const INK: u32 = 0xe6e5e5;
const MINT: u32 = 0x70d4ae;
const BASE: u32 = 0x0c1214;
const PANEL: u32 = 0x121a1e;
const RULE: u32 = 0x2c393e;
const MUTED: u32 = 0xa6b6bc;

fn background(dc: HDC, dpi: i32) {
    paint::buffered(dc, dpi, W, H, BASE, |c| {
        let panel = [RULE, PANEL, PANEL];
        c.text((25, 18, 480, 38), "Android library", (25, 640, INK), false);
        c.text(
            (26, 52, 490, 22),
            "Choose an app to load its controls on the paired handheld.",
            (14, 400, MUTED),
            false,
        );
        c.surface((25, 86, 671, 94), 15, panel);
        c.surface((25, 194, 418, 292), 15, panel);
        c.surface((460, 194, 236, 292), 15, panel);
        c.text((42, 204, 378, 23), "Installed apps", (15, 600, INK), false);
        c.text((478, 204, 198, 23), "Game controls", (15, 600, MINT), false);
        c.line(&[(478, 345), (677, 345)], 1, RULE);
        c.text(
            (478, 354, 198, 23),
            "Add to emulator",
            (15, 600, INK),
            false,
        );
    });
}

unsafe extern "system" fn handler(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: The modal owns the HWND on this thread. GWLP_USERDATA stores only its
    // scale. Win32 supplies live paint structures for the duration of each callback.
    unsafe {
        let dpi = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as i32).clamp(48, 480);
        match msg {
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                if !dc.is_null() {
                    background(dc, dpi);
                }
                EndPaint(hwnd, &ps);
                0
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLORLISTBOX | WM_CTLCOLOREDIT => {
                let dc = wp as HDC;
                let id = GetDlgCtrlID(lp as HWND) as u32;
                let (bg, fg) = match id {
                    STATUS => (BASE, MUTED),
                    PATH => (PANEL, MUTED),
                    _ => (0x0a1114, INK),
                };
                SetTextColor(dc, fg.swap_bytes() >> 8);
                SetBkColor(dc, bg.swap_bytes() >> 8);
                SetDCBrushColor(dc, bg.swap_bytes() >> 8);
                GetStockObject(DC_BRUSH) as LRESULT
            }
            WM_DRAWITEM if lp != 0 => {
                let item = &*(lp as *const DRAWITEMSTRUCT);
                if let Some(&(id, _, _, w, h, _)) = BUTTONS.iter().find(|b| b.0 == item.CtlID) {
                    let disabled = item.itemState & ODS_DISABLED != 0;
                    let mut palette = if disabled {
                        [RULE, 0x1c262a, 0x172023]
                    } else if item.itemState & ODS_SELECTED != 0 {
                        [0x5687ad, 0x193c54, 0x142d3f]
                    } else if id == START {
                        [0x62bafa, 0x197cde, 0x1053ad]
                    } else {
                        [0x4b5a61, 0x263135, 0x192125]
                    };
                    if item.itemState & ODS_FOCUS != 0 {
                        palette[0] = 0x68baff;
                    }
                    let text = text_of(item.hwndItem);
                    paint::buffered(
                        item.hDC,
                        dpi,
                        w,
                        h,
                        if id == BACK || id == PLAYER {
                            BASE
                        } else {
                            PANEL
                        },
                        |c| {
                            c.surface((0, 0, w, h), 9, palette);
                            c.text(
                                (6, 0, w - 12, h),
                                &text,
                                (14, 600, if disabled { 0x8d9da6 } else { INK }),
                                true,
                            );
                        },
                    );
                    return 1;
                }
                0
            }
            WM_CLOSE => {
                PostMessageW(hwnd, ACTION, BACK as usize, 0);
                0
            }
            WM_COMMAND => {
                let id = (wp & 0xffff) as u32;
                let code = (wp >> 16) as u32;
                if id == IDCANCEL as u32 {
                    PostMessageW(hwnd, ACTION, BACK as usize, 0);
                } else if lp != 0 && child(hwnd, id) == lp as HWND {
                    if id == LIST && code == LBN_DBLCLK {
                        PostMessageW(hwnd, ACTION, START as usize, 0);
                    } else if (id == LIST && code == LBN_SELCHANGE)
                        || (id == SEARCH && code == EN_CHANGE)
                        || (code == BN_CLICKED && BUTTONS.iter().any(|v| v.0 == id))
                    {
                        PostMessageW(hwnd, ACTION, id as usize, 0);
                    }
                }
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn populate(hwnd: HWND, dpi: i32, font: HFONT) -> io::Result<()> {
    let p = |n| px(dpi, n);
    // SAFETY: The standard controls are children of our live modal. Each label
    // is copied before return and the modal retains the shared font until teardown.
    unsafe {
        let make =
            |class, id: u32, name: &str, b: (i32, i32, i32, i32), style: u32| -> io::Result<HWND> {
                let control = CreateWindowExW(
                    0,
                    class,
                    wide(name).as_ptr(),
                    WS_CHILD | WS_VISIBLE | style,
                    p(b.0),
                    p(b.1),
                    p(b.2),
                    p(b.3),
                    hwnd,
                    id as HMENU,
                    GetModuleHandleW(null()),
                    null(),
                );
                if control.is_null() {
                    return Err(io::Error::last_os_error());
                }
                SendMessageW(control, WM_SETFONT, font as usize, 0);
                Ok(control)
            };
        for (id, x, y, w, h, name) in BUTTONS {
            if id == CONNECT {
                let port = make(
                    w!("EDIT"),
                    PORT,
                    "",
                    (453, 145, 99, 26),
                    WS_TABSTOP | WS_BORDER | ES_NUMBER as u32,
                )?;
                SendMessageW(port, EM_SETLIMITTEXT, 5, 0);
                SendMessageW(port, EM_SETCUEBANNER, 1, w!("ADB port") as isize);
            }
            if id == START {
                let search = make(
                    w!("EDIT"),
                    SEARCH,
                    "",
                    (42, 236, 383, 30),
                    WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL as u32,
                )?;
                SendMessageW(search, EM_SETLIMITTEXT, 128, 0);
                SendMessageW(
                    search,
                    EM_SETCUEBANNER,
                    1,
                    w!("Find an Android package") as isize,
                );
                make(
                    w!("LISTBOX"),
                    LIST,
                    "",
                    (42, 276, 383, 193),
                    WS_TABSTOP
                        | WS_VSCROLL
                        | WS_BORDER
                        | (LBS_NOINTEGRALHEIGHT | LBS_NOTIFY) as u32,
                )?;
            }
            make(
                w!("BUTTON"),
                id,
                name,
                (x, y, w, h),
                WS_TABSTOP | BS_OWNERDRAW as u32,
            )?;
        }
        // SS_NOPREFIX and SS_PATHELLIPSIS preserve ampersands and the file name.
        make(
            w!("STATIC"),
            PATH,
            "Choose trusted adb.exe or BlueStacks HD-Adb.exe.",
            (42, 146, 395, 24),
            0x80 | 0x8000,
        )?;
        make(
            w!("STATIC"),
            STATUS,
            "Use an authorized emulator or enter its local ADB port.",
            (26, 503, 538, 47),
            0x80,
        )?;
        Ok(())
    }
}

fn pump(hwnd: HWND, previous: Option<&Selection>) -> io::Result<Option<Selection>> {
    let mut ui = Library::default();
    if let Some(old) = previous {
        ui.adb = Some(old.adb.clone());
        ui.serial.clone_from(&old.serial);
        ui.scan(hwnd)?;
    }
    ui.update(hwnd);
    // SAFETY: This modal and its controls belong to our GUI thread. We keep timer
    // messages local. No worker receives an HWND or retains a reference to this UI.
    unsafe {
        if SetTimer(hwnd, 1, 100, None) == 0 {
            return Err(io::Error::last_os_error());
        }
        ShowWindow(hwnd, SW_SHOW);
        if previous.is_none() {
            SetFocus(child(hwnd, ADB));
        }
        let mut message = MSG::default();
        loop {
            let got = GetMessageW(&mut message, null_mut(), 0, 0);
            if got < 0 {
                return Err(io::Error::last_os_error());
            }
            if got == 0 {
                PostQuitMessage(message.wParam as i32);
                return Ok(None);
            }
            let event = if message.hwnd == hwnd && message.message == ACTION {
                let id = message.wParam as u32;
                if id == BACK {
                    if ui.pending.is_some()
                        && !ask(
                            hwnd,
                            "Close the library while ADB is working?\n\nAn action already sent to the emulator may still finish.",
                        )
                    {
                        continue;
                    }
                    return Ok(None);
                }
                ui.act(hwnd, id).map(|()| None)
            } else if message.hwnd == hwnd && message.message == WM_TIMER && message.wParam == 1 {
                if ui.pending.is_none() {
                    continue;
                }
                let result = ui.poll(hwnd);
                if matches!(result, Ok(None)) && ui.pending.is_some() {
                    continue;
                }
                result
            } else {
                if IsDialogMessageW(hwnd, &message) == 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
                continue;
            };
            match event {
                Ok(Some(chosen)) => return Ok(Some(chosen)),
                Err(error) => {
                    label(hwnd, STATUS, "Check the emulator and try again.");
                    show(hwnd, &error.to_string(), MB_ICONWARNING);
                }
                Ok(None) => {}
            }
            ui.update(hwnd);
        }
    }
}

pub(super) fn open(owner: HWND, previous: Option<&Selection>) -> io::Result<Option<Selection>> {
    // SAFETY: One GUI thread owns the modal and its children. Win32 copies all
    // class arguments. The owner is re-enabled and the owned font is released on
    // every exit after child destruction, including failures during initialization.
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = w!("AetherDeckAppLibraryV1");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(handler),
            hInstance: instance,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: class,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return Err(io::Error::last_os_error());
        }
        let dpi = read().dpi.clamp(48, 480);
        let style = WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: px(dpi, W),
            bottom: px(dpi, H),
        };
        let mut anchor = RECT::default();
        if AdjustWindowRectExForDpi(
            &mut rect,
            style,
            0,
            WS_EX_DLGMODALFRAME,
            GetDpiForWindow(owner),
        ) == 0
            || GetWindowRect(owner, &mut anchor) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        let hwnd = CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            class,
            w!("AetherDeck  ·  Android library"),
            style,
            (anchor.left + anchor.right - w) / 2,
            (anchor.top + anchor.bottom - h) / 2,
            w,
            h,
            owner,
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error());
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, dpi as isize);
        let dark = 1u32;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&dark as *const u32).cast(),
            4,
        );
        let font = CreateFontW(
            -px(dpi, 14),
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32,
            w!("Segoe UI"),
        );
        EnableWindow(owner, 0);
        let result = populate(hwnd, dpi, font).and_then(|()| pump(hwnd, previous));
        KillTimer(hwnd, 1);
        EnableWindow(owner, 1);
        DestroyWindow(hwnd);
        if !font.is_null() {
            DeleteObject(font);
        }
        SetForegroundWindow(owner);
        result
    }
}
