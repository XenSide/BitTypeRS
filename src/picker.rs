//! The picker runs in a child process (`bittypers --picker`). The OpenGL driver keeps
//! about 100 MB after the first window, and only a process exit gives it back. The parent
//! writes JSON lines to stdin (the logins once, then each target) and reads each choice as soon as the window hides.
use crate::{
    bench,
    icons::{Icons, Textures},
    matching, tray,
    vault::Entry,
    win::{self, Target},
};
use eframe::egui::{self, Color32 as Color, Key, Modifiers, RichText, ViewportCommand};
use egui::{FontId, Painter, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Arc, Mutex},
};
use windows_sys::Win32::{
    Foundation::HWND,
    System::Threading::CREATE_NO_WINDOW,
    UI::WindowsAndMessaging::{AllowSetForegroundWindow, PostMessageW, SetForegroundWindow, ShowWindow, WM_PAINT, SW_HIDE, SW_SHOWNOACTIVATE},
};

#[cfg(feature = "direct2d")]
mod direct2d;

pub(crate) const WIDTH: f32 = 640.;
pub(crate) const HEADER: f32 = 58.;
pub(crate) const SECTION: f32 = 30.;
const ROW: f32 = 38.;
pub(crate) const FOOTER: f32 = 50.;
const MAX_ROWS: usize = 8;
pub(crate) const INK: Color = Color::from_rgb(238, 238, 240);
pub(crate) const MUTED: Color = Color::from_rgb(158, 158, 163);
pub(crate) const DIM: Color = Color::from_rgb(118, 118, 124);
pub(crate) const HAIRLINE: Color = Color::from_rgba_premultiplied(18, 18, 18, 18);

fn height(count: usize) -> f32 {
    HEADER + SECTION + ROW * count.clamp(1, MAX_ROWS) as f32 + FOOTER
}

// The last login used here comes first, from the full vault if it is not among the matches.
// Aim::new decides whether "here" still holds; see Recent.
fn initial_scope(matches: &[usize], previous: Option<usize>, total: usize) -> (bool, usize) {
    if let Some(idx) = previous.filter(|&idx| idx < total) {
        return match matches.iter().position(|&i| i == idx) {
            Some(row) => (false, row),
            None => (true, idx),
        };
    }
    (matches.is_empty(), 0)
}

/// The login last typed into a program, with the logins that matched its window then.
/// A browser on another site matches other logins, so the memory only applies while the
/// matches are the same or include the remembered login.
pub type Recent = HashMap<String, (String, Vec<String>)>;

/// Where to type: shown in the footer, and its window decides the monitor.
#[derive(Clone, Serialize, Deserialize)]
pub struct Aim {
    title: String,
    exe: String,
    window: usize,
    matches: Vec<usize>,
    previous: Option<usize>,
    /// Ties a pick to the target it was made for; a retarget in flight makes it stale.
    seq: u64,
}
impl Aim {
    pub fn new(entries: &[Entry], target: &Target, recent: &Recent, seq: u64) -> Self {
        let matches = matching::Window::new(&target.title, &target.exe).ranked(entries);
        let ids: Vec<&String> = matches.iter().map(|&i| &entries[i].id).collect();
        let previous = recent
            .get(&target.exe.to_lowercase())
            .filter(|(id, then)| ids.contains(&id) || then.iter().eq(ids.iter().copied()))
            .and_then(|(id, _)| entries.iter().position(|e| &e.id == id));
        Self {
            seq,
            title: target.title.clone(),
            exe: target.exe.clone(),
            window: target.window as usize,
            matches,
            previous,
        }
    }
}
#[derive(Serialize, Deserialize)]
struct Init {
    entries: Vec<Entry>,
    icons: String,
    /// The vault is still being listed; the logins follow in an Update.
    loading: bool,
}
/// Later lines to the picker: a new target, a new list of logins, or both.
#[derive(Serialize, Deserialize)]
struct Update {
    entries: Option<Vec<Entry>>,
    aim: Option<Aim>,
}
/// The pick names the login by id: the parent's list may have been refreshed since.
#[derive(Serialize, Deserialize)]
struct Pick {
    id: String,
    template: String,
    seq: u64,
}

/// The parent's handle on an open picker. Dropping it closes the window.
pub struct Picker {
    child: Child,
    stdin: ChildStdin,
    choice: Arc<Mutex<Option<(String, String, u64)>>>,
}
impl Picker {
    pub fn open(entries: &[Entry], loading: bool, icons: String, aim: &Aim, notify: HWND) -> Result<Self, String> {
        let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
            .arg(if bench::active() { "--picker-secondary" } else { "--picker" })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(if bench::active() { Stdio::inherit() } else { Stdio::null() })
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Could not start the picker: {e}"))?;
        // The hotkey gave this process the right to activate a window; pass it on.
        unsafe { AllowSetForegroundWindow(child.id()) };
        let stdout = child.stdout.take().unwrap();
        let choice = Arc::new(Mutex::new(None));
        let slot = choice.clone();
        let notify = notify as usize;
        let pid = child.id();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(p) = serde_json::from_str::<Pick>(&line) {
                    *slot.lock().unwrap() = Some((p.id, p.template, p.seq));
                    unsafe { PostMessageW(notify as HWND, tray::PICKED, pid as usize, 0) };
                }
            }
            // End of output: the picker exited, with or without a choice.
            // The pid lets the parent ignore the exit of a picker it already replaced.
            unsafe { PostMessageW(notify as HWND, tray::PICKED, pid as usize, 0) };
        });
        let stdin = child.stdin.take().unwrap();
        let mut picker = Self { child, stdin, choice };
        picker.send(&Init { entries: entries.to_vec(), icons, loading })?;
        picker.retarget(aim)?;
        Ok(picker)
    }
    fn send(&mut self, value: &impl Serialize) -> Result<(), String> {
        let mut line = serde_json::to_vec(value).map_err(|e| e.to_string())?;
        line.push(b'\n');
        self.stdin
            .write_all(&line)
            .and_then(|_| self.stdin.flush())
            .map_err(|_| "The picker closed unexpectedly.".into())
    }
    pub fn retarget(&mut self, aim: &Aim) -> Result<(), String> {
        unsafe { AllowSetForegroundWindow(self.child.id()) };
        self.send(&Update { entries: None, aim: Some(aim.clone()) })
    }
    /// New logins for the same target, after unlocking or a background sync.
    pub fn refresh(&mut self, entries: &[Entry], aim: Option<Aim>) -> Result<(), String> {
        self.send(&Update { entries: Some(entries.to_vec()), aim })
    }
    pub fn pid(&self) -> u32 {
        self.child.id()
    }
    pub fn take(&mut self) -> Option<(String, String, u64)> {
        self.choice.lock().unwrap().take()
    }
}
impl Drop for Picker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Lines from the parent, picked up on the next frame.
#[derive(Default)]
struct Inbox {
    aim: Option<Aim>,
    entries: Option<Vec<Entry>>,
    gone: bool,
    hwnd: usize,
}

/// Startup timing for the log: process start, then window ready.
static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
static WINDOW_MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
static BEFORE_MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();

struct View<'a> {
    traced: bool,
    parked: bool,
    entries: Vec<Entry>,
    loading: bool,
    icons: &'a Icons,
    textures: Textures,
    aim: Aim,
    inbox: Arc<Mutex<Inbox>>,
    matches: Vec<usize>,
    all: bool,
    query: String,
    selected: usize,
    scroll: bool,
    current_height: f32,
    glass: bool,
    hwnd: HWND,
}

impl View<'_> {
    fn receive(&mut self) -> Result<bool, ()> {
        let (aim, entries, gone) = {
            let mut inbox = self.inbox.lock().unwrap();
            (inbox.aim.take(), inbox.entries.take(), inbox.gone)
        };
        if gone {
            return Err(());
        }
        // A list refresh can arrive while hidden or coalesce with a new hotkey.
        let first = self.loading;
        if let Some(entries) = entries {
            self.entries = entries;
            self.loading = false;
            self.scroll = true;
        }
        if let Some(aim) = aim {
            if aim.seq != self.aim.seq {
                self.retarget(aim);
                return Ok(true);
            } else {
                // A refresh for this target preserves the search and selection.
                self.matches = aim.matches.clone();
                if first {
                    (self.all, self.selected) = initial_scope(&aim.matches, aim.previous, self.entries.len());
                }
                self.aim = aim;
            }
        }
        Ok(false)
    }

    fn retarget(&mut self, aim: Aim) {
        (self.all, self.selected) = initial_scope(&aim.matches, aim.previous, self.entries.len());
        self.matches = aim.matches.clone();
        self.aim = aim;
        self.query.clear();
        self.scroll = true;
    }
    fn visible(&self) -> Vec<usize> {
        let test = |&i: &usize| matching::search(&self.entries[i], &self.query);
        if self.all {
            (0..self.entries.len()).filter(test).collect()
        } else {
            self.matches.iter().copied().filter(test).collect()
        }
    }
    fn toggle(&mut self) {
        self.all = !self.all;
        self.selected = 0;
        self.scroll = true;
    }
}

impl eframe::App for View<'_> {
    fn raw_input_hook(&mut self, _: &egui::Context, raw: &mut egui::RawInput) {
        win::typed_text(raw);
        if self.parked {
            raw.events.clear();
        }
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.; 4]
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if !self.traced {
            self.traced = true;
            let total = STARTED.get().map_or(0, |t| t.elapsed().as_millis());
            crate::log::line(&format!("picker window after {} ms, first frame after {total} ms (eframe started at {} ms)", WINDOW_MS.get().unwrap_or(&0), BEFORE_MS.get().unwrap_or(&0)));
        }
        let Ok(changed) = self.receive() else {
            // eframe cannot finish a close cycle on a hidden HWND. If the
            // parent disappeared, there is no UI or pending result to save.
            if self.parked {
                std::process::exit(0);
            }
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        };
        if changed {
            let window = self.aim.window as HWND;
            if bench::active() {
                bench::place(self.hwnd);
            } else {
                win::center(self.hwnd, window, height(MAX_ROWS));
            }
            if self.parked {
                self.parked = false;
                self.icons.attach(Some(ctx.clone()));
                unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
            }
            if !bench::active() {
                unsafe { SetForegroundWindow(self.hwnd) };
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
        }
        if self.parked {
            return;
        }
        let focused = ctx.input(|i| i.focused);
        let consume = |m, k| ctx.input_mut(|i| i.consume_key(m, k));
        let key = |k| consume(Modifiers::NONE, k);
        if key(Key::Escape) {
            if self.query.is_empty() {
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            }
            self.query.clear();
            self.selected = 0;
        }
        if consume(Modifiers::CTRL, Key::F) {
            self.toggle()
        }
        let mut pick = key(Key::Enter);
        let mut field = None;
        for (k, name) in [
            (Key::Num1, "{USERNAME}"),
            (Key::Num2, "{PASSWORD}"),
            (Key::Num3, "{TOTP}"),
            (Key::Num4, "{URL}"),
        ] {
            if consume(Modifiers::CTRL, k) {
                field = Some(name);
                pick = true
            }
        }
        let delta = if key(Key::ArrowDown) {
            1
        } else if key(Key::ArrowUp) {
            -1
        } else if key(Key::PageDown) {
            5
        } else if key(Key::PageUp) {
            -5
        } else {
            0
        };
        if delta != 0 {
            self.selected = self.selected.saturating_add_signed(delta);
            self.scroll = true
        }
        let mut submit = pick && focused;
        if bench::active() {
            if self.aim.seq == 1 { self.selected = 2; }
            submit = bench::step(self.hwnd, self.aim.seq, ctx);
            field = Some(if self.aim.seq == 1 { "{USERNAME}" } else { "{PASSWORD}" });
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| self.content(ui, submit, field));
    }
}

/// Lay out one line and return it with the box of its visible pixels. egui centres the
/// line box, which includes ascent and descent, so capitals and digits sit off-centre.
pub(crate) fn ink(p: &Painter, value: &str, size: f32, color: Color) -> (Arc<egui::Galley>, Rect) {
    let galley = p.layout_no_wrap(value.into(), FontId::proportional(size), color);
    let mut ink = Rect::NOTHING;
    for row in &galley.rows {
        for g in &row.glyphs {
            if g.uv_rect.size.x > 0. {
                let min = row.pos + g.pos.to_vec2() + g.uv_rect.offset;
                ink = ink.union(Rect::from_min_size(min, g.uv_rect.size));
            }
        }
    }
    (galley, ink)
}

pub(crate) fn centered(p: &Painter, center: Pos2, value: &str, size: f32, color: Color) {
    let (galley, ink) = ink(p, value, size, color);
    if ink.is_positive() {
        p.galley(center - ink.center().to_vec2(), galley, color);
    }
}

/// Left-aligned, vertically centred on the ink, cut at `width`. Returns the used width.
pub(crate) fn text(p: &Painter, rect: Rect, value: &str, size: f32, color: Color) -> f32 {
    let mut job =
        egui::text::LayoutJob::simple_singleline(value.into(), FontId::proportional(size), color);
    job.wrap.max_width = rect.width().max(0.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = p.layout_job(job);
    // Centre on the capital height so every label of one size shares a baseline,
    // whatever descenders (g, p, @) the text has.
    let (_, measured) = ink(p, "H", size, color);
    let y = if measured.is_positive() {
        rect.center().y - measured.center().y
    } else {
        rect.center().y - galley.size().y * 0.5
    };
    let width = galley.size().x;
    p.galley(pos2(rect.left(), y), galley, color);
    width
}

pub(crate) fn chip_width(p: &Painter, label: &str) -> f32 {
    ink(p, label, 11., INK).0.size().x + 12.
}

/// A keycap: the shortcut for the label beside it.
pub(crate) fn chip(p: &Painter, rect: Rect, label: &str) {
    p.rect_filled(rect, 4., Color::from_white_alpha(16));
    p.rect_stroke(rect, 4., Stroke::new(1., Color::from_white_alpha(26)), egui::StrokeKind::Inside);
    centered(p, rect.center(), label, 11., MUTED);
}

/// Right-aligned single line; returns its left edge.
pub(crate) fn text_right(p: &Painter, rect: Rect, value: &str, size: f32, color: Color) -> f32 {
    let width = ink(p, value, size, color).0.size().x.min(rect.width());
    text(p, Rect::from_min_max(pos2(rect.right() - width, rect.top()), rect.max), value, size, color);
    rect.right() - width
}

fn row(
    ui: &mut Ui,
    e: &Entry,
    chosen: bool,
    scroll: bool,
    icon: impl FnOnce() -> Option<egui::TextureId>,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    if scroll {
        response.scroll_to_me(Some(egui::Align::Center))
    }
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let p = ui.painter();
    let cy = rect.center().y;
    if chosen || response.hovered() {
        p.rect_filled(rect.shrink2(vec2(0., 1.)), 7., Color::from_white_alpha(if chosen { 22 } else { 10 }));
    }
    let tile = Rect::from_center_size(pos2(rect.left() + 20., cy), vec2(22., 22.));
    // Only rows on screen ask for an icon, so scrolling a large vault fetches lazily.
    if let Some(id) = icon() {
        p.add(
            egui::epaint::RectShape::filled(tile, 5., Color::WHITE)
                .with_texture(id, Rect::from_min_max(pos2(0., 0.), pos2(1., 1.))),
        );
    } else {
        let colors = [
            (98, 107, 210),
            (35, 143, 147),
            (193, 101, 63),
            (135, 95, 199),
            (53, 123, 195),
            (183, 77, 122),
        ];
        let hash = e.name.bytes().fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
        let (r, g, b) = colors[hash % colors.len()];
        p.rect_filled(tile, 5., Color::from_rgb(r, g, b));
        p.rect_stroke(tile, 5., Stroke::new(1., Color::from_white_alpha(40)), egui::StrokeKind::Inside);
        let initial = e.name.chars().find(|c| c.is_alphanumeric()).unwrap_or('?').to_uppercase().to_string();
        centered(p, tile.center(), &initial, 12.5, INK);
    }
    let label = |x: f32, w: f32| Rect::from_min_size(pos2(x, rect.top()), vec2(w.max(0.), ROW));
    let start = rect.left() + 42.;
    // Like a launcher's "Command" column: where the login belongs, quiet on the right.
    let kind = e.host.as_deref().or((!e.folder.is_empty()).then_some(e.folder.as_str())).unwrap_or("App");
    let kind_left = text_right(p, label(rect.right() - 170., 158.), kind, 12.5, DIM);
    let available = kind_left - 16. - start;
    let used = text(p, label(start, available * 0.5), &e.name, 14., INK);
    text(p, label(start + used + 10., available - used - 10.), &e.user, 13., MUTED);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

// DWM clips the window to rounded corners; this tint and sheen only colour the inside.
pub(crate) fn backdrop(p: &Painter, area: Rect, glass: bool) {
    let tint = if glass {
        Color::from_rgba_unmultiplied(16, 16, 17, 150)
    } else {
        Color::from_rgb(22, 22, 23)
    };
    p.rect_filled(area, 0., tint);
    // Light falls from the top-left corner, as on frosted glass.
    let mut sheen = egui::Mesh::default();
    let glow = |x: f32, y: f32| {
        let d = ((x - area.left()) / area.width() + (y - area.top()) / area.height()) * 0.5;
        Color::from_white_alpha(((1. - d * 1.6).max(0.) * 14.) as u8)
    };
    for (x, y) in [(area.left(), area.top()), (area.right(), area.top()), (area.right(), area.bottom()), (area.left(), area.bottom())] {
        sheen.colored_vertex(pos2(x, y), glow(x, y));
    }
    sheen.add_triangle(0, 1, 2);
    sheen.add_triangle(0, 2, 3);
    p.add(sheen);
}

impl View<'_> {
    fn search(&mut self, ui: &mut Ui, area: Rect) {
        let at = area.left_top();
        let p = ui.painter().clone();
        let center = at + vec2(24., 30.);
        let stroke = Stroke::new(1.7, MUTED);
        p.circle_stroke(center - vec2(1.5, 1.5), 6.6, stroke);
        p.line_segment([center + vec2(3.5, 3.5), center + vec2(8., 8.)], stroke);
        // Says what Ctrl+F will do, like a launcher's secondary action.
        let label = if self.all { "Matches only" } else { "Search all" };
        let shortcut = chip_width(&p, "Ctrl F");
        let label_width = ink(&p, label, 12.5, MUTED).0.size().x;
        let scope = Rect::from_min_size(
            pos2(area.right() - 26. - label_width - shortcut, at.y + 14.),
            vec2(label_width + shortcut + 16., 30.),
        );
        let button = ui
            .interact(scope, ui.id().with("scope"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if button.clicked() {
            self.toggle()
        }
        if button.hovered() {
            p.rect_filled(scope, 6., Color::from_white_alpha(12));
        }
        text(&p, Rect::from_min_size(scope.min + vec2(6., 0.), vec2(label_width, 30.)), label, 12.5, MUTED);
        chip(
            &p,
            Rect::from_center_size(pos2(scope.right() - 6. - shortcut / 2., scope.center().y), vec2(shortcut, 19.)),
            "Ctrl F",
        );
        let input = Rect::from_min_size(at + vec2(44., 15.), vec2(scope.left() - at.x - 50., 30.));
        let edit = ui.put(
            input,
            egui::TextEdit::singleline(&mut self.query)
                .frame(false)
                .vertical_align(egui::Align::Center)
                .margin(0)
                .text_color(INK)
                .font(FontId::proportional(18.))
                .hint_text(RichText::new("Search logins…").color(DIM).size(18.)),
        );
        edit.request_focus();
        if edit.changed() {
            self.selected = 0;
            self.scroll = true
        }
    }

    fn content(&mut self, ui: &mut Ui, mut pick: bool, field: Option<&str>) {
        let area = ui.max_rect();
        let p = ui.painter().clone();
        backdrop(&p, area, self.glass);
        // Drag the window by any empty spot; the widgets below sit on top of this.
        if ui.interact(area, ui.id().with("drag"), Sense::drag()).drag_started() {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag)
        }
        self.search(ui, area);
        let visible = self.visible();
        self.selected = self.selected.min(visible.len().saturating_sub(1));
        let h = height(visible.len());
        if self.current_height != h {
            ui.ctx().send_viewport_cmd(ViewportCommand::InnerSize(vec2(WIDTH, h)));
            self.current_height = h;
        }
        p.hline(area.x_range(), area.top() + HEADER, Stroke::new(1., HAIRLINE));
        let section = if self.all { "All logins".to_string() } else { format!("Matches for “{}”", self.aim.title) };
        let band = Rect::from_min_size(area.min + vec2(20., HEADER + 4.), vec2(area.width() - 40., SECTION - 4.));
        text(&p, Rect::from_min_size(band.min, vec2(band.width() - 40., band.height())), &section, 12., DIM);
        text_right(&p, band, &visible.len().to_string(), 12., DIM);
        let rows = Rect::from_min_max(
            area.min + vec2(8., HEADER + SECTION),
            pos2(area.right() - 8., area.top() + h - FOOTER),
        );
        if visible.is_empty() {
            let note = if self.loading { "Unlocking vault…" } else { "No matching logins" };
            centered(&p, rows.center(), note, 14., MUTED);
        } else {
            let ctx = ui.ctx().clone();
            ui.scope_builder(egui::UiBuilder::new().max_rect(rows), |ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                egui::ScrollArea::vertical()
                    .max_height(rows.height())
                    .auto_shrink([false, false])
                    .animated(false)
                    .show(ui, |ui| {
                        for (pos, &idx) in visible.iter().enumerate() {
                            let e = &self.entries[idx];
                            let (textures, icons) = (&mut self.textures, self.icons);
                            let icon = || e.host.as_deref().and_then(|h| textures.get(&ctx, icons, h));
                            let chosen = pos == self.selected;
                            let response = row(ui, e, chosen, chosen && self.scroll, icon);
                            if response.clicked() {
                                self.selected = pos
                            }
                            if response.double_clicked() {
                                self.selected = pos;
                                pick = true
                            }
                        }
                    });
            });
            self.scroll = false;
        }
        let footer = Rect::from_min_max(pos2(area.left() + 16., rows.bottom() + 1.), pos2(area.right() - 10., area.bottom()));
        p.hline(area.x_range(), footer.top(), Stroke::new(1., HAIRLINE));
        let Some(&idx) = visible.get(self.selected) else {
            return;
        };
        let e = &self.entries[idx];
        let mut action = field;
        // Lay the actions out right to left, then draw them on one pill.
        let mut right = footer.right() - 6.;
        let mut placed = vec![];
        for (label, shortcut, value, enabled) in [
            ("Type", "Enter", "", true),
            ("TOTP", "Ctrl 3", "{TOTP}", e.totp),
            ("Password", "Ctrl 2", "{PASSWORD}", true),
            ("User", "Ctrl 1", "{USERNAME}", !e.user.is_empty()),
        ] {
            if !enabled {
                continue;
            }
            let label_width = ink(&p, label, 12.5, MUTED).0.size().x;
            let key = chip_width(&p, shortcut);
            let rect = Rect::from_min_max(
                pos2(right - label_width - key - 22., footer.center().y - 14.),
                pos2(right, footer.center().y + 14.),
            );
            right = rect.left();
            placed.push((rect, label, label_width, shortcut, key, value));
        }
        let pill = Rect::from_min_max(pos2(right - 4., footer.center().y - 17.), pos2(footer.right(), footer.center().y + 17.));
        p.rect_filled(pill, 9., Color::from_white_alpha(8));
        p.rect_stroke(pill, 9., Stroke::new(1., Color::from_white_alpha(20)), egui::StrokeKind::Inside);
        for (n, (rect, label, label_width, shortcut, key, value)) in placed.into_iter().enumerate() {
            let button = ui
                .interact(rect, ui.id().with(label), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if button.hovered() {
                p.rect_filled(rect, 6., Color::from_white_alpha(12));
            }
            if n > 0 {
                p.vline(rect.right(), rect.y_range().shrink(6.), Stroke::new(1., HAIRLINE));
            }
            let primary = value.is_empty();
            let tone = if primary { INK } else { MUTED };
            text(&p, Rect::from_min_size(rect.min + vec2(9., 0.), vec2(label_width, rect.height())), label, 12.5, tone);
            chip(&p, Rect::from_center_size(pos2(rect.right() - 8. - key / 2., rect.center().y), vec2(key, 19.)), shortcut);
            if button.clicked() {
                pick = true;
                action = if primary { None } else { Some(value) };
            }
            if primary {
                button.on_hover_text(&e.template);
            }
        }
        let place = Rect::from_min_max(footer.min, pos2(pill.left() - 10., footer.bottom()));
        text(&p, place, &format!("Types into {}", self.aim.exe), 12.5, DIM);
        ui.interact(place, ui.id().with("target"), Sense::hover())
            .on_hover_text(format!("{}  ·  {}", self.aim.exe, self.aim.title));
        if pick {
            self.submit(idx, action);
        }
    }

    fn submit(&mut self, idx: usize, action: Option<&str>) {
        let e = &self.entries[idx];
        let pick = Pick { id: e.id.clone(), template: action.unwrap_or(&e.template).into(), seq: self.aim.seq };
        if let Ok(line) = serde_json::to_string(&pick) {
            // Hide before notifying the parent so focus can return immediately.
            // A retarget may already be queued while this frame is drawing.
            let pending = self.inbox.lock().unwrap();
            if pending.gone || pending.aim.as_ref().is_some_and(|a| a.seq != self.aim.seq) {
                return;
            }
            drop(pending);
            self.parked = true;
            self.query.clear();
            self.icons.attach(None);
            unsafe { ShowWindow(self.hwnd, SW_HIDE) };
            println!("{line}");
        }
    }
}

/// Child process entry point: `bittypers --picker`.
pub fn child() -> Result<(), String> {
    STARTED.get_or_init(std::time::Instant::now);
    let mut lines = BufReader::new(std::io::stdin()).lines();
    let mut next = move || lines.next().and_then(Result::ok);
    let init: Init = next()
        .and_then(|l| serde_json::from_str(&l).ok())
        .ok_or("Expected the logins on stdin")?;
    let aim = next()
        .and_then(|l| serde_json::from_str::<Update>(&l).ok())
        .and_then(|u| u.aim)
        .ok_or("Expected a target on stdin")?;
    let inbox = Arc::new(Mutex::new(Inbox::default()));
    let reader = inbox.clone();
    std::thread::spawn(move || {
        // Blocks on the pipe: a new target or the parent's exit wakes the window.
        loop {
            let update = next().and_then(|l| serde_json::from_str::<Update>(&l).ok());
            let mut inbox = reader.lock().unwrap();
            inbox.gone = update.is_none();
            if let Some(update) = update {
                inbox.aim = update.aim.or(inbox.aim.take());
                inbox.entries = update.entries.or(inbox.entries.take());
            }
            // A hidden HWND gets no automatic paint events. Wake the UI thread
            // explicitly so it can re-centre the window before showing it.
            if inbox.hwnd != 0 {
                unsafe { PostMessageW(inbox.hwnd as HWND, WM_PAINT, 0, 0) };
            }
            if inbox.gone {
                return;
            }
        }
    });
    let icons = Icons::new(init.icons);
    let window = aim.window as HWND;
    let mut view = View {
        traced: false,
        parked: false,
        entries: init.entries,
        loading: init.loading,
        icons: &icons,
        textures: Textures::default(),
        aim: Aim { title: String::new(), exe: String::new(), window: 0, matches: vec![], previous: None, seq: 0 },
        inbox: inbox.clone(),
        matches: vec![],
        all: false,
        query: String::new(),
        selected: 0,
        scroll: true,
        current_height: 0.,
        glass: false,
        hwnd: std::ptr::null_mut(),
    };
    view.retarget(aim);
    view.current_height = height(if view.all { view.entries.len() } else { view.matches.len() });
    #[cfg(feature = "direct2d")]
    if std::env::var_os("BITTYPERS_FORCE_GL").is_none() {
        return direct2d::run(view).map_err(|e| e.to_string());
    }
    popup([WIDTH, view.current_height], window, height(MAX_ROWS), |cc, hwnd, glass| {
        view.hwnd = hwnd;
        view.glass = glass;
        inbox.lock().unwrap().hwnd = hwnd as usize;
        icons.attach(Some(cc.egui_ctx.clone()));
        view
    })
}

/// Opens one frameless, always-on-top glass window centred on `near`'s monitor and runs
/// `app` in it until it closes. Shared by the picker and the unlock prompt.
pub fn popup<A: eframe::App>(
    size: [f32; 2],
    near: HWND,
    max_height: f32,
    make: impl FnOnce(&eframe::CreationContext, HWND, bool) -> A,
) -> Result<(), String> {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(size)
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_active(!bench::active()),
        // NVIDIA spins the CPU waiting for vblank; frames only follow input here, so
        // without vsync a keypress costs about 2 ms of CPU instead of 6.
        vsync: false,
        ..Default::default()
    };
    BEFORE_MS.set(STARTED.get().map_or(0, |t| t.elapsed().as_millis() as u64)).ok();
    eframe::run_native(
        "BitTypeRS",
        opts,
        Box::new(|cc| {
            let (mut hwnd, mut glass) = (std::ptr::null_mut(), false);
            if let Ok(RawWindowHandle::Win32(h)) = cc.window_handle().map(|h| h.as_raw()) {
                hwnd = h.hwnd.get() as HWND;
                glass = win::style_popup(hwnd);
                // eframe shows the window after the first frame, so it never appears off-centre.
                if bench::active() {
                    bench::guard(hwnd);
                } else {
                    win::center(hwnd, near, max_height);
                    unsafe { SetForegroundWindow(hwnd) };
                }
            } else if bench::active() {
                std::process::exit(3)
            }
            let mut visuals = egui::Visuals::dark();
            visuals.selection.bg_fill = Color::from_rgb(65, 82, 123);
            visuals.selection.stroke.color = INK;
            // A blinking caret repaints twice a second; a steady one costs nothing.
            visuals.text_cursor.blink = false;
            cc.egui_ctx.set_visuals(visuals);
            let mut fonts = egui::FontDefinitions::default();
            if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
                fonts.font_data.insert("segoe".into(), Arc::new(egui::FontData::from_owned(bytes)));
                fonts.families.get_mut(&egui::FontFamily::Proportional).unwrap().insert(0, "segoe".into());
                cc.egui_ctx.set_fonts(fonts);
            }
            win::capture_typing();
            WINDOW_MS.set(STARTED.get().map_or(0, |t| t.elapsed().as_millis() as u64)).ok();
            let app = make(cc, hwnd, glass);
            if !bench::active() { cc.egui_ctx.send_viewport_cmd(ViewportCommand::Focus); }
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remembers_a_login_picked_from_the_whole_vault() {
        let entries = crate::vault::demo_entries().unwrap();
        let github = Target::fake("GitHub - Sign in", "firefox.exe");
        let fresh = Aim::new(&entries, &github, &Recent::new(), 1);
        let steam = entries.iter().position(|e| e.name == "Steam").unwrap();
        assert!(!fresh.matches.contains(&steam));
        // Ctrl+F, pick Steam on the GitHub page: the same page brings Steam back.
        let then = fresh.matches.iter().map(|&i| entries[i].id.clone()).collect();
        let recent = Recent::from([("firefox.exe".into(), (entries[steam].id.clone(), then))]);
        assert_eq!(Aim::new(&entries, &github, &recent, 2).previous, Some(steam));
        // The same browser on another site gets that site's logins instead.
        let amazon = Target::fake("Amazon.com: Sign-In", "firefox.exe");
        assert_eq!(Aim::new(&entries, &amazon, &recent, 3).previous, None);
    }

    #[test]
    fn restores_across_scopes() {
        assert_eq!(initial_scope(&[4, 12, 17], Some(12), 20), (false, 1));
        assert_eq!(initial_scope(&[], Some(12), 20), (true, 12));
        assert_eq!(initial_scope(&[1, 2], Some(12), 20), (true, 12));
        assert_eq!(initial_scope(&[1, 2], None, 20), (false, 0));
    }
}
