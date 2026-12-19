use crate::{
    sequence::Action,
    vault::{Entry, Values},
};
use std::{

    thread::sleep,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, RECT},
    Graphics::{Dwm::*, Gdi::*},
    UI::HiDpi::GetDpiForWindow,
    System::Threading::*,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
use zeroize::Zeroize;

pub struct Target {
    pub window: HWND,
    pid: u32,
    pub title: String,
    pub exe: String,
}
fn title(window: HWND) -> String {
    let mut buffer = [0; 1024];
    let len = unsafe { GetWindowTextW(window, buffer.as_mut_ptr(), buffer.len() as i32) };
    String::from_utf16_lossy(&buffer[..len as usize])
}
fn executable(pid: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut path = [0; 32768];
        let mut len = path.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len);
        CloseHandle(process);
        if ok == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&path[..len as usize]);
        Some(path.rsplit('\\').next()?.into())
    }
}
pub fn pressed(vk: u16) -> bool {
    unsafe { GetAsyncKeyState(vk as i32) < 0 }
}
fn modifiers() -> bool {
    [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
        .into_iter()
        .any(pressed)
}
fn event(key: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}
fn send(batch: &mut [INPUT]) -> Result<(), String> {
    let count = unsafe {
        SendInput(
            batch.len() as u32,
            batch.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    };
    for input in batch.iter_mut() {
        unsafe { input.Anonymous.ki.wScan.zeroize() }
    }
    if count != batch.len() as u32 {
        return Err("Windows blocked input. Check window privileges.".into());
    }
    Ok(())
}
fn keypress(mods: u16, key: u16) -> Result<(), String> {
    let mut keys = vec![];
    for (bit, vk) in [(1, VK_MENU), (2, VK_CONTROL), (4, VK_SHIFT), (8, VK_LWIN)] {
        if mods & bit != 0 {
            keys.push(vk)
        }
    }
    keys.push(key);
    let mut batch = Vec::new();
    for &k in &keys {
        batch.push(event(k, 0, 0))
    }
    for &k in keys.iter().rev() {
        batch.push(event(k, 0, KEYEVENTF_KEYUP))
    }
    send(&mut batch)
}

/// Require two consecutive samples with the target in front and modifiers up.
/// Once acquired, losing focus cancels the fill even if it would soon return.
#[derive(Default)]
struct Focus {
    acquired: bool,
    released: bool,
}
impl Focus {
    fn ready(&mut self, here: bool, held: bool, elapsed: Duration) -> Result<bool, String> {
        if elapsed >= Duration::from_millis(500) || (self.acquired && !here) {
            return Err("Cancelled. Target lost focus or a modifier is still down.".into());
        }
        self.acquired |= here;
        let ready = here && !held && self.released;
        self.released = here && !held;
        Ok(ready)
    }
}

impl Target {
    #[cfg(test)]
    pub fn fake(title: &str, exe: &str) -> Self {
        Self { window: std::ptr::null_mut(), pid: 0, title: title.into(), exe: exe.into() }
    }
    pub fn capture() -> Option<Self> {
        unsafe {
            let window = GetForegroundWindow();
            let mut pid = 0;
            if window.is_null() || GetWindowThreadProcessId(window, &mut pid) == 0 {
                return None;
            }
            let exe = executable(pid)?;
            // The picker runs as a child process of the same executable: never a target.
            let own = std::env::current_exe().ok()?;
            if own.file_name().is_some_and(|n| n.eq_ignore_ascii_case(&exe)) {
                return None;
            }
            Some(Self {
                window,
                pid,
                title: title(window),
                exe,
            })
        }
    }
    fn check(&self) -> Result<(), String> {
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(self.window, &mut pid);
            if GetForegroundWindow() != self.window
                || self.pid != pid
                || self.title != title(self.window)
                || pressed(VK_ESCAPE)
                || modifiers()
            {
                return Err("Cancelled. Target changed or a modifier was pressed.".into());
            }
        }
        Ok(())
    }
    pub fn restore(&self) -> Result<(), String> {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(self.window, &mut pid) };
        if pid != self.pid || title(self.window) != self.title || pressed(VK_ESCAPE) {
            return Err("Cancelled. Target changed or Escape was pressed.".into());
        }
        let previous = unsafe { GetForegroundWindow() };
        let start = Instant::now();
        unsafe { SetForegroundWindow(self.window) };
        let mut focus = Focus::default();
        loop {
            let current = unsafe { GetForegroundWindow() };
            if pressed(VK_ESCAPE) || (!current.is_null() && current != previous && current != self.window) {
                return Err("Cancelled. Focus changed or Escape was pressed.".into());
            }
            if focus.ready(current == self.window, modifiers(), start.elapsed())? {
                return self.check();
            }
            sleep(Duration::from_millis(8));
        }
    }
    fn pause(&self, ms: u32) -> Result<(), String> {
        let until = Instant::now() + Duration::from_millis(ms as u64);
        loop {
            self.check()?;
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            sleep(left.min(Duration::from_millis(30)))
        }
    }
    pub fn fill(&self, entry: &Entry, values: &Values, actions: &[Action]) -> Result<(), String> {
        let field = |a: &Action| -> Option<&str> {
            match a {
                Action::Username => Some(&entry.user),
                Action::Password => Some(&values.password),
                Action::Totp => Some(&values.totp),
                Action::Url => Some(&entry.url),
                _ => None,
            }
        };
        for s in actions.iter().filter_map(field) {
            if s.is_empty() || s.chars().any(char::is_control) {
                return Err("Field is empty or contains control characters.".into());
            }
        }
        let mut delay = 25;
        for (index, a) in actions.iter().enumerate() {
            let last = index + 1 == actions.len();
            self.check()?;
            match a {
                Action::Delay(ms) => {
                    self.pause(*ms)?;
                    continue;
                }
                Action::SetDelay(ms) => {
                    delay = *ms;
                    continue;
                }
                Action::Key(k) => keypress(0, *k)?,
                Action::Chord { mods, key } => keypress(*mods, *key)?,
                _ => {
                    let s = if let Action::Text(t) = a {
                        t.as_str()
                    } else {
                        field(a).unwrap()
                    };
                    let mut chars = s.chars().peekable();
                    while let Some(c) = chars.next() {
                        self.check()?;
                        let mut buf = [0; 2];
                        let mut batch = Vec::with_capacity(4);
                        for &unit in c.encode_utf16(&mut buf).iter() {
                            batch.push(event(0, unit, KEYEVENTF_UNICODE));
                            batch.push(event(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
                        }
                        buf.zeroize();
                        send(&mut batch)?;
                        if !last || chars.peek().is_some() {
                            self.pause(delay)?;
                        }
                    }
                    continue;
                }
            }
            if !last {
                self.pause(delay)?
            }
        }
        Ok(())
    }
}

fn dwm(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE, value: u32) -> bool {
    unsafe { DwmSetWindowAttribute(hwnd, attribute as u32, (&raw const value).cast(), 4) == 0 }
}

/// Native Windows 11 popup: DWM rounds the corners and clips the acrylic to them.
/// Dark mode matters: when the picker loses focus DWM swaps acrylic for a solid
/// fallback colour, which is white in light mode and showed up as a white flash.
/// Returns whether the acrylic backdrop is available.
pub fn style_popup(hwnd: HWND) -> bool {
    dwm(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
    dwm(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND as u32);
    dwm(hwnd, DWMWA_BORDER_COLOR, 0x0042_4242);
    dwm(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, 1);
    dwm(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW as u32)
}

/// Center horizontally on the target's monitor; the top edge sits where a picker of
/// `max_height` points would be centered, so growing or shrinking never moves it.
pub fn center(hwnd: HWND, near: HWND, max_height: f32) {
    unsafe {
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(MonitorFromWindow(near, MONITOR_DEFAULTTONEAREST), &mut info) == 0 {
            return;
        }
        let mut rect = RECT::default();
        GetWindowRect(hwnd, &mut rect);
        let work = info.rcWork;
        let tall = (max_height * GetDpiForWindow(hwnd) as f32 / 96.) as i32;
        let x = work.left + (work.right - work.left - (rect.right - rect.left)) / 2;
        let y = work.top + (work.bottom - work.top - tall).max(0) / 2;
        SetWindowPos(hwnd, std::ptr::null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Whether a process with this executable name runs in any session.
pub fn process_running(name: &str) -> bool {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot.is_null() || snapshot == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = false;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more && !found {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            found = String::from_utf16_lossy(&entry.szExeFile[..len]).eq_ignore_ascii_case(name);
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        found
    }
}

thread_local! {
    static TYPED: std::cell::RefCell<Vec<u16>> = const { std::cell::RefCell::new(Vec::new()) };
}

unsafe extern "system" fn on_message(code: i32, wp: usize, lp: isize) -> isize {
    unsafe {
        if code >= 0 && wp == PM_REMOVE as usize {
            let msg = &*(lp as *const MSG);
            if msg.message == WM_CHAR {
                TYPED.with_borrow_mut(|t| t.push(msg.wParam as u16));
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, wp, lp)
    }
}

/// Records the characters Windows produces on this thread (WM_CHAR), after its own
/// handling of AltGr and dead keys. Call once on the window's thread.
pub fn capture_typing() {
    unsafe { SetWindowsHookExW(WH_GETMESSAGE, Some(on_message), std::ptr::null_mut(), GetCurrentThreadId()) };
}

/// Swaps egui's text input for what Windows typed. egui drops every character typed
/// while Ctrl is down, and AltGr is Ctrl+Alt on Windows, so "@", "#", "€" or "ß" went
/// missing and a master password containing one never matched.
pub fn typed_text(raw: &mut eframe::egui::RawInput) {
    let units = TYPED.take();
    raw.events.retain(|e| !matches!(e, eframe::egui::Event::Text(_)));
    let text = text_from_units(&units);
    if !text.is_empty() {
        raw.events.push(eframe::egui::Event::Text(text));
    }
}

fn text_from_units(units: &[u16]) -> String {
    char::decode_utf16(units.iter().copied())
        .filter_map(Result::ok)
        .filter(|c| !c.is_control())
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn keeps_printable_characters_only() {
        // "a@é😀", then backspace, Ctrl+V and Enter as WM_CHAR sends them.
        let mut units: Vec<u16> = "a@é😀".encode_utf16().collect();
        units.extend([0x08, 0x16, 0x0d]);
        assert_eq!(super::text_from_units(&units), "a@é😀");
    }
}

#[cfg(test)]
mod focus_tests {
    use super::*;
    #[test]
    fn needs_stable_focus_and_released_modifiers() {
        let mut f = Focus::default();
        for (here, held) in [(false, false), (true, true), (true, false), (true, true), (true, false)] {
            assert!(!f.ready(here, held, Duration::ZERO).unwrap());
        }
        assert!(f.ready(true, false, Duration::from_millis(50)).unwrap());
        assert!(f.ready(false, false, Duration::from_millis(60)).is_err());
        assert!(Focus::default().ready(true, true, Duration::from_millis(500)).is_err());
    }
}
