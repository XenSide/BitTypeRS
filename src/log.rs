//! Plain-text log at %LOCALAPPDATA%\BitTypeRS\bittypers.log: timings, errors and panics.
//! Never passwords, logins or window titles. It rolls over to bittypers.log.1 at 256 KB.
use std::{fs::OpenOptions, io::Write, path::PathBuf, sync::OnceLock, time::Instant};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

static START: OnceLock<Instant> = OnceLock::new();

pub fn line(text: &str) {
    if cfg!(test) {
        return;
    }
    let since = START.get_or_init(Instant::now).elapsed().as_millis();
    let Some(dir) = std::env::var_os("LOCALAPPDATA") else { return };
    let path = PathBuf::from(dir).join(r"BitTypeRS\bittypers.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 256 * 1024) {
        let _ = std::fs::rename(&path, path.with_extension("log.1"));
    }
    let mut now = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut now) };
    let role = std::env::args().nth(1).filter(|a| a.starts_with("--")).unwrap_or_else(|| "--tray".into());
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        // One write per line, so lines from parallel threads never interleave.
        let line = format!(
            "{}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {} {:>6} {:>7} ms  {text}
",
            now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond, now.wMilliseconds,
            &role[2..], std::process::id(), since,
        );
        let _ = file.write_all(line.as_bytes());
    }
}

/// Panics leave no trace in a windowed app; write them down before the process ends.
pub fn catch_panics(report: fn(&str)) {
    START.get_or_init(Instant::now);
    std::panic::set_hook(Box::new(move |info| {
        line(&format!("PANIC {info}"));
        report(&format!("BitTypeRS stopped because of a bug: {info}"));
    }));
}
