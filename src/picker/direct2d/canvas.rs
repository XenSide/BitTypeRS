use super::*;
use std::collections::HashMap;
use windows::{
    Win32::{
        Foundation::HWND as NativeHwnd,
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        },
    },
    core::{Result, w},
};
const INK: u32 = 0xeeeef0;
const MUTED: u32 = 0xc0c0c6;
const DIM: u32 = 0xa2a2ab;
const WARNING: u32 = 0xffb18a;

fn font(write: &IDWriteFactory, size: f32) -> Result<IDWriteTextFormat> {
    unsafe {
        write.CreateTextFormat(
            w!("Segoe UI"),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("en-us"),
        )
    }
}

/// Keep the measured layout for painting so wrapping and window height agree
/// even with explicit line breaks, fallback fonts or a change of monitor.
pub(super) struct Notice {
    pub window: usize,
    title: &'static str,
    text: IDWriteTextLayout,
    full: f32,
    offset: f32,
}
impl Notice {
    const LEFT: f32 = 46.;
    const WIDTH: f32 = WIDTH - Self::LEFT - 24.;
    const MAX: f32 = ROW * MAX_ROWS as f32;

    pub fn new(title: &'static str, message: &str) -> Result<Self> {
        unsafe {
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let font = font(&write, 14.)?;
            let text = write.CreateTextLayout(
                &message.encode_utf16().collect::<Vec<_>>(),
                &font,
                Self::WIDTH,
                65536.,
            )?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            text.GetMetrics(&mut metrics)?;
            Ok(Self {
                window: GetForegroundWindow() as usize,
                title,
                text,
                full: metrics.height.ceil(),
                offset: 0.,
            })
        }
    }
    pub fn height(&self) -> f32 {
        HEADER + self.full.min(Self::MAX) + 18. + FOOTER
    }
    pub fn scroll(&mut self, direction: f32) {
        self.offset = (self.offset + direction * ROW).clamp(0., (self.full - Self::MAX).max(0.));
    }
}
fn color(c: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((c >> 16) & 255) as f32 / 255.,
        g: ((c >> 8) & 255) as f32 / 255.,
        b: (c & 255) as f32 / 255.,
        a,
    }
}
// The point type comes from windows-numerics, which this crate doesn't name directly.
macro_rules! point {
    ($x:expr, $y:expr) => {{
        let mut p = D2D1_ELLIPSE::default().point;
        p.X = $x;
        p.Y = $y;
        p
    }};
}
fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}
pub(super) struct Canvas {
    write: IDWriteFactory,
    icons: HashMap<String, ID2D1Bitmap>,
    eye: ID2D1PathGeometry,
    sheen: ID2D1Bitmap,
    surface: ID2D1HwndRenderTarget,
    brush: ID2D1SolidColorBrush,
    small: IDWriteTextFormat,
    normal: IDWriteTextFormat,
    large: IDWriteTextFormat,
    pub size: D2D_SIZE_U,
    pub dpi: f32,
}
impl Canvas {
    pub fn new(hwnd: HWND, dpi: f32, size: D2D_SIZE_U) -> Result<Self> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let surface = d2d.CreateHwndRenderTarget(
                &D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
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
            // Almond outline of the reveal button, centred on (604, 27).
            let eye = d2d.CreatePathGeometry()?;
            let sink = eye.Open()?;
            sink.BeginFigure(point!(594., 27.), D2D1_FIGURE_BEGIN_HOLLOW);
            for (control, end) in [
                (point!(604., 17.), point!(614., 27.)),
                (point!(604., 37.), point!(594., 27.)),
            ] {
                sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                    point1: control,
                    point2: end,
                });
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            let single_line = |size| -> Result<IDWriteTextFormat> {
                let f = font(&write, size)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                Ok(f)
            };
            let sheen = sheen(&surface, dpi, size)?;
            surface.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            Ok(Self {
                write: write.clone(),
                icons: HashMap::new(),
                eye,
                sheen,
                dpi,
                surface,
                brush,
                small: single_line(12.5)?,
                normal: single_line(14.)?,
                large: single_line(18.)?,
                size,
            })
        }
    }
    pub fn resize(&mut self, dpi: f32, size: D2D_SIZE_U) -> Result<()> {
        unsafe {
            self.surface.Resize(&size)?;
            self.surface.SetDpi(dpi, dpi);
            if dpi != self.dpi || self.sheen.GetPixelSize().height < size.height {
                self.sheen = sheen(&self.surface, dpi, size)?;
            }
        }
        self.size = size;
        self.dpi = dpi;
        Ok(())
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

    fn measure(&self, s: &str, f: &IDWriteTextFormat) -> Result<f32> {
        unsafe {
            let layout = self.write.CreateTextLayout(
                &s.encode_utf16().collect::<Vec<_>>(),
                f,
                65536.,
                32.,
            )?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics)?;
            Ok(metrics.widthIncludingTrailingWhitespace)
        }
    }
    fn input(&self, edit: &mut Editor, unlock: bool, focused: bool) -> Result<()> {
        unsafe {
            // Magnifier and padlock are geometry, independent of symbol font coverage.
            let mut ellipse = D2D1_ELLIPSE::default();
            ellipse.point.X = 22.;
            ellipse.point.Y = 27.;
            ellipse.radiusX = if unlock { 5. } else { 7. };
            ellipse.radiusY = ellipse.radiusX;
            self.brush.SetColor(&color(MUTED, 1.));
            if unlock {
                ellipse.point.Y = 25.;
                self.surface.DrawEllipse(&ellipse, &self.brush, 1.65, None);
                self.box_at(rect(14., 26., 16., 12.), 3., MUTED, 1.);
                self.box_at(rect(21., 30., 2., 5.), 1., 0x28282a, 1.);
            } else {
                self.surface.DrawEllipse(&ellipse, &self.brush, 1.65, None);
                let mut a = ellipse.point;
                a.X += 5.;
                a.Y += 5.;
                let mut b = a;
                b.X += 5.;
                b.Y += 5.;
                self.surface.DrawLine(a, b, &self.brush, 1.8, None);
            }
            let area = rect(44., 14., if unlock { 540. } else { 436. }, 30.);
            let value = edit.display();
            let data = zeroize::Zeroizing::new(value.encode_utf16().collect::<Vec<_>>());
            let (a, b, caret) = edit.selection();
            self.large.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
            let layout = self
                .write
                .CreateTextLayout(&data, &self.large, 131072., 30.)?;
            let pos = |n: u32| -> Result<f32> {
                if data.is_empty() {
                    return Ok(0.);
                }
                let mut x = 0.;
                let mut y = 0.;
                let mut metrics = DWRITE_HIT_TEST_METRICS::default();
                layout.HitTestTextPosition(
                    n.min(data.len() as u32),
                    false,
                    &mut x,
                    &mut y,
                    &mut metrics,
                )?;
                Ok(x)
            };
            let (lo, hi, cursor) = (pos(a)?, pos(b)?, pos(caret)?);
            let width = area.right - area.left - 3.;
            edit.offset = edit.offset.clamp((cursor - width).max(0.), cursor.max(0.));
            let x = area.left - edit.offset;
            if value.is_empty() {
                self.text(
                    if unlock {
                        "Master password"
                    } else {
                        "Search logins…"
                    },
                    area,
                    &self.large,
                    DIM,
                    false,
                )?;
            }
            self.surface
                .PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_ALIASED);
            if a != b {
                self.box_at(rect(x + lo, 17., hi - lo, 24.), 2., 0x6593f0, 0.42);
            }
            let mut origin = ellipse.point;
            origin.X = x;
            origin.Y = area.top;
            self.brush.SetColor(&color(INK, 1.));
            self.surface
                .DrawTextLayout(origin, &layout, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            if focused && a == b {
                self.box_at(rect(x + cursor, 18., 1.4, 22.), 0., INK, 0.95);
            }
            self.surface.PopAxisAlignedClip();
            edit.layout = Some(layout);
            Ok(())
        }
    }
    /// Eye while hidden, crossed eye while the password shows, like Bitwarden's toggle.
    fn eye(&self, shown: bool, hover: bool) {
        if hover {
            self.box_at(rect(588., 12., 32., 30.), 7., 0xffffff, 0.06)
        }
        let pupil = D2D1_ELLIPSE {
            point: point!(604., 27.),
            radiusX: 2.6,
            radiusY: 2.6,
        };
        unsafe {
            self.brush
                .SetColor(&color(if shown { INK } else { MUTED }, 1.));
            self.surface.DrawGeometry(&self.eye, &self.brush, 1.6, None);
            self.surface.FillEllipse(&pupil, &self.brush);
            if shown {
                self.surface
                    .DrawLine(point!(596., 19.), point!(612., 35.), &self.brush, 1.6, None);
            }
        }
    }
    fn icon(&mut self, v: &View, i: usize, tile: D2D_RECT_F) -> Result<()> {
        let e = &v.entries[i];
        if let Some(host) = e.host.as_deref() {
            if !self.icons.contains_key(host)
                && let Some(img) = v.icons.get(host)
            {
                let size = D2D_SIZE_U {
                    width: img.width(),
                    height: img.height(),
                };
                // Bake the rounded tile and premultiply once per downloaded image.
                let pixels = tile_pixels(&img);
                let props = D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.,
                    dpiY: 96.,
                };
                if let Ok(bmp) = unsafe {
                    self.surface.CreateBitmap(
                        size,
                        Some(pixels.as_ptr().cast()),
                        size.width * 4,
                        &props,
                    )
                } {
                    if self.icons.len() >= 256 {
                        self.icons.clear()
                    }
                    self.icons.insert(host.to_owned(), bmp);
                }
            }
            if let Some(bmp) = self.icons.get(host) {
                unsafe {
                    self.surface.DrawBitmap(
                        bmp,
                        Some(&tile),
                        1.,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    )
                };
                return Ok(());
            }
        }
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
        self.text(&letter, tile, &self.small, INK, true)
    }
    fn rows(&mut self, v: &View, ui: &Layout) -> Result<()> {
        if ui.hover == Hit::Scope {
            self.box_at(rect(485., 14., 144., 30.), 7., 0xffffff, 0.06)
        }
        self.text(
            if v.all { "Matches only" } else { "All logins" },
            rect(486., 0., 86., HEADER),
            &self.small,
            MUTED,
            true,
        )?;
        self.chip(576., HEADER / 2., "Ctrl F")?;
        let title = if v.all {
            "All logins".to_owned()
        } else {
            format!("Matches for “{}”", v.aim.title)
        };
        self.text(
            &title,
            rect(20., HEADER, 525., SECTION),
            &self.small,
            DIM,
            false,
        )?;
        let count = ui.list.len().to_string();
        let width = self.measure(&count, &self.small)?.ceil() + 2.;
        self.text(
            &count,
            rect(622. - width, HEADER, width, SECTION),
            &self.small,
            DIM,
            false,
        )?;
        if ui.list.is_empty() {
            self.text(
                if v.loading {
                    "Unlocking vault…"
                } else {
                    "No matching logins"
                },
                rect(20., HEADER + SECTION, 600., ROW),
                &self.normal,
                MUTED,
                true,
            )?;
        }
        for (row, &i) in ui.list.iter().skip(ui.offset).take(MAX_ROWS).enumerate() {
            let e = &v.entries[i];
            let y = HEADER + SECTION + row as f32 * ROW;
            let selected = ui.offset + row == v.selected;
            if selected || ui.hover == Hit::Row(ui.offset + row) {
                self.box_at(
                    rect(8., y + 1., 624., ROW - 2.),
                    7.,
                    0xffffff,
                    if selected { 0.105 } else { 0.048 },
                );
            }
            self.icon(v, i, rect(17., y + 8., 22., 22.))?;
            let kind = e
                .host
                .as_deref()
                .or_else(|| (!e.folder.is_empty()).then_some(e.folder.as_str()))
                .unwrap_or("App");
            let right = (self.measure(kind, &self.small)?.ceil() + 2.).min(156.);
            let label =
                (self.measure(&e.name, &self.normal)?.ceil() + 1.).min((552. - right) * 0.55);
            self.text(&e.name, rect(50., y, label, ROW), &self.normal, INK, false)?;
            self.text(
                &e.user,
                rect(60. + label, y, 548. - right - label, ROW),
                &self.small,
                MUTED,
                false,
            )?;
            self.text(
                kind,
                rect(622. - right, y, right, ROW),
                &self.small,
                DIM,
                false,
            )?;
        }
        if ui.list.len() > MAX_ROWS {
            let unit = ROW * MAX_ROWS as f32 / ui.list.len() as f32;
            let track = ROW * MAX_ROWS as f32;
            let thumb = (unit * MAX_ROWS as f32).max(14.);
            let y = HEADER
                + SECTION
                + (track - thumb) * ui.offset as f32 / (ui.list.len() - MAX_ROWS) as f32;
            self.box_at(rect(634., y, 3., thumb), 1.5, 0xffffff, 0.21);
        }
        Ok(())
    }
    fn warning_icon(&self) {
        unsafe {
            self.brush.SetColor(&color(WARNING, 1.));
            let ring = D2D1_ELLIPSE {
                point: point!(25., 30.),
                radiusX: 9.,
                radiusY: 9.,
            };
            self.surface.DrawEllipse(&ring, &self.brush, 1.6, None);
            self.box_at(rect(24., 24.5, 2., 7.), 1., WARNING, 1.);
            self.box_at(rect(23.8, 33., 2.4, 2.4), 1.2, WARNING, 1.);
        }
    }
    fn shortcut(&self, r: &Recorder, focused: bool) -> Result<()> {
        let name = r.kind.name();
        let (heading, x, hint) = if r.retrying() {
            self.warning_icon();
            (
                format!("{name} shortcut is already in use"),
                46.,
                "Press a new combination or leave BitTypeRS in the tray to retry automatically.",
            )
        } else {
            (
                format!("Change {name} shortcut"),
                20.,
                "Press a combination with Ctrl, Alt or Win, then save it.",
            )
        };
        self.text(
            &heading,
            rect(x, 15., WIDTH - x - 20., 30.),
            &self.large,
            INK,
            false,
        )?;
        self.text(
            r.error.unwrap_or(hint),
            rect(20., 48., 600., 26.),
            &self.normal,
            if r.error.is_some() { WARNING } else { MUTED },
            false,
        )?;
        self.box_at(rect(18., 86., 604., 52.), 8., 0xffffff, 0.07);
        if focused {
            self.box_at(
                rect(26., 136., 588., 2.),
                1.,
                if r.error.is_some() { WARNING } else { 0x8db6ff },
                0.95,
            );
        }
        let mut x = 30.;
        for key in r.candidate.parts() {
            let width = (self.measure(&key, &self.normal)? + 22.).max(32.);
            let tile = rect(x, 97., width, 30.);
            self.box_at(tile, 6., 0xffffff, 0.10);
            self.text(&key, tile, &self.normal, INK, true)?;
            x += width + 6.;
        }
        self.text(
            "Press keys",
            rect(516., 86., 106., 52.),
            &self.small,
            MUTED,
            true,
        )
    }
    fn notice(&self, n: &Notice) -> Result<()> {
        let left = Notice::LEFT;
        let visible = n.full.min(Notice::MAX);
        self.warning_icon();
        unsafe {
            self.text(
                n.title,
                rect(left, 15., Notice::WIDTH, 30.),
                &self.large,
                INK,
                false,
            )?;
            self.surface.PushAxisAlignedClip(
                &rect(left, HEADER - 6., Notice::WIDTH, visible),
                D2D1_ANTIALIAS_MODE_ALIASED,
            );
            self.brush.SetColor(&color(MUTED, 1.));
            self.surface.DrawTextLayout(
                point!(left, HEADER - 6. - n.offset),
                &n.text,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
            self.surface.PopAxisAlignedClip();
        }
        if n.full > visible {
            let thumb = (visible * visible / n.full).max(14.);
            let y = HEADER - 6. + (visible - thumb) * n.offset / (n.full - visible);
            self.box_at(rect(634., y, 3., thumb), 1.5, 0xffffff, 0.21);
        }
        Ok(())
    }
    fn content(
        &mut self,
        panel: &Panel,
        ui: &Layout,
        edit: Option<&mut Editor>,
        focused: bool,
    ) -> Result<()> {
        let h = ui.height;
        self.box_at(rect(0., h - FOOTER, WIDTH, 1.), 0., 0xffffff, 0.085);
        if let Some(edit) = edit {
            self.box_at(rect(0., HEADER, WIDTH, 1.), 0., 0xffffff, 0.085);
            self.input(edit, matches!(panel, Panel::Unlock(_)), focused)?;
            if let Panel::Unlock(_) = panel {
                self.eye(edit.reveal || edit.peek, ui.hover == Hit::Eye)
            }
        }
        let mut footer = match panel {
            Panel::Shortcut(r) => {
                self.shortcut(r, focused)?;
                if r.kind.active() {
                    format!("Current shortcut  ·  {}", r.kind.shortcut())
                } else {
                    format!("Retrying {} every 5 min", r.kind.shortcut())
                }
            }
            Panel::Notice(n) => {
                self.notice(n)?;
                "BitTypeRS".into()
            }
            Panel::Picker(v) => {
                self.rows(v, ui)?;
                format!("Types into {}", v.aim.exe)
            }
            Panel::Unlock(ask) => {
                let (message, tone) = if ask.problem.is_empty() {
                    (format!("Unlock BitTypeRS for {}", ask.email), MUTED)
                } else {
                    (ask.problem.clone(), WARNING)
                };
                self.text(
                    &message,
                    rect(20., HEADER, 600., SECTION),
                    &self.small,
                    tone,
                    false,
                )?;
                ask.server.clone()
            }
        };
        let cy = h - FOOTER / 2.;
        if let Some(last) = ui.buttons.last() {
            self.box_at(
                rect(last.x - 3., cy - 17., WIDTH - last.x - 6., 34.),
                9.,
                0xffffff,
                0.055,
            );
        }
        for btn in &ui.buttons {
            if ui.hover == Hit::Action(btn.action) {
                self.box_at(rect(btn.x, cy - 15., btn.width, 30.), 6., 0xffffff, 0.085);
            }
            if btn.x + btn.width < WIDTH - 13. {
                self.box_at(
                    rect(btn.x + btn.width, cy - 9., 1., 18.),
                    0.,
                    0xffffff,
                    0.10,
                )
            }
            self.text(
                btn.label,
                rect(btn.x, cy - 16., btn.width - 56., 32.),
                &self.small,
                if btn.primary { INK } else { MUTED },
                true,
            )?;
            self.chip(btn.x + btn.width - 53., cy, btn.key)?;
        }
        let mut width = ui.buttons.last().map_or(WIDTH - 16., |b| b.x - 12.) - 16.;
        if let Panel::Picker(v) = panel {
            if ui.hover == Hit::Target {
                footer = format!("{} · {}", v.aim.exe, v.aim.title);
            }
            if ui.hover == Hit::Action(Action::Default)
                && let Some(&i) = ui.list.get(v.selected)
            {
                footer = v.entries[i].template.clone();
            }
            if matches!(ui.hover, Hit::Target | Hit::Action(Action::Default)) {
                width = WIDTH - 32.;
                self.box_at(
                    rect(8., h - FOOTER - 32., WIDTH - 16., 30.),
                    6.,
                    0x202126,
                    0.99,
                );
                self.text(
                    &footer,
                    rect(16., h - FOOTER - 32., width, 30.),
                    &self.small,
                    INK,
                    false,
                )?;
                width = ui.buttons.last().map_or(WIDTH - 16., |b| b.x - 12.) - 16.;
                footer = format!("Types into {}", v.aim.exe);
            }
        }
        self.text(
            &footer,
            rect(16., h - FOOTER, width, FOOTER),
            &self.small,
            DIM,
            false,
        )
    }
    pub fn paint(
        &mut self,
        panel: &Panel,
        ui: &Layout,
        edit: Option<&mut Editor>,
        focused: bool,
        glass: bool,
    ) -> Result<()> {
        unsafe {
            self.surface.BeginDraw();
            self.surface
                .Clear(Some(&color(0x121215, if glass { 0.56 } else { 1. })));
            self.surface.DrawBitmap(
                &self.sheen,
                None,
                1.,
                D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                None,
            );
        }
        let result = self.content(panel, ui, edit, focused);
        unsafe { self.surface.EndDraw(None, None) }?;
        result
    }
}
pub(super) fn pixels(dpi: f32, h: f32) -> D2D_SIZE_U {
    D2D_SIZE_U {
        width: (WIDTH * dpi / 96.).round() as u32,
        height: (h * dpi / 96.).round() as u32,
    }
}
/// Diagonal white sheen, 7% at the top left fading out by (400, 240) DIPs.
/// Baked with dither: as a gradient brush it spans ~17 levels of 8-bit alpha
/// over ~500 px and shows as visible bands on the dark background.
fn sheen_pixels(dpi: f32, size: D2D_SIZE_U) -> Vec<u8> {
    let scale = 96. / dpi;
    let mut out = Vec::with_capacity((size.width * size.height * 4) as usize);
    for y in 0..size.height {
        for x in 0..size.width {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let t = ((px * 400. + py * 240.) * scale / 217_600.).clamp(0., 1.);
            // Interleaved gradient noise: even per-pixel threshold, no visible pattern.
            let noise =
                (52.982_918 * (0.067_110_56 * x as f32 + 0.005_837_15 * y as f32).fract()).fract();
            let v = (255. * 0.07 * (1. - t) + noise).floor() as u8;
            out.extend([v; 4]);
        }
    }
    out
}
/// Baked at the tallest panel so search resizes reuse it; the target clips the rest.
fn sheen(surface: &ID2D1HwndRenderTarget, dpi: f32, size: D2D_SIZE_U) -> Result<ID2D1Bitmap> {
    let size = D2D_SIZE_U {
        height: size.height.max(pixels(dpi, height(MAX_ROWS)).height),
        ..size
    };
    let pixels = sheen_pixels(dpi, size);
    unsafe {
        surface.CreateBitmap(
            size,
            Some(pixels.as_ptr().cast()),
            size.width * 4,
            &D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi,
                dpiY: dpi,
            },
        )
    }
}
fn tile_pixels(img: &image::RgbaImage) -> Vec<u8> {
    let mut out = Vec::with_capacity(img.as_raw().len());
    let (w, h) = (img.width() as f32, img.height() as f32);
    let r = w.min(h) * 0.22;
    for (x, y, p) in img.enumerate_pixels() {
        let dx = ((x as f32 + 0.5 - w / 2.).abs() - w / 2. + r).max(0.);
        let dy = ((y as f32 + 0.5 - h / 2.).abs() - h / 2. + r).max(0.);
        let a = (r + 0.5 - dx.hypot(dy)).clamp(0., 1.);
        for c in [p[2], p[1], p[0]] {
            out.push(((255. - (255. - c as f32) * p[3] as f32 / 255.) * a).round() as u8)
        }
        out.push((255. * a).round() as u8);
    }
    out
}
#[test]
fn long_notices_scroll_within_the_visible_area() {
    let mut n = Notice::new("Error", &"Long message\n".repeat(50)).unwrap();
    assert!(n.height() <= height(MAX_ROWS));
    n.scroll(1.);
    assert_eq!(n.offset, ROW);
    n.scroll(100.);
    assert_eq!(n.offset, n.full - Notice::MAX);
    n.scroll(-100.);
    assert_eq!(n.offset, 0.);
}

#[test]
fn rounded_tiles_use_premultiplied_bgra() {
    let img = image::RgbaImage::from_pixel(32, 32, image::Rgba([255, 0, 0, 255]));
    let pixels = tile_pixels(&img);
    assert_eq!(&pixels[..4], &[0, 0, 0, 0]);
    assert_eq!(&pixels[2112..2116], &[0, 0, 255, 255]);
}

#[test]
fn sheen_dither_averages_to_the_gradient() {
    let size = D2D_SIZE_U {
        width: 960,
        height: 240,
    };
    let px = sheen_pixels(144., size);
    let at = |x: u32, y: u32| px[((y * size.width + x) * 4) as usize] as f32;
    // 16x16 blocks average to the exact gradient, within a tenth of a level.
    for bx in [0, 200, 400, 560] {
        let mean = (0..16)
            .flat_map(|y| (0..16).map(move |x| (bx + x, 100 + y)))
            .map(|(x, y)| at(x, y))
            .sum::<f32>()
            / 256.;
        let t = (((bx as f32 + 8.) * 400. + 108. * 240.) / 1.5 / 217_600.).clamp(0., 1.);
        assert!((mean - 255. * 0.07 * (1. - t)).abs() < 0.1, "{bx}: {mean}");
    }
    assert_eq!(at(959, 239), 0.);
    assert!(px.chunks(4).all(|p| p[0] == p[3] && p[0] <= 18));
}
