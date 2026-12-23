//! All panels use the same event-driven Win32 window and software surface.
mod canvas;
mod editor;
use super::{FOOTER, HEADER, Incoming, MAX_ROWS, ROW, SECTION, View, WIDTH, bench, height, win};
use crate::hotkey::{Kind, Shortcut};
use crate::unlock::Ask;
use canvas::{Canvas, Notice, pixels};
use editor::Editor;
use std::ptr::{null, null_mut};
use windows::core::{Error, Result, w};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{
        Dwm::DwmExtendFrameIntoClientArea,
        Gdi::{InvalidateRect, ValidateRect},
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{Controls::MARGINS, HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

enum Panel {
    Picker(Box<View>),
    Unlock(Ask),
    Notice(Notice),
    Shortcut(Recorder),
}
struct Recorder {
    owner: HWND,
    near: usize,
    kind: Kind,
    candidate: Shortcut,
    error: Option<&'static str>,
    invalid: bool,
    waiting: bool,
}
impl Recorder {
    const HEIGHT: f32 = 206.;
    fn retrying(&self) -> bool {
        !self.kind.active() && self.candidate == self.kind.shortcut()
    }
    fn capture(&mut self, mods: u32, key: u16) {
        let result = Shortcut::from_key(mods, key);
        self.invalid = result.is_err();
        match result {
            Ok(value) => {
                self.candidate = value;
                self.error = None;
            }
            Err(message) => self.error = Some(message),
        }
    }
    fn save(&mut self) -> bool {
        if self.invalid || bench::active() {
            return false;
        }
        match crate::tray::change(self.owner, self.kind, self.candidate) {
            Ok(()) => true,
            Err(message) => {
                self.error = Some(message);
                false
            }
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
    Default,
    Field(&'static str),
    Unlock,
    Save,
    Reset,
    Cancel,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Hit {
    #[default]
    None,
    Edit,
    Recorder,
    Eye,
    Scope,
    Target,
    Row(usize),
    Action(Action),
}
struct Button {
    x: f32,
    width: f32,
    label: &'static str,
    key: &'static str,
    action: Action,
    primary: bool,
}
#[derive(Default)]
struct Layout {
    list: Vec<usize>,
    offset: usize,
    height: f32,
    hover: Hit,
    buttons: Vec<Button>,
}
impl Layout {
    fn button(&mut self, label: &'static str, key: &'static str, width: f32, action: Action) {
        let x = self.buttons.last().map_or(WIDTH - 12., |b| b.x) - width;
        self.buttons.push(Button {
            x,
            width,
            label,
            key,
            action,
            primary: self.buttons.is_empty(),
        })
    }
    fn update(&mut self, panel: &mut Panel) {
        self.buttons.clear();
        match panel {
            Panel::Shortcut(r) => {
                self.height = Recorder::HEIGHT;
                self.button(
                    if r.retrying() { "Retry" } else { "Save" },
                    "Enter",
                    106.,
                    Action::Save,
                );
                self.button(
                    if r.kind.active() { "Cancel" } else { "To tray" },
                    "Esc",
                    116.,
                    Action::Cancel,
                );
                self.button("Default", "Del", 116., Action::Reset);
            }
            Panel::Notice(n) => {
                self.height = n.height();
                self.button("Dismiss", "Esc", 116., Action::Cancel);
            }
            Panel::Unlock(_) => {
                self.height = HEADER + SECTION + FOOTER;
                self.button("Unlock", "Enter", 112., Action::Unlock);
                self.button("Cancel", "Esc", 110., Action::Cancel);
            }
            Panel::Picker(v) => {
                self.list = v.visible();
                self.height = height(self.list.len());
                v.selected = v.selected.min(self.list.len().saturating_sub(1));
                if v.scroll {
                    self.offset = v.selected.saturating_sub(MAX_ROWS / 2);
                    v.scroll = false;
                }
                self.offset = self.offset.min(self.list.len().saturating_sub(MAX_ROWS));
                if let Some(&i) = self.list.get(v.selected) {
                    self.button("Type", "Enter", 100., Action::Default);
                    if v.entries[i].offers("{TOTP}") {
                        self.button("TOTP", "Ctrl 3", 102., Action::Field("{TOTP}"))
                    }
                    self.button("Password", "Ctrl 2", 128., Action::Field("{PASSWORD}"));
                    if v.entries[i].offers("{USERNAME}") {
                        self.button("User", "Ctrl 1", 100., Action::Field("{USERNAME}"))
                    }
                }
            }
        }
    }
    fn hit(&self, panel: &Panel, x: f32, y: f32) -> Hit {
        if matches!(panel, Panel::Shortcut(_))
            && (18. ..622.).contains(&x)
            && (86. ..138.).contains(&y)
        {
            return Hit::Recorder;
        }
        if y < HEADER && matches!(panel, Panel::Picker(_) | Panel::Unlock(_)) {
            let unlock = matches!(panel, Panel::Unlock(_));
            if !unlock && (485. ..630.).contains(&x) && (12. ..46.).contains(&y) {
                return Hit::Scope;
            }
            if unlock && (586. ..622.).contains(&x) && (10. ..46.).contains(&y) {
                return Hit::Eye;
            }
            if x >= 40. && x < if unlock { 586. } else { 480. } && (10. ..48.).contains(&y) {
                return Hit::Edit;
            }
        } else if y >= self.height - FOOTER {
            if (y - (self.height - FOOTER / 2.)).abs() <= 16. {
                for b in &self.buttons {
                    if (b.x..b.x + b.width).contains(&x) {
                        return Hit::Action(b.action);
                    }
                }
            }
            if matches!(panel, Panel::Picker(_)) && x < self.buttons.last().map_or(180., |b| b.x) {
                return Hit::Target;
            }
        } else if y >= HEADER + SECTION && (8. ..632.).contains(&x) {
            let row = self.offset + ((y - HEADER - SECTION) / ROW) as usize;
            if row < self.list.len() {
                return Hit::Row(row);
            }
        }
        Hit::None
    }
}
// Read modifiers for this queued keystroke, even if the user has since released them.
fn control_down() -> bool {
    unsafe { GetKeyState(VK_CONTROL as i32) < 0 && GetKeyState(VK_MENU as i32) >= 0 }
}

const STYLE_CHANGED: u32 = WM_APP + 51;
const DISMISS: u32 = WM_APP + 52;
const MOUSE_LEAVE: u32 = 0x2a3;
unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    unsafe {
        match msg {
            WM_ERASEBKGND => 1,
            // End only this panel's loop. Posting WM_QUIT here would also kill
            // the tray when a notice closes (including via Alt+F4).
            WM_CLOSE => {
                PostMessageW(hwnd, DISMISS, 0, 0);
                0
            }
            WM_SETFOCUS => {
                let edit = GetDlgItem(hwnd, 1);
                if !edit.is_null() {
                    SetFocus(edit);
                }
                0
            }
            WM_DPICHANGED => {
                let r = *(lp as *const RECT);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_SETTINGCHANGE | WM_THEMECHANGED | WM_DWMCOMPOSITIONCHANGED => {
                PostMessageW(hwnd, STYLE_CHANGED, 0, 0);
                0
            }
            WM_ACTIVATE | WM_COMMAND => {
                if msg == WM_COMMAND && (wp >> 16) as u32 == EN_SETFOCUS {
                    HideCaret(lp as HWND);
                }
                if msg == WM_ACTIVATE {
                    InvalidateRect(hwnd, null(), 0);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
struct Window(HWND);
impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}
fn style(hwnd: HWND) -> bool {
    let margins = MARGINS {
        cxLeftWidth: -1,
        cxRightWidth: -1,
        cyTopHeight: -1,
        cyBottomHeight: -1,
    };
    win::style_popup(hwnd) && unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins) == 0 }
}
fn create() -> Result<Window> {
    unsafe {
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(procedure),
            hInstance: GetModuleHandleW(null()),
            lpszClassName: w!("BitTypeRS.Direct2D").as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return Err(Error::from_thread());
        }
        let mut flags = WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
        if bench::active() && !bench::focus() {
            flags |= WS_EX_NOACTIVATE | WS_EX_TRANSPARENT
        }
        let hwnd = CreateWindowExW(
            flags,
            class.lpszClassName,
            w!("BitTypeRS").as_ptr(),
            WS_POPUP,
            0,
            0,
            WIDTH as i32,
            height(MAX_ROWS) as i32,
            null_mut(),
            null_mut(),
            class.hInstance,
            null(),
        );
        if hwnd.is_null() {
            return Err(Error::from_thread());
        }
        if bench::active() {
            bench::guard(hwnd)
        }
        Ok(Window(hwnd))
    }
}
fn center(hwnd: HWND, panel: &Panel) {
    if bench::active() {
        bench::place(hwnd);
        return;
    }
    let (near, h) = match panel {
        Panel::Picker(v) => (v.aim.window, height(MAX_ROWS)),
        Panel::Unlock(ask) => (ask.window, HEADER + SECTION + FOOTER),
        Panel::Notice(n) => (n.window, n.height()),
        Panel::Shortcut(r) => (r.near, Recorder::HEIGHT),
    };
    win::center(hwnd, near as HWND, h)
}
pub(super) fn picker(v: View) -> Result<()> {
    run(Panel::Picker(Box::new(v)))
}
pub(crate) fn unlock(ask: Ask) -> Result<()> {
    run(Panel::Unlock(ask))
}
pub(crate) fn notice(title: &'static str, message: &str) -> Result<()> {
    run(Panel::Notice(Notice::new(title, message)?))
}
pub(crate) fn shortcut(owner: HWND, kind: Kind) -> Result<()> {
    run(Panel::Shortcut(Recorder {
        owner,
        near: unsafe { GetForegroundWindow() } as usize,
        kind,
        candidate: kind.shortcut(),
        error: None,
        invalid: false,
        waiting: !kind.active(),
    }))
}
fn run(mut panel: Panel) -> Result<()> {
    unsafe {
        let started = std::time::Instant::now();
        let window = create()?;
        let hwnd = window.0;
        let mut glass = style(hwnd);
        let mut editor = match panel {
            Panel::Notice(_) | Panel::Shortcut(_) => None,
            _ => Some(Editor::new(hwnd, matches!(panel, Panel::Unlock(_)))?),
        };
        let focus = editor.as_ref().map_or(hwnd, |edit| edit.hwnd);
        if let Panel::Picker(v) = &mut panel {
            v.hwnd = hwnd;
            v.inbox.lock().unwrap().hwnd = hwnd as usize;
        }
        let mut ui = Layout::default();
        let mut canvas: Option<Canvas> = None;
        let mut first = true;
        let mut opening = true;
        let mut redraw = true;
        let mut samples = 0;
        let stress = bench::active() && std::env::var_os("BITTYPERS_BENCH_STRESS").is_some();
        let automatic = bench::active()
            && matches!(panel, Panel::Picker(_))
            && std::env::var_os("BITTYPERS_BENCH_MANUAL").is_none();
        loop {
            if editor.is_none() && crate::tray::interrupt_notice() {
                break;
            }
            if let Panel::Shortcut(r) = &mut panel
                && r.waiting
                && r.kind.active()
            {
                if r.candidate == r.kind.shortcut() {
                    break;
                }
                r.waiting = false;
                redraw = true;
            }
            if let (Panel::Picker(v), Some(edit)) = (&mut panel, &mut editor) {
                match v.receive() {
                    Err(()) => break,
                    Ok(Incoming::Retarget) => {
                        v.parked = false;
                        edit.clear();
                        ui.hover = Hit::None;
                        opening = true;
                        redraw = true;
                    }
                    Ok(Incoming::Refresh) => redraw = true,
                    Ok(Incoming::Idle) => {}
                }
                if v.parked {
                    redraw = false
                }
                if opening {
                    v.icons.attach(Some(hwnd as usize))
                }
            }
            if redraw {
                if let Panel::Picker(v) = &mut panel
                    && automatic
                    && v.aim.seq == 1
                {
                    v.selected = 2
                }
                ui.update(&mut panel);
                if opening {
                    center(hwnd, &panel);
                }
                let dpi = GetDpiForWindow(hwnd).max(96) as f32;
                let size = pixels(dpi, ui.height);
                if canvas
                    .as_ref()
                    .is_none_or(|c| c.size != size || c.dpi != dpi)
                {
                    if SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        size.width as i32,
                        size.height as i32,
                        SWP_NOACTIVATE | SWP_NOMOVE,
                    ) == 0
                    {
                        return Err(Error::from_thread());
                    }
                    if opening {
                        center(hwnd, &panel)
                    }
                    if canvas.as_mut().is_none_or(|c| c.resize(dpi, size).is_err()) {
                        canvas = Some(Canvas::new(hwnd, dpi, size)?);
                    }
                }
                let focused = GetForegroundWindow() == hwnd;
                // The Tab release goes to another window after a click or Alt+Tab away.
                if !focused
                    && !bench::active()
                    && let Some(edit) = &mut editor
                {
                    edit.peek = false
                }
                let mut paint =
                    |c: &mut Canvas| c.paint(&panel, &ui, editor.as_mut(), focused, glass);
                if let Err(e) = paint(canvas.as_mut().unwrap()) {
                    if e.code().0 != D2DERR_RECREATE_TARGET {
                        return Err(e);
                    }
                    let mut fresh = Canvas::new(hwnd, dpi, size)?;
                    paint(&mut fresh)?;
                    canvas = Some(fresh);
                }
                if opening {
                    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    if !bench::active() || bench::focus() {
                        SetForegroundWindow(hwnd);
                        SetFocus(focus);
                    }
                    if bench::active() {
                        let seq = match &panel {
                            Panel::Picker(v) => v.aim.seq,
                            _ => 0,
                        };
                        bench::presented(hwnd, seq);
                        if automatic && seq != 0 {
                            if stress && seq == 1 {
                                SetTimer(hwnd, 2, 4000, None);
                            } else {
                                SetTimer(hwnd, 1, 300, None);
                            }
                        }
                    } else if first && matches!(panel, Panel::Picker(_)) {
                        crate::log::line(&format!(
                            "picker first frame after {} ms",
                            started.elapsed().as_millis()
                        ));
                    }
                }
                first = false;
                opening = false;
                redraw = false;
            }
            let mut m = MSG::default();
            let status = GetMessageW(&mut m, null_mut(), 0, 0);
            if status <= 0 {
                if status == 0 && editor.is_none() {
                    PostQuitMessage(m.wParam as i32);
                }
                break;
            }
            if m.hwnd != hwnd && m.hwnd != focus {
                TranslateMessage(&m);
                DispatchMessageW(&m);
                continue;
            }
            if m.message == DISMISS {
                break;
            }
            if m.hwnd == hwnd && m.message == WM_PAINT {
                ValidateRect(hwnd, null());
                redraw = true;
                continue;
            }
            if m.message == STYLE_CHANGED {
                glass = style(hwnd);
                redraw = true;
                continue;
            }
            if let (Panel::Picker(v), Some(edit)) = (&mut panel, &mut editor) {
                if v.parked {
                    if !(WM_KEYFIRST..=WM_KEYLAST).contains(&m.message) {
                        DispatchMessageW(&m);
                    }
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
                        SetWindowTextW(
                            edit.hwnd,
                            if samples % 2 == 0 {
                                w!("w").as_ptr()
                            } else {
                                w!("").as_ptr()
                            },
                        );
                        v.query = edit.display().to_string();
                        samples += 1;
                        redraw = true;
                    }
                    continue;
                }
                if automatic && m.message == WM_TIMER && m.wParam == 1 {
                    KillTimer(hwnd, 1);
                    let field = if v.aim.seq == 1 {
                        "{USERNAME}"
                    } else {
                        "{PASSWORD}"
                    };
                    v.submit(ui.list[v.selected], Some(field));
                    continue;
                }
            }
            if automatic && (WM_MOUSEFIRST..=WM_MOUSELAST).contains(&m.message) {
                continue;
            }
            let mut action = None;
            let mut handled = true;
            match m.message {
                WM_KEYDOWN | WM_SYSKEYDOWN if let Panel::Shortcut(r) = &mut panel => {
                    if !bench::active() && GetForegroundWindow() != hwnd {
                        continue;
                    }
                    let mods = Shortcut::held();
                    match m.wParam as u16 {
                        VK_ESCAPE => break,
                        VK_F4 if mods & MOD_ALT != 0 => break,
                        VK_RETURN if mods == 0 => action = Some(Action::Save),
                        VK_DELETE if mods == 0 => action = Some(Action::Reset),
                        VK_CONTROL | VK_MENU | VK_SHIFT | VK_LWIN | VK_RWIN => continue,
                        key => r.capture(mods, key),
                    }
                    redraw = true;
                }
                WM_KEYDOWN | WM_CHAR | WM_DEADCHAR | WM_IME_COMPOSITION => {
                    if (!bench::active() && GetForegroundWindow() != hwnd) || automatic {
                        continue;
                    }
                    let key = if m.message == WM_KEYDOWN {
                        m.wParam as u16
                    } else {
                        0
                    };
                    let Some(edit) = &mut editor else {
                        if let Panel::Notice(n) = &mut panel {
                            match key {
                                VK_ESCAPE | VK_RETURN => break,
                                VK_UP | VK_PRIOR => n.scroll(-1.),
                                VK_DOWN | VK_NEXT => n.scroll(1.),
                                _ => continue,
                            }
                            redraw = true;
                        }
                        continue;
                    };
                    let ctrl = control_down();
                    let mut editing = false;
                    match (&mut panel, key) {
                        (Panel::Picker(v), VK_ESCAPE) if !v.query.is_empty() => {
                            edit.clear();
                            v.query.clear();
                            v.selected = 0;
                            v.scroll = true;
                        }
                        (_, VK_ESCAPE) => break,
                        (Panel::Unlock(_), VK_RETURN) => action = Some(Action::Unlock),
                        // Not dispatched, so no tab character reaches the field.
                        (Panel::Unlock(_), VK_TAB) => edit.peek = true,
                        (Panel::Picker(_), VK_RETURN) => action = Some(Action::Default),
                        (Panel::Picker(v), VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT) => {
                            v.selected = v.selected.saturating_add_signed(match key {
                                VK_UP => -1,
                                VK_DOWN => 1,
                                VK_PRIOR => -5,
                                _ => 5,
                            });
                            v.scroll = true;
                        }
                        (Panel::Picker(v), 0x46) if ctrl => v.toggle(),
                        (Panel::Picker(_), 0x31..=0x34) if ctrl => {
                            action = Some(Action::Field(
                                ["{USERNAME}", "{PASSWORD}", "{TOTP}", "{URL}"]
                                    [(key - 0x31) as usize],
                            ));
                        }
                        _ => editing = true,
                    }
                    if editing {
                        edit.dispatch(&mut m);
                        if let Panel::Picker(v) = &mut panel {
                            let text = edit.display();
                            if *text != v.query {
                                v.query = text.to_string();
                                v.selected = 0;
                                v.scroll = true;
                            }
                        }
                    }
                    redraw = true;
                }
                WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_MOUSEMOVE if m.hwnd == hwnd => {
                    let scale = 96. / GetDpiForWindow(hwnd) as f32;
                    let x = m.lParam as i16 as f32 * scale;
                    let y = (m.lParam >> 16) as i16 as f32 * scale;
                    let hit = ui.hit(&panel, x, y);
                    if m.message == WM_MOUSEMOVE {
                        if let Some(edit) = &mut editor
                            && edit.anchor.is_some()
                        {
                            edit.mouse(x, false);
                            redraw = true;
                        }
                        if hit != ui.hover {
                            let mut track = TRACKMOUSEEVENT {
                                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                                dwFlags: TME_LEAVE,
                                hwndTrack: hwnd,
                                dwHoverTime: 0,
                            };
                            TrackMouseEvent(&mut track);
                            ui.hover = hit;
                            redraw = true;
                        }
                        let cursor = match hit {
                            Hit::Edit => IDC_IBEAM,
                            Hit::Action(_)
                            | Hit::Eye
                            | Hit::Scope
                            | Hit::Row(_)
                            | Hit::Recorder => IDC_HAND,
                            _ => IDC_ARROW,
                        };
                        SetCursor(LoadCursorW(null_mut(), cursor));
                    } else {
                        match (hit, &mut editor) {
                            (Hit::Recorder, _) => {
                                SetFocus(hwnd);
                            }
                            (Hit::Edit, Some(edit)) => {
                                SetFocus(edit.hwnd);
                                if m.message == WM_LBUTTONDBLCLK {
                                    edit.select(0, -1)
                                } else {
                                    SetCapture(hwnd);
                                    edit.mouse(x, true)
                                }
                            }
                            (Hit::Eye, Some(edit)) => edit.reveal = !edit.reveal,
                            (Hit::Scope, _) => {
                                if let Panel::Picker(v) = &mut panel {
                                    v.toggle()
                                }
                            }
                            (Hit::Row(row), _) => {
                                if let Panel::Picker(v) = &mut panel {
                                    v.selected = row;
                                    if m.message == WM_LBUTTONDBLCLK {
                                        action = Some(Action::Default)
                                    }
                                }
                            }
                            (Hit::Action(a), _) => action = Some(a),
                            _ => {
                                SendMessageW(
                                    hwnd,
                                    WM_NCLBUTTONDOWN,
                                    HTCAPTION as usize,
                                    GetMessagePos() as isize,
                                );
                            }
                        }
                        redraw = true;
                    }
                }
                WM_KEYUP if m.wParam as u16 == VK_TAB => {
                    if let (Panel::Unlock(_), Some(edit)) = (&panel, &mut editor) {
                        edit.peek = false;
                        redraw = true;
                    }
                }
                WM_LBUTTONUP | WM_CAPTURECHANGED => {
                    if let Some(edit) = &mut editor {
                        edit.anchor = None;
                    }
                    if GetCapture() == hwnd {
                        ReleaseCapture();
                    }
                }
                MOUSE_LEAVE => {
                    ui.hover = Hit::None;
                    redraw = true
                }
                WM_MOUSEWHEEL => {
                    let delta = if (m.wParam >> 16) as i16 > 0 { -1 } else { 1 };
                    if let Panel::Notice(n) = &mut panel {
                        n.scroll(delta as f32);
                        redraw = true;
                    }
                    if let Panel::Picker(v) = &mut panel {
                        v.selected = v.selected.saturating_add_signed(delta);
                        v.scroll = true;
                        redraw = true;
                    }
                }
                _ => handled = false,
            }
            if !handled {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
            if action == Some(Action::Cancel) {
                break;
            }
            if let Panel::Shortcut(r) = &mut panel {
                match action {
                    Some(Action::Save) if r.save() => break,
                    Some(Action::Reset) => {
                        r.candidate = r.kind.default_key();
                        r.error = None;
                        r.invalid = false;
                    }
                    _ => {}
                }
            }
            if let (Some(a), Some(edit)) = (action, &mut editor) {
                match (&mut panel, a) {
                    (Panel::Unlock(_), Action::Unlock) if edit.submit() => break,
                    (Panel::Picker(v), Action::Default | Action::Field(_)) => {
                        if let Some(&i) = ui.list.get(v.selected) {
                            let field = if let Action::Field(s) = a {
                                Some(s)
                            } else {
                                None
                            };
                            // A shortcut for a field this login lacks leaves the picker open.
                            if field.is_none_or(|f| v.entries[i].offers(f)) {
                                v.submit(i, field);
                                edit.clear();
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notice_has_only_a_dismiss_button_and_wraps_to_fit() {
        let short = Notice::new("Startup", "One line").unwrap();
        let warning = Notice::new("Startup", &"Long message ".repeat(12)).unwrap();
        assert!(warning.height() > short.height());
        let mut panel = Panel::Notice(warning);
        let mut ui = Layout::default();
        ui.update(&mut panel);
        assert_eq!(ui.hit(&panel, 100., 27.), Hit::None);
        assert_eq!(ui.hit(&panel, 604., 27.), Hit::None);
        assert_eq!(ui.hit(&panel, 25., ui.height - 25.), Hit::None);
        assert_eq!(
            ui.hit(&panel, 570., ui.height - 25.),
            Hit::Action(Action::Cancel)
        );
    }

    #[test]
    fn prompt_buttons_use_their_painted_bounds() {
        let mut ui = Layout::default();
        let mut panel = Panel::Unlock(Ask {
            email: String::new(),
            server: String::new(),
            problem: String::new(),
            window: 0,
        });
        ui.update(&mut panel);
        assert_eq!(ui.hit(&panel, 575., 113.), Hit::Action(Action::Unlock));
        assert_eq!(ui.hit(&panel, 450., 113.), Hit::Action(Action::Cancel));
        assert_eq!(ui.hit(&panel, 500., 27.), Hit::Edit);
        assert_eq!(ui.hit(&panel, 604., 27.), Hit::Eye);
        assert_eq!(ui.hit(&panel, 500., 75.), Hit::None);
    }
}
