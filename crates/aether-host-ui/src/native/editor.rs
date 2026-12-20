//! Local editor. DWM presents the selected client area inside the dialog. A
//! click on the preview edits coordinates only, never the selected application.
use super::*;
use aether_proto::profile::{Binding, Profile, valid_package};
use std::cell::Cell;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;

mod geometry;
const SLOTS: [&str; 9] = ["Stick", "Y", "B", "A", "X", "L2", "L1", "R1", "R2"];
const LAYOUTS: [&str; 4] = ["Direct touch", "Battle Mode", "Minimal", "Claw Pro"];
const W: i32 = 892;
const H: i32 = 570;
const PACKAGE: i32 = 100;
const LAYOUT: i32 = 101;
const SCALE: i32 = 102;
const OPACITY: i32 = 103;
const DEADZONE: i32 = 104;
const BIND: i32 = 200;
const FIELDS: [(i32, i32, i32); 3] = [(96, 102, 12), (209, 75, 12), (295, 75, 12)];
const PREFERENCES: [(i32, i32, &str, &str); 3] = [
    (SCALE, 550, "Size", "75–120%"),
    (OPACITY, 655, "Opacity", "35–100%"),
    (DEADZONE, 760, "Deadzone", "0–50%"),
];
const BG: u32 = 0x0c1214;
const TEXT: u32 = 0xe6e5e5;
const MINT: u32 = 0x5cc39d;
const SUB: u32 = 0xabb9bd;
const FIELD: u32 = 0x101718;
const LINE: u32 = 0x354349;
type Bounds = (i32, i32, i32, i32);

// Four-byte alignment is required for a dialog resource. No predefined
// children. Menu, class and title each use the empty UTF-16 string.
#[repr(C, align(4))]
struct Template {
    dialog: DLGTEMPLATE,
    strings: [u16; 3],
}

struct Preview {
    target: Target,
    thumbnail: isize,
    client: (i32, i32),
    bounds: Bounds,
}
impl Drop for Preview {
    fn drop(&mut self) {
        // SAFETY: Only a successful DwmRegisterThumbnail constructs a Preview.
        unsafe {
            DwmUnregisterThumbnail(self.thumbnail);
        }
    }
}

fn client_size(target: &Target) -> Option<(i32, i32)> {
    target.validate().ok()?;
    let mut rc = RECT::default();
    // SAFETY: The target is a borrowed HWND. USER32 checks it on every query.
    if unsafe { GetClientRect(target.hwnd(), &mut rc) } == 0 {
        return None;
    }
    Some((rc.right, rc.bottom))
}
impl Preview {
    fn new(hwnd: HWND, dpi: i32) -> Option<Self> {
        let target = read().target()?.clone();
        let client = client_size(&target)?;
        let p = |x| px(dpi, x);
        let bounds = geometry::fit(client.0, client.1, (p(550), p(133), p(300), p(158)))?;
        let (left, top, w, h) = bounds;
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_VISIBLE | DWM_TNP_RECTDESTINATION | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: RECT {
                left,
                top,
                right: left + w,
                bottom: top + h,
            },
            fVisible: 1,
            fSourceClientAreaOnly: 1,
            ..Default::default()
        };
        let mut thumbnail = 0;
        // SAFETY: The current top-level dialog owns this presentation. The source
        // is the explicitly selected window. DWM copies the properties on return.
        unsafe {
            if DwmRegisterThumbnail(hwnd, target.hwnd(), &mut thumbnail) < 0 {
                return None;
            }
            let view = Self {
                target,
                thumbnail,
                client,
                bounds,
            };
            if DwmUpdateThumbnailProperties(thumbnail, &props) < 0 {
                return None;
            }
            Some(view)
        }
    }
}

struct Editor {
    initial: Profile,
    answer: RefCell<Option<Profile>>,
    failure: RefCell<Option<io::Error>>,
    dpi: i32,
    work: RECT,
    font: HFONT,
    preview: RefCell<Option<Preview>>,
    picking: Cell<Option<usize>>,
}
impl Drop for Editor {
    fn drop(&mut self) {
        // SAFETY: The modal dialog and its child controls have been destroyed.
        unsafe {
            DeleteObject(self.font);
        }
    }
}
thread_local! {
    static EDITOR:RefCell<Option<Rc<Editor>>> = const { RefCell::new(None) };
}

pub(super) fn edit(owner: HWND, initial: Profile) -> io::Result<Option<Profile>> {
    if EDITOR.with(|e| e.borrow().is_some()) {
        return Err(err("The profile editor is already open."));
    }
    let mut work = RECT::default();
    // SAFETY: Local output buffer is the documented size for SPI_GETWORKAREA.
    let dpi = unsafe {
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut work as *mut RECT).cast(), 0) == 0 {
            return Err(io::Error::last_os_error());
        }
        (GetDpiForSystem().clamp(96, 480) as i32)
            .min((work.bottom - work.top - 80) * 96 / H)
            .min((work.right - work.left - 32) * 96 / W)
            .max(48)
    };
    // SAFETY: The face name is static UTF-16. Editor owns the returned font.
    let font = unsafe {
        CreateFontW(
            -px(dpi, 15),
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32,
            w!("Segoe UI"),
        )
    };
    if font.is_null() {
        return Err(io::Error::last_os_error());
    }
    let ui = Rc::new(Editor {
        initial,
        answer: RefCell::new(None),
        failure: RefCell::new(None),
        dpi,
        work,
        font,
        preview: RefCell::new(None),
        picking: Cell::new(None),
    });
    let template = Template {
        dialog: DLGTEMPLATE {
            style: WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN | DS_MODALFRAME as u32,
            cx: 320,
            cy: 224,
            ..Default::default()
        },
        strings: [0; 3],
    };
    EDITOR.with(|e| *e.borrow_mut() = Some(ui.clone()));
    // SAFETY: The template is aligned and live for the whole synchronous call.
    // The same-thread callback obtains its own Rc. No pointers escape the modal.
    let result = unsafe {
        DialogBoxIndirectParamW(
            GetModuleHandleW(null()),
            &template.dialog,
            owner,
            Some(dialog),
            0,
        )
    };
    let last_error = io::Error::last_os_error();
    EDITOR.with(|e| e.borrow_mut().take());
    if let Some(error) = ui.failure.borrow_mut().take() {
        return Err(error);
    }
    if result == -1 {
        return Err(last_error);
    }
    Ok(ui.answer.borrow_mut().take())
}

fn row_id(index: usize) -> i32 {
    BIND + (index as i32) * 5
}
fn row_y(index: usize) -> i32 {
    129 + (index as i32) * 40
}
fn field_value(hwnd: HWND, id: i32) -> String {
    let mut text = [0u16; 160];
    // SAFETY: Capacity includes the final NUL and exceeds the longest field.
    let n = unsafe { GetDlgItemTextW(hwnd, id, text.as_mut_ptr(), text.len() as i32) };
    String::from_utf16_lossy(&text[..n as usize])
        .trim()
        .to_owned()
}
fn set_value(hwnd: HWND, id: i32, value: &str) {
    // SAFETY: SetDlgItemTextW copies a NUL-terminated string synchronously.
    unsafe {
        SetDlgItemTextW(hwnd, id, wide(value).as_ptr());
    }
}
fn error_at(hwnd: HWND, id: i32, why: &str) {
    show(hwnd, why, MB_ICONWARNING);
    // SAFETY: The selected control belongs to this modal dialog.
    unsafe {
        SetFocus(GetDlgItem(hwnd, id));
        SendDlgItemMessageW(hwnd, id, EM_SETSEL, 0, -1);
    }
}
fn setting(hwnd: HWND, id: i32, label: &str, min: u8, max: u8) -> Option<u8> {
    let value = field_value(hwnd, id)
        .parse::<u8>()
        .ok()
        .filter(|v| (min..=max).contains(v));
    if value.is_none() {
        error_at(
            hwnd,
            id,
            &format!("Enter {label} as a whole percentage from {min} to {max}."),
        );
    }
    value
}

impl Editor {
    fn collect(&self, hwnd: HWND) -> Option<Profile> {
        let mut profile = self.initial.clone();
        profile.package = field_value(hwnd, PACKAGE);
        if !valid_package(&profile.package) {
            error_at(
                hwnd,
                PACKAGE,
                "Use the Android package ID, such as com.dts.freefireth.",
            );
            return None;
        }
        // SAFETY: Read the selected index from our own fixed-list combo box.
        let layout = unsafe { SendDlgItemMessageW(hwnd, LAYOUT, CB_GETCURSEL, 0, 0) };
        if !(0..4).contains(&layout) {
            show(hwnd, "Choose a handheld layout.", MB_ICONWARNING);
            return None;
        }
        profile.layout = layout as u8;
        profile.size = setting(hwnd, SCALE, "size", 75, 120)?;
        profile.opacity = setting(hwnd, OPACITY, "opacity", 35, 100)?;
        profile.deadzone = setting(hwnd, DEADZONE, "deadzone", 0, 50)?;
        for (i, slot) in profile.bindings.iter_mut().enumerate() {
            let id = row_id(i);
            let key = field_value(hwnd, id);
            let x = field_value(hwnd, id + 1);
            let y = field_value(hwnd, id + 2);
            if x.is_empty() && y.is_empty() && key.is_empty() {
                *slot = None;
                continue;
            }
            if key.len() > 12 || !key.bytes().all(|b| (32..=126).contains(&b)) {
                error_at(
                    hwnd,
                    id,
                    &format!(
                        "Use up to 12 English letters, digits, spaces or punctuation for {}.",
                        SLOTS[i]
                    ),
                );
                return None;
            }
            let coordinate = |text: &str, axis: i32| {
                let value = geometry::parse(text);
                if value.is_none() {
                    error_at(
                        hwnd,
                        id + axis,
                        &format!(
                            "Set both coordinates for {} from 0 to 100 percent, or clear its row.",
                            SLOTS[i]
                        ),
                    );
                }
                value
            };
            *slot = Some(Binding {
                x: coordinate(&x, 1)?,
                y: coordinate(&y, 2)?,
                key,
            });
        }
        if profile.layout != 0 && profile.bindings.iter().all(Option::is_none) {
            error_at(
                hwnd,
                row_id(0) + 1,
                "Pick at least one target or choose Direct touch.",
            );
            return None;
        }
        if read().terminal.is_some() && self.initial.package != profile.package {
            error_at(hwnd, PACKAGE, "End the stream before changing games.");
            return None;
        }
        if profile.encode().is_err() {
            show(
                hwnd,
                "The profile could not be verified. Check the package ID and key labels.",
                MB_ICONWARNING,
            );
            return None;
        }
        Some(profile)
    }

    fn child(
        &self,
        hwnd: HWND,
        id: i32,
        b: Bounds,
        class: *const u16,
        style: u32,
        title: &str,
    ) -> io::Result<HWND> {
        let p = |v| px(self.dpi, v);
        // SAFETY: All callers supply static Win32 class names. This creates only
        // children of this dialog and assigns each a unique nonzero control ID.
        unsafe {
            let control = CreateWindowExW(
                0,
                class,
                wide(title).as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | style,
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
            SendMessageW(control, WM_SETFONT, self.font as usize, 0);
            Ok(control)
        }
    }
    fn input(&self, hwnd: HWND, id: i32, b: Bounds, limit: i32, value: &str) -> io::Result<()> {
        let style = ES_AUTOHSCROLL as u32 | if id == PACKAGE { 0 } else { ES_CENTER as u32 };
        let control = self.child(
            hwnd,
            id,
            (b.0 + 4, b.1 + 4, b.2 - 8, b.3 - 8),
            w!("EDIT"),
            style,
            value,
        )?;
        // SAFETY: The input field belongs to this modal. The length is in UTF-16 units.
        unsafe {
            SendMessageW(control, EM_SETLIMITTEXT, limit as usize, 0);
        }
        Ok(())
    }
    fn setup(&self, hwnd: HWND) -> io::Result<()> {
        let p = |v| px(self.dpi, v);
        // SAFETY: Adjust the newly created dialog to fit the primary work area.
        // The caption and DWM attributes are copied by these synchronous calls.
        unsafe {
            let mut rect = RECT {
                right: p(W),
                bottom: p(H),
                ..Default::default()
            };
            if AdjustWindowRectExForDpi(
                &mut rect,
                GetWindowLongW(hwnd, GWL_STYLE) as u32,
                0,
                GetWindowLongW(hwnd, GWL_EXSTYLE) as u32,
                GetDpiForWindow(hwnd),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
            let mut owner = RECT::default();
            if GetWindowRect(GetWindow(hwnd, GW_OWNER), &mut owner) == 0 {
                owner = self.work;
            }
            let left = ((owner.left + owner.right - width) / 2)
                .min(self.work.right - width)
                .max(self.work.left);
            let top = ((owner.top + owner.bottom - height) / 2)
                .min(self.work.bottom - height)
                .max(self.work.top);
            if SetWindowPos(
                hwnd,
                null_mut(),
                left,
                top,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            SetWindowTextW(hwnd, w!("AetherDeck  ·  Game controls"));
            for (attr, value) in [
                (DWMWA_USE_IMMERSIVE_DARK_MODE, 1u32),
                (DWMWA_CAPTION_COLOR, 0x14120c),
            ] {
                DwmSetWindowAttribute(hwnd, attr as u32, (&value as *const u32).cast(), 4);
            }
        }
        let preview = Preview::new(hwnd, self.dpi);
        let can_pick = preview.is_some();
        *self.preview.borrow_mut() = preview;
        self.input(
            hwnd,
            PACKAGE,
            (538, 23, 330, 32),
            128,
            &self.initial.package,
        )?;
        for (i, name) in SLOTS.iter().enumerate() {
            let id = row_id(i);
            let y = row_y(i);
            let values = self.initial.bindings[i]
                .as_ref()
                .map(|b| {
                    [
                        b.key.clone(),
                        geometry::display(b.x),
                        geometry::display(b.y),
                    ]
                })
                .unwrap_or_default();
            for (j, (x, width, limit)) in FIELDS.into_iter().enumerate() {
                self.input(hwnd, id + j as i32, (x, y, width, 29), limit, &values[j])?;
            }
            let pick = self.child(
                hwnd,
                id + 3,
                (381, y, 54, 29),
                w!("BUTTON"),
                BS_OWNERDRAW as u32,
                &format!("Pick target for {name}"),
            )?;
            if !can_pick {
                // SAFETY: Local field creation already succeeded.
                unsafe {
                    EnableWindow(pick, 0);
                }
            }
            self.child(
                hwnd,
                id + 4,
                (444, y, 54, 29),
                w!("BUTTON"),
                BS_OWNERDRAW as u32,
                &format!("Clear {name}"),
            )?;
        }
        let layout = self.child(
            hwnd,
            LAYOUT,
            (687, 347, 163, 160),
            w!("COMBOBOX"),
            CBS_DROPDOWNLIST as u32 | WS_VSCROLL,
            "",
        )?;
        // SAFETY: Fixed list entries are copied by a standard nonsorted combo.
        unsafe {
            for name in LAYOUTS {
                if SendMessageW(layout, CB_ADDSTRING, 0, wide(name).as_ptr() as isize) < 0 {
                    return Err(err("Could not load the handheld layouts."));
                }
            }
            SendMessageW(layout, CB_SETCURSEL, self.initial.layout as usize, 0);
        }
        for ((id, x, _, _), v) in PREFERENCES.into_iter().zip([
            self.initial.size,
            self.initial.opacity,
            self.initial.deadzone,
        ]) {
            self.input(hwnd, id, (x, 411, 90, 30), 3, &v.to_string())?;
        }
        self.child(
            hwnd,
            IDCANCEL,
            (573, 511, 109, 40),
            w!("BUTTON"),
            BS_OWNERDRAW as u32,
            "Cancel",
        )?;
        self.child(
            hwnd,
            IDOK,
            (694, 511, 174, 40),
            w!("BUTTON"),
            BS_OWNERDRAW as u32,
            "Save profile",
        )?;
        // SAFETY: The standard dialog manager handles Tab, Enter and Escape.
        unsafe {
            SendMessageW(hwnd, DM_SETDEFID, IDOK as usize, 0);
        }
        Ok(())
    }

    fn draw(&self, dc: HDC) {
        // SAFETY: Focus is queried only for this UI thread. The resulting ID
        // affects drawing alone and is never used to access another window.
        let focus = unsafe { GetDlgCtrlID(GetFocus()) };
        let picking = self.picking.get();
        let title = self
            .preview
            .borrow()
            .as_ref()
            .map(|view| view.target.title.clone());
        paint::buffered(dc, self.dpi, W, H, BG, |g| {
            let text = |bounds: Bounds, s: &str, h: i32, tone: u32| {
                g.text(bounds, s, (h, FW_MEDIUM, tone), false)
            };
            let field = |bounds, id| {
                g.surface(
                    bounds,
                    6,
                    [if focus == id { 0x68baff } else { 0x47575d }, FIELD, FIELD],
                )
            };
            text((25, 15, 230, 44), "Game controls", 25, TEXT);
            g.dot(229, 35, 7, MINT);
            text((245, 23, 127, 31), "PC to handheld", 14, MINT);
            text((396, 23, 136, 31), "Android package", 14, SUB);
            field((538, 23, 330, 32), PACKAGE);
            for panel in [(24, 82, 492, 414), (532, 82, 336, 414)] {
                g.surface(panel, 16, [0x425057, 0x192327, 0x10171a]);
            }
            text((43, 88, 54, 36), "Slot", 14, SUB);
            for (x, w, s) in [(96, 102, "PC key"), (209, 75, "X %"), (295, 75, "Y %")] {
                g.text((x, 88, w, 36), s, (14, FW_MEDIUM, SUB), true)
            }
            g.text(
                (381, 88, 117, 36),
                "Game target",
                (14, FW_MEDIUM, SUB),
                true,
            );
            for (i, slot) in SLOTS.iter().enumerate() {
                let y = row_y(i);
                text(
                    (43, y, 51, 29),
                    slot,
                    16,
                    if picking == Some(i) { MINT } else { TEXT },
                );
                for (j, (x, w, _)) in FIELDS.into_iter().enumerate() {
                    field((x, y, w, 29), row_id(i) + j as i32);
                }
            }
            text(
                (550, 92, 300, 31),
                title.as_deref().unwrap_or("Window preview"),
                16,
                TEXT,
            );
            g.surface(
                (547, 130, 306, 164),
                7,
                [
                    if picking.is_some() { MINT } else { LINE },
                    0x070c0e,
                    0x070c0e,
                ],
            );
            if title.is_none() {
                g.text(
                    (551, 175, 298, 31),
                    "No preview available",
                    (16, FW_MEDIUM, TEXT),
                    true,
                );
                g.text(
                    (551, 206, 298, 30),
                    "Select a game window to pick targets.",
                    (14, FW_NORMAL, SUB),
                    true,
                );
            }
            let hint = match picking {
                Some(i) => format!("Click the game target for {}.", SLOTS[i]),
                None if title.is_none() => "Enter coordinates as percentages.".to_owned(),
                None => "Choose Pick, then click the preview.".to_owned(),
            };
            text(
                (550, 297, 302, 31),
                &hint,
                14,
                if picking.is_some() { MINT } else { SUB },
            );
            g.line(&[(550, 331), (850, 331)], 1, LINE);
            text((550, 343, 134, 32), "Phone layout", 15, TEXT);
            for (id, x, label, range) in PREFERENCES {
                g.text((x, 381, 90, 27), label, (14, FW_MEDIUM, TEXT), true);
                field((x, 411, 90, 30), id);
                g.text((x, 445, 90, 25), range, (13, FW_NORMAL, SUB), true);
            }
            text(
                (25, 505, 528, 26),
                "Set each control’s touch point from the top left of the game.",
                14,
                TEXT,
            );
            text(
                (25, 531, 530, 24),
                "PC keys label phone controls. Clear a row to hide its control.",
                13,
                SUB,
            );
        })
    }

    fn button(&self, item: &DRAWITEMSTRUCT) {
        let id = item.CtlID as i32;
        let (width, height, caption, active) = match id {
            IDOK => (174, 40, "Save profile", true),
            IDCANCEL => (109, 40, "Cancel", false),
            _ if (BIND..BIND + 45).contains(&id) => {
                let pick = (id - BIND) % 5 == 3;
                let active = pick && self.picking.get() == Some(((id - BIND) / 5) as usize);
                (
                    54,
                    29,
                    if active {
                        "Ready"
                    } else if pick {
                        "Pick"
                    } else {
                        "Clear"
                    },
                    active,
                )
            }
            _ => return,
        };
        let enabled = item.itemState & ODS_DISABLED == 0;
        let mut palette = if !enabled {
            [0x313c40, 0x1c262a, 0x172023]
        } else if active {
            [0x62bafa, 0x197cde, 0x1053ad]
        } else {
            [0x4b5a61, 0x263135, 0x192125]
        };
        if item.itemState & ODS_FOCUS != 0 {
            palette[0] = 0x98ceff
        }
        if item.itemState & ODS_SELECTED != 0 {
            palette.swap(1, 2)
        }
        paint::buffered(
            item.hDC,
            self.dpi,
            width,
            height,
            if id < BIND { BG } else { 0x141c20 },
            |g| {
                let bounds = (0, 0, width, height);
                g.surface(bounds, 7, palette);
                g.text(
                    bounds,
                    caption,
                    (
                        if id < BIND { 15 } else { 13 },
                        FW_MEDIUM,
                        if enabled { TEXT } else { 0x7b878c },
                    ),
                    true,
                );
            },
        );
    }

    fn select(&self, hwnd: HWND, row: Option<usize>) {
        self.picking.set(row);
        // SAFETY: The dialog owns these nine buttons. No pointers are retained.
        unsafe {
            InvalidateRect(hwnd, null(), 0);
            for i in 0..9 {
                let button = GetDlgItem(hwnd, row_id(i) + 3);
                if !button.is_null() {
                    InvalidateRect(button, null(), 0);
                }
            }
        }
    }
    fn pick(&self, hwnd: HWND, x: i32, y: i32) {
        let Some(i) = self.picking.get() else { return };
        let Some((target, original, (left, top, w, h))) = self
            .preview
            .borrow()
            .as_ref()
            .map(|v| (v.target.clone(), v.client, v.bounds))
        else {
            return;
        };
        let (Some(u), Some(v)) = (
            geometry::location(x, left, w),
            geometry::location(y, top, h),
        ) else {
            return;
        };
        self.select(hwnd, None);
        if client_size(&target) != Some(original) {
            show(
                hwnd,
                "The game window changed. Reopen the editor to update the preview.",
                MB_ICONWARNING,
            );
            return;
        }
        set_value(hwnd, row_id(i) + 1, &geometry::display(u));
        set_value(hwnd, row_id(i) + 2, &geometry::display(v));
    }
}

unsafe extern "system" fn dialog(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    let Some(ui) = EDITOR.with(|state| state.borrow().clone()) else {
        return 0;
    };
    // SAFETY: The dialog manager provides temporary HDCs and DRAWITEMSTRUCT
    // pointers under their documented messages. Child HWNDs are borrowed only
    // during synchronous callbacks. All modifications occur on this UI thread.
    unsafe {
        match msg {
            WM_INITDIALOG => {
                if let Err(e) = ui.setup(hwnd) {
                    *ui.failure.borrow_mut() = Some(e);
                    EndDialog(hwnd, IDCANCEL as isize);
                }
                1
            }
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                if !dc.is_null() {
                    ui.draw(dc);
                }
                EndPaint(hwnd, &ps);
                1
            }
            WM_CTLCOLOREDIT => {
                SetTextColor(wp as HDC, TEXT.swap_bytes() >> 8);
                SetBkColor(wp as HDC, FIELD.swap_bytes() >> 8);
                SetDCBrushColor(wp as HDC, FIELD.swap_bytes() >> 8);
                GetStockObject(DC_BRUSH) as isize
            }
            WM_DRAWITEM if lp != 0 => {
                let item = &*(lp as *const DRAWITEMSTRUCT);
                if item.CtlType != ODT_BUTTON {
                    return 0;
                }
                ui.button(item);
                1
            }
            WM_LBUTTONDOWN => {
                ui.pick(hwnd, lp as i16 as i32, (lp >> 16) as i16 as i32);
                1
            }
            WM_COMMAND => {
                let id = (wp & 0xffff) as i32;
                let event = (wp >> 16) as u32;
                if matches!(event, EN_SETFOCUS | EN_KILLFOCUS) {
                    InvalidateRect(hwnd, null(), 0);
                    return 0;
                }
                if event != BN_CLICKED {
                    return 0;
                }
                match id {
                    IDOK => {
                        if let Some(result) = ui.collect(hwnd) {
                            *ui.answer.borrow_mut() = Some(result);
                            EndDialog(hwnd, IDOK as isize);
                        }
                    }
                    IDCANCEL => {
                        EndDialog(hwnd, IDCANCEL as isize);
                    }
                    _ if (BIND..BIND + 45).contains(&id) => {
                        let i = ((id - BIND) / 5) as usize;
                        match (id - BIND) % 5 {
                            3 => ui.select(hwnd, (ui.picking.get() != Some(i)).then_some(i)),
                            4 => {
                                ui.select(hwnd, None);
                                for j in 0..3 {
                                    set_value(hwnd, row_id(i) + j, "");
                                }
                            }
                            _ => return 0,
                        }
                    }
                    _ => return 0,
                }
                1
            }
            WM_CLOSE => {
                EndDialog(hwnd, IDCANCEL as isize);
                1
            }
            WM_DESTROY => {
                ui.preview.borrow_mut().take();
                0
            }
            _ => 0,
        }
    }
}
