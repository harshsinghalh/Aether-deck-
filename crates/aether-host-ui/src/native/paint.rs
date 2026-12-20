//! Native owner drawing. Each GDI resource is scoped to one paint call.
use super::*;
const INK: u32 = 0xe6e5e5;
const SOFT: u32 = 0xbbbbbb;
const MUTED: u32 = 0x98a6aa;
const MINT: u32 = 0x5cc39d;
const BASE: u32 = 0x0c1214;
const PANEL: u32 = 0x121a1e;
const RULE: u32 = 0x2c393e;
const FOCUS: u32 = 0x68baff;
const FIELD: [u32; 3] = [0x3c4b51, 0x101719, 0x1a2326];
const KEY: [u32; 3] = [0x4b5a61, 0x263135, 0x192125];
const SELECTED: [u32; 3] = [0x5687ad, 0x193c54, 0x142d3f];
const CTA: [u32; 3] = [0x62bafa, 0x197cde, 0x1053ad];
const DISABLED: [u32; 3] = [0x313c40, 0x1c262a, 0x172023];
type Bounds = (i32, i32, i32, i32);
fn color(rgb: u32) -> u32 {
    rgb.swap_bytes() >> 8
}
fn vertex(x: i32, y: i32, rgb: u32) -> TRIVERTEX {
    TRIVERTEX {
        x,
        y,
        Red: ((rgb >> 16) as u16) * 257,
        Green: (((rgb >> 8) & 255) as u16) * 257,
        Blue: ((rgb & 255) as u16) * 257,
        Alpha: 65535,
    }
}
pub(super) struct Canvas {
    dc: HDC,
    dpi: i32,
}
impl Canvas {
    fn at(&self, v: i32) -> i32 {
        px(self.dpi, v)
    }
    fn rect(&self, b: Bounds) -> RECT {
        RECT {
            left: self.at(b.0),
            top: self.at(b.1),
            right: self.at(b.0 + b.2),
            bottom: self.at(b.1 + b.3),
        }
    }
    fn tone(&self, r: RECT, radius: i32, top: u32, bottom: u32) {
        let corners = [
            vertex(r.left, r.top, top),
            vertex(r.right, r.bottom, bottom),
        ];
        let mesh = GRADIENT_RECT {
            UpperLeft: 0,
            LowerRight: 1,
        };
        // SAFETY: The clip region is copied into the memory DC. The two valid vertex
        // indices cover the requested rect. No borrowed GDI handle is deleted.
        unsafe {
            let region = CreateRoundRectRgn(
                r.left,
                r.top,
                r.right + 1,
                r.bottom + 1,
                radius * 2,
                radius * 2,
            );
            if !region.is_null() {
                SelectClipRgn(self.dc, region);
                GdiGradientFill(
                    self.dc,
                    corners.as_ptr(),
                    2,
                    (&mesh as *const GRADIENT_RECT).cast(),
                    1,
                    GRADIENT_FILL_RECT_V,
                );
                SelectClipRgn(self.dc, null_mut());
                DeleteObject(region);
            }
        }
    }
    pub(super) fn surface(&self, b: Bounds, radius: i32, palette: [u32; 3]) {
        let mut r = self.rect(b);
        let radius = self.at(radius);
        self.tone(r, radius, palette[0], RULE);
        r.left += 1;
        r.top += 1;
        r.right -= 1;
        r.bottom -= 1;
        self.tone(r, (radius - 1).max(0), palette[1], palette[2]);
    }
    pub(super) fn dot(&self, x: i32, y: i32, diameter: i32, c: u32) {
        self.tone(
            self.rect((x, y, diameter, diameter)),
            self.at(diameter),
            c,
            c,
        )
    }
    pub(super) fn text(&self, b: Bounds, value: &str, style: (i32, u32, u32), center: bool) {
        let mut rect = self.rect(b);
        let (size, weight, ink) = style;
        let label = wide(value);
        let flags = DT_NOPREFIX
            | DT_VCENTER
            | DT_SINGLELINE
            | DT_END_ELLIPSIS
            | if center { DT_CENTER } else { 0 };
        // SAFETY: The NUL-terminated label is live for DrawTextW. Restore the
        // original font before deleting the requested Segoe UI font.
        unsafe {
            let font = CreateFontW(
                -self.at(size),
                0,
                0,
                0,
                weight as i32,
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
            let old = SelectObject(self.dc, font);
            SetTextColor(self.dc, color(ink));
            DrawTextW(self.dc, label.as_ptr(), -1, &mut rect, flags);
            SelectObject(self.dc, old);
            DeleteObject(font);
        }
    }
    pub(super) fn line(&self, points: &[(i32, i32)], stroke: i32, ink: u32) {
        // SAFETY: The temporary pen is deselected before deletion.
        unsafe {
            let pen = CreatePen(PS_SOLID, self.at(stroke).max(1), color(ink));
            let old = SelectObject(self.dc, pen);
            for (i, &(x, y)) in points.iter().enumerate() {
                if i == 0 {
                    MoveToEx(self.dc, self.at(x), self.at(y), null_mut());
                } else {
                    LineTo(self.dc, self.at(x), self.at(y));
                }
            }
            SelectObject(self.dc, old);
            DeleteObject(pen);
        }
    }
}
pub(super) fn buffered(dest: HDC, dpi: i32, w: i32, h: i32, bg: u32, paint: impl FnOnce(&Canvas)) {
    let (width, height) = (px(dpi, w), px(dpi, h));
    // SAFETY: The memory DC and bitmap match the destination, remain selected only
    // for this draw, and are released once after the final blit.
    unsafe {
        let dc = CreateCompatibleDC(dest);
        if dc.is_null() {
            return;
        }
        let bmp = CreateCompatibleBitmap(dest, width, height);
        if bmp.is_null() {
            DeleteDC(dc);
            return;
        }
        let old = SelectObject(dc, bmp);
        let brush = CreateSolidBrush(color(bg));
        FillRect(
            dc,
            &RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            },
            brush,
        );
        DeleteObject(brush);
        SetBkMode(dc, TRANSPARENT as i32);
        paint(&Canvas { dc, dpi });
        BitBlt(dest, 0, 0, width, height, dc, 0, 0, SRCCOPY);
        SelectObject(dc, old);
        DeleteObject(bmp);
        DeleteDC(dc);
    }
}

pub(super) fn background(dc: HDC, v: &View) {
    buffered(dc, v.dpi, WIDTH, HEIGHT, BASE, |g| {
        g.surface((30, 21, 36, 36), 11, [0x6a96aa, 0x1b4657, 0x0e2028]);
        g.line(&[(38, 45), (47, 31), (52, 39), (57, 39)], 3, MINT);
        g.line(&[(45, 45), (56, 45)], 3, INK);
        g.text(
            (76, 18, 145, 40),
            "AetherDeck",
            (23, FW_SEMIBOLD, INK),
            false,
        );
        g.line(&[(215, 31), (215, 47)], 1, 0x425156);
        g.text(
            (231, 22, 230, 33),
            "Windows host",
            (15, FW_NORMAL, SOFT),
            false,
        );
        let available = v.ip().is_some();
        let status = if available {
            "Private LAN"
        } else {
            "No private LAN"
        };
        g.surface((618, 21, 156, 36), 18, [0x38504e, 0x121f22, 0x0d1619]);
        g.dot(636, 35, 8, if available { MINT } else { MUTED });
        g.text((654, 21, 118, 36), status, (14, FW_MEDIUM, INK), false);
        g.line(&[(30, 74), (774, 74)], 1, RULE);
        g.text(
            (30, 80, 410, 45),
            "Choose a window",
            (25, FW_SEMIBOLD, INK),
            false,
        );
        g.text(
            (472, 81, 200, 42),
            "Stream settings",
            (20, FW_SEMIBOLD, INK),
            false,
        );
        for b in [(30, 135, 423, 336), (470, 135, 304, 336)] {
            g.tone(
                g.rect((b.0, b.1 + 5, b.2, b.3)),
                g.at(22),
                0x070d10,
                0x080e10,
            );
            g.surface(b, 22, [0x425057, 0x192327, 0x10171a]);
        }
        if v.sources.is_empty() {
            g.text(
                (48, 249, 388, 30),
                "No available windows",
                (18, FW_SEMIBOLD, INK),
                true,
            );
            g.text(
                (48, 281, 388, 26),
                "Open or restore a game, then refresh.",
                (14, FW_NORMAL, SOFT),
                true,
            );
        }
        let page = if v.sources.is_empty() {
            String::new()
        } else {
            format!(
                "{} of {}     ·     {} windows",
                v.page + 1,
                v.page_count(),
                v.sources.len()
            )
        };
        g.text((138, 425, 206, 32), &page, (13, FW_NORMAL, MUTED), true);
        for (y, s) in [
            (152, "Network interface"),
            (244, "Capture resolution"),
            (342, "Frame rate"),
        ] {
            g.text((492, y, 249, 28), s, (15, FW_SEMIBOLD, SOFT), false)
        }
        g.text(
            (491, 428, 262, 27),
            "Frames per second",
            (13, FW_NORMAL, MUTED),
            false,
        );
        g.surface((30, 485, 744, 96), 18, [0x425057, 0x192327, 0x10171a]);
        g.text(
            (45, 490, 230, 30),
            "Game controls",
            (16, FW_SEMIBOLD, INK),
            false,
        );
        let summary = if v.package.is_none() {
            "Choose a game before importing controls"
        } else if v.terminal.is_some() {
            "Live updates  ·  PC to handheld"
        } else if v.app.is_none() {
            "PC to handheld  ·  Manual selection"
        } else {
            "PC to handheld  ·  Emulator selected"
        };
        g.text((283, 490, 477, 30), summary, (13, FW_NORMAL, MINT), false);
        let title = if v.terminal.is_some() {
            "Follow the pairing terminal".to_string()
        } else if let Some(t) = v.target() {
            t.title.clone()
        } else {
            "Local pairing".into()
        };
        g.text((30, 601, 496, 30), &title, (17, FW_SEMIBOLD, INK), false);
        g.text((30, 631, 500, 29), v.hint(), (14, FW_NORMAL, SOFT), false);
    })
}

pub(super) fn button(item: &DRAWITEMSTRUCT, v: &View) {
    let id = item.CtlID;
    let Some((_, _, _, w, h)) = CONTROLS.iter().find(|b| b.0 == id).copied() else {
        return;
    };
    let enabled = v.enabled(id);
    let focus = item.itemState & ODS_FOCUS != 0;
    let down = item.itemState & ODS_SELECTED != 0;
    let outer = matches!(id, REFRESH | PAIR | APPS);
    buffered(
        item.hDC,
        v.dpi,
        w,
        h,
        if outer { BASE } else { PANEL },
        |g| {
            let ink = if enabled { INK } else { MUTED };
            let label = v.caption(id);
            let mut style = if !enabled {
                DISABLED
            } else if id == PAIR {
                CTA
            } else {
                KEY
            };
            let selected = (RATE..=MAX_RATE).contains(&id) && RATES[(id - RATE) as usize] == v.hz;
            if enabled && selected {
                style = SELECTED
            }
            if enabled && matches!(id, NETWORK | SIZE | PROFILE_MENU) {
                style = FIELD
            }
            if (FIRST..=LAST).contains(&id) {
                let index = v.source_index(id);
                if let Some(target) = v.sources.get(index) {
                    let active = v.selected == Some(index);
                    style = if active {
                        SELECTED
                    } else {
                        [0x364247, 0x1d282c, 0x152024]
                    };
                    if focus {
                        style[0] = FOCUS
                    }
                    if down {
                        style.swap(1, 2)
                    }
                    g.surface((0, 0, w, h), 13, style);
                    g.surface((11, 11, 38, 38), 11, [0x38454b, 0x10171d, 0x17232a]);
                    let c = if active { FOCUS } else { SOFT };
                    if target.kind == "Windows" {
                        g.line(
                            &[(20, 23), (40, 23), (40, 36), (20, 36), (20, 23), (40, 23)],
                            2,
                            c,
                        );
                        g.line(&[(30, 37), (30, 40)], 2, c);
                        g.line(&[(25, 40), (36, 40)], 2, c);
                    } else {
                        g.line(
                            &[(24, 19), (36, 19), (36, 41), (24, 41), (24, 19), (36, 19)],
                            2,
                            c,
                        );
                        g.line(&[(28, 37), (32, 37)], 2, c);
                    }
                    g.text(
                        (61, 6, w - 115, 26),
                        &target.title,
                        (16, FW_SEMIBOLD, ink),
                        false,
                    );
                    let detail = format!("{}    ·    PID {}", target.kind, target.pid);
                    g.text((61, 31, w - 115, 21), &detail, (13, FW_NORMAL, SOFT), false);
                    g.dot(w - 33, 21, 18, if active { MINT } else { 0x4b595e });
                    if active {
                        g.line(&[(w - 29, 30), (w - 25, 34), (w - 19, 26)], 2, BASE)
                    } else {
                        g.dot(w - 32, 22, 16, 0x111b20)
                    }
                }
                return;
            }
            if down {
                style.swap(1, 2)
            }
            if focus {
                style[0] = FOCUS
            }
            g.surface((0, 0, w, h), if outer { h / 2 } else { 11 }, style);
            let shift = if down { 1 } else { 0 };
            match id {
                NETWORK | SIZE | PROFILE_MENU => {
                    g.text((14, shift, w - 54, h), &label, (16, FW_MEDIUM, ink), false);
                    g.line(&[(w - 29, 22), (w - 24, 27), (w - 19, 22)], 2, SOFT);
                }
                PAIR => {
                    g.text(
                        (8, shift, w - if enabled { 35 } else { 16 }, h),
                        &label,
                        (17, FW_SEMIBOLD, ink),
                        true,
                    );
                    if enabled {
                        g.line(&[(w - 43, 27), (w - 25, 27)], 2, INK);
                        g.line(&[(w - 32, 20), (w - 25, 27), (w - 32, 34)], 2, INK);
                    }
                }
                _ => g.text(
                    (3, shift, w - 6, h),
                    &label,
                    (if id >= RATE { 16 } else { 14 }, FW_SEMIBOLD, ink),
                    true,
                ),
            }
            if focus {
                g.line(&[(w / 2 - 7, h - 4), (w / 2 + 8, h - 4)], 2, FOCUS)
            }
        },
    );
}
