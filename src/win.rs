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

/// Keep DWM corners and a dark fallback when the backdrop is unavailable.
pub fn style_popup(hwnd: HWND) -> bool {
    dwm(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
    dwm(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND as u32);
    dwm(hwnd, DWMWA_BORDER_COLOR, 0x0042_4242);
    dwm(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, 1);
    if !transparency_enabled() {
        apply_accent(hwnd, false);
        dwm(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_NONE as u32);
        return false;
    }
    apply_accent(hwnd, true)
        || dwm(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            DWMSBT_TRANSIENTWINDOW as u32,
        )
}

fn transparency_enabled() -> bool {
    use windows_sys::{
        Win32::{System::Registry::*, UI::Accessibility::*},
        core::w,
    };
    unsafe {
        let mut hc = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        if SystemParametersInfoW(SPI_GETHIGHCONTRAST, hc.cbSize, (&raw mut hc).cast(), 0) != 0
            && hc.dwFlags & HCF_HIGHCONTRASTON != 0
        {
            return false;
        }
        let mut value = 1u32;
        let mut bytes = 4;
        let status = RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut value).cast(),
            &mut bytes,
        );
        status != 0 || value != 0
    }
}

// Request blur behind the whole popup, including while it is inactive.
// This optional user32 export is resolved at runtime. Unsupported systems
// can still use the standard transient backdrop or the opaque dark tint.
fn apply_accent(hwnd: HWND, enabled: bool) -> bool {
    use windows_sys::{
        Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress},
        core::{s, w},
    };
    #[repr(C)]
    struct Attribute {
        kind: u32,
        value: *const u32,
        bytes: usize,
    }
    type SetAttribute = unsafe extern "system" fn(HWND, *const Attribute) -> i32;
    unsafe {
        let Some(proc) = GetProcAddress(
            GetModuleHandleW(w!("user32.dll")),
            s!("SetWindowCompositionAttribute"),
        ) else {
            return false;
        };
        let set: SetAttribute = std::mem::transmute(proc);
        // WCA_ACCENT_POLICY with ACCENT_ENABLE_ACRYLICBLURBEHIND
        let policy = if enabled {
            [4u32, 0, 0x40161414, 0]
        } else {
            [0; 4]
        };
        let attr = Attribute {
            kind: 19,
            value: policy.as_ptr(),
            bytes: size_of_val(&policy),
        };
        set(hwnd, &attr) != 0
    }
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
/// Closes a process to other processes of this user, the way the Bitwarden desktop app
/// guards its own: they may still wait for it, end it and read its name, but not read its
/// memory, start threads in it or copy its handles. The OWNER RIGHTS entry also takes
/// away the owner's implicit right to rewrite this DACL. Tools elevated with
/// SeDebugPrivilege still get in. `process` needs WRITE_DAC.
pub fn harden(process: windows_sys::Win32::Foundation::HANDLE) -> Result<(), String> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{Authorization::*, DACL_SECURITY_INFORMATION, SetKernelObjectSecurity},
    };
    // 0x101001 = SYNCHRONIZE | PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION.
    let sddl: Vec<u16> = "D:(A;;0x101001;;;OW)(A;;0x1FFFFF;;;SY)\0".encode_utf16().collect();
    unsafe {
        let mut sd = std::ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) == 0 {
            return Err(format!("security descriptor: {}", std::io::Error::last_os_error()));
        }
        let ok = SetKernelObjectSecurity(process, DACL_SECURITY_INFORMATION, sd);
        let error = std::io::Error::last_os_error();
        LocalFree(sd);
        if ok == 0 { Err(format!("process DACL: {error}")) } else { Ok(()) }
    }
}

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

#[cfg(test)]
mod harden_tests {
    use super::*;
    use std::os::windows::io::AsRawHandle;
    #[test]
    fn other_processes_lose_memory_and_dacl_access() {
        let mut child = std::process::Command::new("ping").args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        harden(child.as_raw_handle() as _).unwrap();
        // A fresh OpenProcess goes through the new DACL; `child`'s own handle keeps full access.
        let opens = |rights| unsafe {
            let h = OpenProcess(rights, 0, child.id());
            if !h.is_null() {
                CloseHandle(h);
            }
            !h.is_null()
        };
        let denied = [PROCESS_VM_READ, PROCESS_VM_WRITE, PROCESS_CREATE_THREAD, PROCESS_DUP_HANDLE, WRITE_DAC_RIGHT];
        let allowed = [PROCESS_SYNCHRONIZE | PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION];
        let result = (denied.map(opens), allowed.map(opens));
        child.kill().unwrap();
        let _ = child.wait();
        assert_eq!(result, ([false; 5], [true]));
    }
    const WRITE_DAC_RIGHT: u32 = 0x40000;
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
