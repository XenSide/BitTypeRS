#![windows_subsystem = "windows"]
mod bench;
mod hotkey;
mod icons;
mod log;
mod matching;
mod picker;
mod sequence;
mod tray;
mod unlock;
mod vault;
mod win;

use std::{
    sync::{Arc, mpsc},
    time::Instant,
};
use tray::Event;
use vault::{Entry, Vault};
use windows_sys::Win32::UI::{
    HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
    WindowsAndMessaging::PostMessageW,
};

fn main() {
    // Every mode runs this exe (tray, picker, unlock prompt), so each closes itself
    // before it holds a key, a password or a login.
    if let Err(e) = win::harden(unsafe { windows_sys::Win32::System::Threading::GetCurrentProcess() }) {
        log::line(&format!("not hardened: {e}"));
    }
    // Set this before the tray creates its hidden window. Notices share its thread.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    log::catch_panics(|message| report("Unexpected error", message));
    let result = match std::env::args().nth(1).as_deref() {
        Some("--bench-secondary") => bench::run(),
        Some("--notice-secondary") => bench::notices(),
        Some("--picker" | "--picker-secondary") => picker::child(),
        Some("--unlock" | "--unlock-secondary") => unlock::child(),
        _ => run(),
    };
    if let Err(message) = result {
        log::line(&format!("exit: {message}"));
        report("Couldn’t start BitTypeRS", &message);
        std::process::exit(1)
    }
}

fn run() -> Result<(), String> {
    let demo = std::env::args().any(|a| a == "--demo");
    let tray = tray::Tray::new()?;
    log::line("started");
    // Start locked and unlock on the first shortcut, when the desktop app is most likely
    // unlocked too. That hotkey's window then gets the picker right after unlocking.
    let mut pending = None;
    let mut waiting = !demo;
    loop {
        tray.set_locked(true);
        while waiting {
            match tray.wait() {
                Event::Open => {
                    pending = tray.target();
                    waiting = false;
                }
                Event::Quit => {
                    log::line("exit while locked");
                    return Ok(());
                }
                _ => {}
            }
        }
        waiting = true;
        log::line("unlocking");
        let started = Instant::now();
        match Vault::open(demo) {
            Ok(vault) => {
                log::line(&format!("unlocked in {} ms", started.elapsed().as_millis()));
                let quit = serve(&tray, &vault, pending.take());
                vault.lock();
                log::line("locked");
                match quit {
                    Ok(true) => return Ok(()),
                    Ok(false) => {}
                    Err(e) => {
                        tray.set_locked(true);
                        report("Couldn’t load logins", &e);
                    }
                }
            }
            Err(e) => {
                log::line(&format!("unlock failed after {} ms: {e}", started.elapsed().as_millis()));
                report("Couldn’t unlock the vault", &e)
            }
        }
    }
}

/// Runs until the vault should lock. Returns true when the user quit.
fn serve(tray: &tray::Tray, vault: &Vault, mut next: Option<win::Target>) -> Result<bool, String> {
    tray.set_policy(vault.lock_policy());
    tray.set_locked(false);
    // Listing the vault takes a CLI start (about a second), so the picker opens at once
    // and shows "Unlocking vault…" until the list arrives. A sync with the server follows
    // in the same background thread and swaps in the fresh list.
    let mut entries: Arc<Vec<Entry>> = Arc::default();
    let mut loading = true;
    let (send, refreshed) = mpsc::channel();
    let (background, notify) = (vault.clone(), tray.hwnd() as usize);
    std::thread::spawn(move || {
        let post = |list: Result<Vec<Entry>, String>| {
            let ok = list.is_ok();
            if send.send(list).is_ok() {
                unsafe { PostMessageW(notify as _, tray::REFRESHED, 0, 0) };
            }
            ok
        };
        let started = Instant::now();
        let first = background.list();
        log::line(&format!("listed {:?} logins in {} ms", first.as_ref().map(Vec::len), started.elapsed().as_millis()));
        if post(first) {
            let started = Instant::now();
            let synced = background.sync();
            log::line(&format!("background sync ok={} in {} ms", synced.is_ok(), started.elapsed().as_millis()));
            if synced.is_ok() {
                post(synced);
            }
        }
    });
    // Remembered by login id, so a refreshed list keeps the memory.
    let mut recent = picker::Recent::new();
    let mut picker: Option<picker::Picker> = None;
    let mut target: Option<(u64, win::Target)> = None;
    let mut seq = 0;
    println!("Ready. {} to choose a login.", hotkey::Kind::AutoType.shortcut());
    loop {
        let event = if next.is_some() { Event::Open } else { tray.wait() };
        match event {
            Event::Refreshed => {
                while let Ok(list) = refreshed.try_recv() {
                    match list {
                        Ok(list) => entries = Arc::new(list),
                        // Close the loading screen and lock before showing the error.
                        Err(e) if loading => return Err(e),
                        Err(e) => log::line(&format!("refresh failed: {e}")),
                    }
                    loading = false;
                }
                if let Some(p) = picker.as_mut() {
                    let aim = target.as_ref().map(|(seq, t)| picker::Aim::new(&entries, t, &recent, *seq));
                    let _ = p.refresh(&entries, aim);
                }
            }
            Event::Open => {
                let Some(t) = next.take().or_else(|| tray.target()) else {
                    continue;
                };
                seq += 1;
                let aim = picker::Aim::new(&entries, &t, &recent, seq);
                // A hotkey while the picker is open moves it to the new window.
                tray.cancel_release();
                let reused = picker.as_mut().is_some_and(|p| p.retarget(&aim).is_ok());
                if !reused {
                    let started = Instant::now();
                    match picker::Picker::open(&entries, loading, vault.icon_base(), &aim, tray.hwnd()) {
                        Ok(p) => picker = Some(p),
                        Err(e) => {
                            report("Couldn’t open the picker", &e);
                            continue;
                        }
                    }
                    log::line(&format!("picker launched in {} ms", started.elapsed().as_millis()));
                }
                target = Some((seq, t));
            }
            Event::Picked => {
                if picker.as_ref().is_some_and(|p| p.pid() != tray::picked_pid()) {
                    continue;
                }
                let Some((id, template, made_for)) = picker.as_mut().and_then(|p| p.take()) else {
                    // EOF without a choice (Escape or an unexpected exit).
                    tray.cancel_release();
                    picker = None;
                    target = None;
                    continue;
                };
                if target.as_ref().is_none_or(|(current, _)| *current != made_for) {
                    continue;
                }
                let (_, target) = target.take().unwrap();
                if !tray.park_picker() {
                    picker = None;
                }
                let Some(entry) = entries.iter().find(|e| e.id == id) else { continue };
                let perform = || {
                    let actions = sequence::parse(&template)?;
                    let values = if actions.iter().any(|a| matches!(a, sequence::Action::Password | sequence::Action::Totp)) {
                        in_parallel(|| target.restore(), || vault.resolve(entry, &actions))?
                    } else {
                        target.restore()?;
                        vault.resolve(entry, &actions)?
                    };
                    target.fill(entry, &values, &actions)
                };
                match perform() {
                    Ok(()) => {
                        let matched = matching::Window::new(&target.title, &target.exe).ranked(&entries);
                        let then = matched.iter().map(|&i| entries[i].id.clone()).collect();
                        recent.insert(target.exe.to_lowercase(), (entry.id.clone(), then));
                        tray.reset();
                    }
                    Err(e) => report("Auto-Type stopped", &e),
                }
            }
            Event::ReleasePicker => {
                if target.is_none() {
                    picker = None;
                }
            }
            Event::Quit => {
                log::line("exit while unlocked");
                return Ok(true);
            }
            Event::Lock => return Ok(false),
        }
    }
}

/// Only the requested fill owns the result. A cancelled restore still joins the
/// worker and drops its zeroizing values before returning to the tray loop.
fn in_parallel<T: Send>(
    restore: impl FnOnce() -> Result<(), String>,
    resolve: impl FnOnce() -> Result<T, String> + Send,
) -> Result<T, String> {
    std::thread::scope(|scope| {
        let worker = scope.spawn(resolve);
        let ready = restore();
        let values = worker.join().map_err(|_| "Could not read the login.")?;
        ready?;
        values
    })
}

fn report(title: &'static str, message: &str) {
    if message.is_empty() {
        return;
    }
    eprintln!("{message}");
    if !bench::active()
        && !std::env::args().any(|a| matches!(a.as_str(), "--demo" | "--picker" | "--unlock"))
        && let Err(e) = picker::direct2d::notice(title, message)
    {
        log::line(&format!("Could not display {title}: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lookup_overlaps_restore_and_cancellation_wins() {
        let (tx, rx) = mpsc::sync_channel(0);
        let result = in_parallel(
            || {
                rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
                Err("cancelled".into())
            },
            || {
                tx.send(()).unwrap();
                Ok(42)
            },
        );
        assert_eq!(result, Err("cancelled".into()));
        assert_eq!(in_parallel(|| Ok(()), || Ok(42)), Ok(42));
        assert_eq!(in_parallel(|| Ok(()), || Err::<(), _>("lookup".into())), Err("lookup".into()));
    }
}
