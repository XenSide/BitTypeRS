//! Experimental Win32 picker. DirectWrite handles text, D2D owns the HWND surface.
use super::{FOOTER, HEADER, MAX_ROWS, ROW, SECTION, View, WIDTH, bench, height, win};
use std::ptr::{null, null_mut};
use windows::{
    Win32::{
        Foundation::HWND as NativeHwnd,
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        },
    },
    core::{Error, Result, w},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::ValidateRect,
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const INK: u32 = 0xeeeef0;
const MUTED: u32 = 0xaaaaae;
const DIM: u32 = 0x919195;
const CHIPS: [(&str, &str, f32, Option<&str>); 4] = [
    ("User", "Ctrl 1", 100., Some("{USERNAME}")),
    ("Password", "Ctrl 2", 128., Some("{PASSWORD}")),
    ("TOTP", "Ctrl 3", 102., Some("{TOTP}")),
    ("Type", "Enter", 100., None),
];
fn color(c: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((c >> 16) & 255) as f32 / 255.,
        g: ((c >> 8) & 255) as f32 / 255.,
        b: (c & 255) as f32 / 255.,
        a,
    }
}
fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}
struct Canvas {
    surface: ID2D1HwndRenderTarget,
    brush: ID2D1SolidColorBrush,
    small: IDWriteTextFormat,
    normal: IDWriteTextFormat,
    large: IDWriteTextFormat,
    size: D2D_SIZE_U,
}
impl Canvas {
    fn new(hwnd: HWND, dpi: f32, size: D2D_SIZE_U) -> Result<Self> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let surface = d2d.CreateHwndRenderTarget(
                &D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: if std::env::var_os("BITTYPERS_D2D_DEFAULT").is_none() {
                        D2D1_RENDER_TARGET_TYPE_SOFTWARE
                    } else {
                        D2D1_RENDER_TARGET_TYPE_DEFAULT
                    },
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: dpi,
                    dpiY: dpi,
                    ..Default::default()
                },
                &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd: NativeHwnd(hwnd),
                    pixelSize: size,
                    presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY,
                },
            )?;
            let brush = surface.CreateSolidColorBrush(&color(INK, 1.), None)?;
            let font = |size| -> Result<IDWriteTextFormat> {
                let f = write.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-us"),
                )?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                Ok(f)
            };
            Ok(Self {
                surface,
                brush,
                small: font(12.5)?,
                normal: font(14.)?,
                large: font(18.)?,
                size,
            })
        }
    }
    fn box_at(&self, r: D2D_RECT_F, radius: f32, c: u32, alpha: f32) {
        unsafe {
            self.brush.SetColor(&color(c, alpha));
            self.surface.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: radius,
                    radiusY: radius,
                },
                &self.brush,
            );
        }
    }
    fn text(
        &self,
        value: &str,
        r: D2D_RECT_F,
        font: &IDWriteTextFormat,
        c: u32,
        center: bool,
    ) -> Result<()> {
        unsafe {
            font.SetTextAlignment(if center {
                DWRITE_TEXT_ALIGNMENT_CENTER
            } else {
                DWRITE_TEXT_ALIGNMENT_LEADING
            })?;
            self.brush.SetColor(&color(c, 1.));
            self.surface.DrawText(
                &value.encode_utf16().collect::<Vec<_>>(),
                font,
                &r,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            Ok(())
        }
    }
    fn chip(&self, x: f32, y: f32, key: &str) -> Result<()> {
        let r = rect(x, y - 10., 46., 20.);
        self.box_at(r, 5., 0xffffff, 0.085);
        self.text(key, r, &self.small, INK, true)
    }
    fn paint(&mut self, v: &View<'_>, list: &[usize], offset: usize) -> Result<()> {
        let h = v.current_height;
        unsafe {
            self.surface.BeginDraw();
            self.surface
                .Clear(Some(&color(0x171719, if v.glass { 0.78 } else { 1. })));
        }
        let search = if v.query.is_empty() {
            "Search logins…"
        } else {
            &v.query
        };
        self.text("⌕", rect(10., 0., 30., HEADER), &self.large, MUTED, true)?;
        self.text(
            search,
            rect(44., 0., 435., HEADER),
            &self.large,
            if v.query.is_empty() { DIM } else { INK },
            false,
        )?;
        self.text(
            if v.all { "Matches" } else { "All logins" },
            rect(486., 0., 80., HEADER),
            &self.small,
            MUTED,
            true,
        )?;
        self.chip(576., HEADER / 2., "Ctrl F")?;
        for y in [HEADER, h - FOOTER] {
            self.box_at(rect(0., y, WIDTH, 1.), 0., 0xffffff, 0.08)
        }
        let section = if v.all {
            "All logins".to_owned()
        } else {
            format!("Matches for “{}”", v.aim.title)
        };
        self.text(
            &section,
            rect(20., HEADER, 525., SECTION),
            &self.small,
            DIM,
            false,
        )?;
        self.text(
            &list.len().to_string(),
            rect(575., HEADER, 60., SECTION),
            &self.small,
            DIM,
            true,
        )?;
        if list.is_empty() {
            self.text(
                if v.loading {
                    "Unlocking vault…"
                } else {
                    "No matches"
                },
                rect(20., HEADER + SECTION, 600., ROW),
                &self.normal,
                MUTED,
                false,
            )?;
        }
        for (row, &i) in list.iter().skip(offset).take(MAX_ROWS).enumerate() {
            let e = &v.entries[i];
            let y = HEADER + SECTION + row as f32 * ROW;
            if offset + row == v.selected {
                self.box_at(rect(8., y + 1., 624., ROW - 2.), 7., 0xffffff, 0.095);
            }
            let tile = rect(17., y + 8., 22., 22.);
            let palette = [0x626bd2, 0x238f93, 0xc1653f, 0x875fc7, 0x357bc3, 0xb74d7a];
            let hash = e
                .name
                .bytes()
                .fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize));
            self.box_at(tile, 5., palette[hash % palette.len()], 1.);
            let letter = e
                .name
                .chars()
                .find(|c| c.is_alphanumeric())
                .unwrap_or('?')
                .to_uppercase()
                .to_string();
            self.text(&letter, tile, &self.small, INK, true)?;
            self.text(&e.name, rect(50., y, 164., ROW), &self.normal, INK, false)?;
            self.text(&e.user, rect(224., y, 238., ROW), &self.small, MUTED, false)?;
            self.text(
                e.host.as_deref().unwrap_or(&e.folder),
                rect(478., y, 146., ROW),
                &self.small,
                DIM,
                false,
            )?;
        }
        self.text(
            &format!("Types into {}", v.aim.exe),
            rect(16., h - FOOTER, 174., FOOTER),
            &self.small,
            DIM,
            false,
        )?;
        if let Some(&idx) = list.get(v.selected) {
            let mut x = WIDTH - 12.;
            let cy = h - FOOTER / 2.;
            for (label, key, width, field) in CHIPS.into_iter().rev() {
                if !enabled(v, idx, field) {
                    continue;
                }
                x -= width;
                self.box_at(rect(x + 1., cy - 16., width - 2., 32.), 6., 0xffffff, 0.045);
                self.text(
                    label,
                    rect(x, cy - 16., width - 56., 32.),
                    &self.small,
                    if field.is_none() { INK } else { MUTED },
                    true,
                )?;
                self.chip(x + width - 53., cy, key)?;
            }
        }
        unsafe { self.surface.EndDraw(None, None) }
    }
}
fn enabled(v: &View<'_>, idx: usize, field: Option<&str>) -> bool {
    match field {
        Some("{TOTP}") => v.entries[idx].totp,
        Some("{USERNAME}") => !v.entries[idx].user.is_empty(),
        _ => true,
    }
}
fn pixels(dpi: f32, h: f32) -> D2D_SIZE_U {
    D2D_SIZE_U {
        width: (WIDTH * dpi / 96.).round() as u32,
        height: (h * dpi / 96.).round() as u32,
    }
}
unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    unsafe {
        match msg {
            WM_ERASEBKGND => 1,
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
pub fn run(mut v: View<'_>) -> Result<()> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: GetModuleHandleW(null()),
            lpszClassName: w!("BitTypeRS.Direct2D").as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(Error::from_thread());
        }
        let flags = WS_EX_TOPMOST
            | WS_EX_TOOLWINDOW
            | if bench::active() {
                WS_EX_NOACTIVATE | WS_EX_TRANSPARENT
            } else {
                0
            };
        let hwnd = CreateWindowExW(
            flags,
            class.lpszClassName,
            w!("BitTypeRS").as_ptr(),
            WS_POPUP,
            0,
            0,
            WIDTH as i32,
            v.current_height as i32,
            null_mut(),
            null_mut(),
            class.hInstance,
            null(),
        );
        if hwnd.is_null() {
            return Err(Error::from_thread());
        }
        v.hwnd = hwnd;
        if bench::active() {
            bench::guard(hwnd)
        } else {
            win::center(hwnd, v.aim.window as HWND, height(MAX_ROWS))
        }
        let margins = windows_sys::Win32::UI::Controls::MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        v.glass = win::style_popup(hwnd)
            && windows_sys::Win32::Graphics::Dwm::DwmExtendFrameIntoClientArea(hwnd, &margins) == 0;
        v.inbox.lock().unwrap().hwnd = hwnd as usize;
        let dpi = GetDpiForWindow(hwnd) as f32;
        let mut canvas = Canvas::new(hwnd, dpi, pixels(dpi, v.current_height))?;
        let mut opening = true;
        let mut redraw = true;
        let mut list = Vec::new();
        let mut offset = 0;
        let mut pending_utf16 = None;
        let mut samples = 0;
        let stress = bench::active() && std::env::var_os("BITTYPERS_BENCH_STRESS").is_some();
        loop {
            let Ok(changed) = v.receive() else { break };
            if changed {
                v.parked = false;
                pending_utf16 = None;
                opening = true;
                redraw = true;
            }
            if redraw && !v.parked {
                if bench::active() && v.aim.seq == 1 {
                    v.selected = 2
                }
                list = v.visible();
                v.selected = v.selected.min(list.len().saturating_sub(1));
                offset = v
                    .selected
                    .saturating_sub(MAX_ROWS / 2)
                    .min(list.len().saturating_sub(MAX_ROWS));
                v.current_height = height(list.len());
                if opening {
                    if bench::active() {
                        bench::place(hwnd)
                    } else {
                        win::center(hwnd, v.aim.window as HWND, height(MAX_ROWS))
                    }
                }
                let dpi = GetDpiForWindow(hwnd) as f32;
                let size = pixels(dpi, v.current_height);
                if opening || size != canvas.size {
                    SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        size.width as i32,
                        size.height as i32,
                        SWP_NOACTIVATE | SWP_NOMOVE,
                    );
                    canvas.surface.SetDpi(dpi, dpi);
                    canvas.surface.Resize(&size)?;
                    canvas.size = size;
                }
                canvas.paint(&v, &list, offset)?;
                if opening {
                    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    if bench::active() {
                        bench::presented(hwnd, v.aim.seq);
                        if stress && v.aim.seq == 1 {
                            SetTimer(hwnd, 2, 4000, None);
                        } else {
                            SetTimer(hwnd, 1, 300, None);
                        }
                    } else {
                        SetForegroundWindow(hwnd);
                    }
                }
                opening = false;
                redraw = false;
            }
            let mut m = MSG::default();
            if GetMessageW(&mut m, null_mut(), 0, 0) <= 0 {
                break;
            }
            if m.hwnd != hwnd {
                TranslateMessage(&m);
                DispatchMessageW(&m);
                continue;
            }
            if m.message == WM_PAINT {
                ValidateRect(hwnd, null());
                redraw = true;
                continue;
            }
            if stress && m.message == WM_TIMER && m.wParam == 2 {
                if samples == 0 {
                    eprintln!("stress start");
                    SetTimer(hwnd, 2, 40, None);
                }
                if samples == 40 {
                    KillTimer(hwnd, 2);
                    eprintln!("stress done");
                    SetTimer(hwnd, 1, 300, None);
                } else {
                    if samples % 2 == 0 {
                        v.query.push('w');
                    } else {
                        v.query.clear();
                    }
                    samples += 1;
                    redraw = true;
                }
                continue;
            }
            if bench::active() && m.message == WM_TIMER && m.wParam == 1 {
                KillTimer(hwnd, 1);
                let field = if v.aim.seq == 1 {
                    "{USERNAME}"
                } else {
                    "{PASSWORD}"
                };
                v.submit(list[v.selected], Some(field));
                continue;
            }
            if !v.parked && !bench::active() && GetForegroundWindow() == hwnd {
                match m.message {
                    WM_KEYDOWN => {
                        let key = m.wParam as u16;
                        let ctrl = win::pressed(VK_CONTROL);
                        match key {
                            VK_ESCAPE if v.query.is_empty() => break,
                            VK_ESCAPE => {
                                v.query.clear();
                                v.selected = 0;
                            }
                            VK_BACK => {
                                v.query.pop();
                                v.selected = 0;
                            }
                            VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT => {
                                v.selected = v.selected.saturating_add_signed(match key {
                                    VK_UP => -1,
                                    VK_DOWN => 1,
                                    VK_PRIOR => -5,
                                    _ => 5,
                                })
                            }
                            0x46 if ctrl => v.toggle(),
                            VK_RETURN | 0x31..=0x34 if key == VK_RETURN || ctrl => {
                                let field = match key {
                                    0x31 => Some("{USERNAME}"),
                                    0x32 => Some("{PASSWORD}"),
                                    0x33 => Some("{TOTP}"),
                                    0x34 => Some("{URL}"),
                                    _ => None,
                                };
                                if let Some(&i) = list.get(v.selected) {
                                    v.submit(i, field)
                                }
                            }
                            _ => {
                                TranslateMessage(&m);
                                DispatchMessageW(&m);
                                continue;
                            }
                        }
                        redraw = true;
                        continue;
                    }
                    WM_CHAR => {
                        let c = m.wParam as u16;
                        if (0xd800..=0xdbff).contains(&c) {
                            pending_utf16 = Some(c);
                            continue;
                        }
                        for ch in char::decode_utf16(pending_utf16.take().into_iter().chain([c]))
                            .flatten()
                            .filter(|ch| !ch.is_control())
                        {
                            v.query.push(ch);
                            v.selected = 0;
                        }
                        redraw = true;
                        continue;
                    }
                    WM_MOUSEWHEEL => {
                        v.selected =
                            v.selected
                                .saturating_add_signed(if (m.wParam >> 16) as i16 > 0 {
                                    -1
                                } else {
                                    1
                                });
                        redraw = true;
                        continue;
                    }
                    WM_LBUTTONDOWN => {
                        let scale = 96. / GetDpiForWindow(hwnd) as f32;
                        let x = m.lParam as i16 as f32 * scale;
                        let y = (m.lParam >> 16) as i16 as f32 * scale;
                        if y < HEADER && x >= 480. {
                            v.toggle()
                        } else if y < HEADER + SECTION {
                            SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, 0);
                        } else if y < v.current_height - FOOTER {
                            v.selected = offset + ((y - HEADER - SECTION) / ROW) as usize;
                        } else if let Some(&i) = list.get(v.selected) {
                            let mut right = WIDTH - 12.;
                            for (_, _, width, field) in CHIPS.into_iter().rev() {
                                if !enabled(&v, i, field) {
                                    continue;
                                }
                                if (right - width..right).contains(&x) {
                                    v.submit(i, field);
                                    break;
                                }
                                right -= width;
                            }
                        }
                        redraw = true;
                        continue;
                    }
                    _ => {}
                }
            }
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        DestroyWindow(hwnd);
        Ok(())
    }
}
