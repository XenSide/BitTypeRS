//! Synthetic UI test. No vault, hotkey, tray icon or injected input. Passive by default.
use crate::{
    picker::{Aim, Picker, Recent},
    tray::{Event, Tray},
    vault::Entry,
    win::Target,
};
use std::{
    sync::OnceLock,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::DwmFlush, Gdi::*},
    UI::{Shell::*, WindowsAndMessaging::*},
};

pub fn active() -> bool {
    static MODE: OnceLock<bool> = OnceLock::new();
    *MODE.get_or_init(|| {
        matches!(
            std::env::args().nth(1).as_deref(),
            Some(
                "--bench-secondary"
                    | "--picker-secondary"
                    | "--unlock-secondary"
                    | "--notice-secondary"
            )
        )
    })
}
pub fn focus() -> bool {
    active()
        && std::env::var_os("BITTYPERS_BENCH_FOCUS").is_some()
        && std::env::args().nth(1).as_deref() == Some("--picker-secondary")
}
fn mark(seq: u64, label: &str) {
    eprintln!(
        "{seq} {label} {}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_micros()
    );
}
unsafe extern "system" fn monitor(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> i32 {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        if GetMonitorInfoW(h, &mut info) != 0 && info.dwFlags & 1 == 0 {
            *(data as *mut RECT) = info.rcWork;
            return 0;
        }
    }
    1
}
fn work() -> RECT {
    let mut area = RECT::default();
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(monitor),
            (&raw mut area) as isize,
        )
    };
    if area.right <= area.left {
        std::process::exit(4)
    }
    area
}
unsafe extern "system" fn constrain(
    hwnd: HWND,
    msg: u32,
    wp: usize,
    lp: isize,
    _: usize,
    _: usize,
) -> isize {
    unsafe {
        if msg == WM_MOUSEACTIVATE && !focus() {
            return MA_NOACTIVATEANDEAT as isize;
        }
        if msg == WM_DISPLAYCHANGE {
            std::process::exit(5)
        }
        if msg == WM_WINDOWPOSCHANGING {
            let pos = &mut *(lp as *mut WINDOWPOS);
            let area = work();
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r) == 0 {
                std::process::exit(6)
            }
            let (w, h) = if pos.flags & SWP_NOSIZE == 0 {
                (pos.cx, pos.cy)
            } else {
                (r.right - r.left, r.bottom - r.top)
            };
            if w <= 0
                || h <= 0
                || w + 100 > area.right - area.left
                || h + 100 > area.bottom - area.top
            {
                std::process::exit(7)
            }
            pos.flags &= !SWP_NOMOVE;
            if !focus() {
                pos.flags |= SWP_NOACTIVATE;
            }
            pos.x = area.left + (area.right - area.left - w) / 2;
            pos.y = area.top + (area.bottom - area.top - h) / 2;
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}
pub fn guard(hwnd: HWND) {
    unsafe {
        if hwnd.is_null()
            || IsWindowVisible(hwnd) != 0
            || SetWindowSubclass(hwnd, Some(constrain), 1, 0) == 0
        {
            std::process::exit(8)
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32
            | WS_EX_TOOLWINDOW
            | if focus() {
                0
            } else {
                WS_EX_NOACTIVATE | WS_EX_TRANSPARENT
            };
        SetWindowLongW(hwnd, GWL_EXSTYLE, ex as i32);
        if !focus() && GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_NOACTIVATE == 0 {
            std::process::exit(9)
        }
    }
    place(hwnd);
}
pub fn place(hwnd: HWND) {
    unsafe {
        if SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOSIZE) == 0 {
            std::process::exit(10)
        }
    }
    verify(hwnd);
}
fn verify(hwnd: HWND) {
    let a = work();
    let mut r = RECT::default();
    unsafe {
        if GetWindowRect(hwnd, &mut r) == 0
            || r.left < a.left
            || r.top < a.top
            || r.right > a.right
            || r.bottom > a.bottom
            || (!focus() && GetForegroundWindow() == hwnd)
        {
            std::process::exit(11)
        }
    }
}
pub fn presented(hwnd: HWND, seq: u64) {
    verify(hwnd);
    unsafe {
        if IsWindowVisible(hwnd) == 0 || DwmFlush() != 0 {
            std::process::exit(12)
        }
    }
    if focus() {
        eprintln!("focus={} ", unsafe { GetForegroundWindow() == hwnd });
    }
    mark(seq, "flush");
}
/// Exercise repeated notices on the same thread as a synthetic tray.
pub fn notices() -> Result<(), String> {
    let tray = Tray::new()?;
    let message =
        "A long message that wraps onto another line.\nCheck your settings and try again.";
    for _ in 0..4 {
        crate::picker::direct2d::notice("Couldn’t start BitTypeRS", message)
            .map_err(|e| e.to_string())?;
    }
    // Lock while a fifth notice is up. The panel must close on its own and
    // the outer loop must still receive the lock.
    unsafe {
        PostMessageW(
            tray.hwnd(),
            WM_WTSSESSION_CHANGE,
            WTS_SESSION_LOCK as usize,
            0,
        )
    };
    crate::picker::direct2d::notice("Auto-Type stopped", "Test lock").map_err(|e| e.to_string())?;
    if tray.wait() != Event::Lock {
        return Err("Notice interrupted the tray loop".into());
    }
    crate::picker::direct2d::shortcut(tray.hwnd(), crate::hotkey::Kind::AutoType)
        .map_err(|e| e.to_string())
}
pub fn run() -> Result<(), String> {
    let _ = work();
    let tray = Tray::new()?;
    let entries: Vec<_> = (0..170)
        .map(|i| Entry {
            id: i.to_string(),
            name: format!("Workspace {:02}", i + 1),
            user: format!("person{}@example.test", i + 1),
            folder: "Personal".into(),
            template: "{USERNAME}".into(),
            host: None,
            totp: true,
            rules: vec![],
            uris: vec![],
            url: String::new(),
        })
        .collect();
    let target = Target::fake("Example sign-in", "example.exe");
    let mut recent = Recent::new();
    let mut picker: Option<Picker> = None;
    for seq in 1..=4 {
        let aim = Aim::new(&entries, &target, &recent, seq);
        tray.cancel_release();
        mark(seq, "start");
        if let Some(p) = picker.as_mut() {
            p.retarget(&aim)?;
        } else {
            picker = Some(Picker::open(
                &entries,
                false,
                String::new(),
                &aim,
                tray.hwnd(),
            )?);
        }
        let p = picker.as_mut().unwrap();
        if tray.wait() != Event::Picked {
            return Err("expected choice".into());
        }
        let (id, field, epoch) = p.take().ok_or("picker exited")?;
        assert_eq!(epoch, seq);
        assert_eq!(field, if seq == 1 { "{USERNAME}" } else { "{PASSWORD}" });
        assert_eq!(id, "2");
        recent.insert(target.exe.clone(), (id, vec![]));
        if !tray.park_picker() {
            return Err("timer failed".into());
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    if std::env::args().any(|a| a == "--expiry") {
        let before = Instant::now();
        if tray.wait() != Event::ReleasePicker {
            return Err("expected timeout".into());
        }
        let elapsed = before.elapsed().as_millis() + 120;
        eprintln!("expiry {elapsed} ms");
        if !(9900..=11500).contains(&elapsed) {
            return Err("unexpected picker lifetime".into());
        }
    }
    drop(picker);
    Ok(())
}
