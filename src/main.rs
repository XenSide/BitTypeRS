#![windows_subsystem = "windows"]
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
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

fn main() {
    log::catch_panics(report);
    let result = match std::env::args().nth(1).as_deref() {
        Some("--picker") => picker::child(),
        Some("--unlock") => unlock::child(),
        _ => run(),
    };
    if let Err(message) = result {
        log::line(&format!("exit: {message}"));
        report(&message);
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
                if quit? {
                    return Ok(());
                }
            }
            Err(e) => {
                log::line(&format!("unlock failed after {} ms: {e}", started.elapsed().as_millis()));
                report(&e)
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
    println!("Ready. {} to choose a login.", tray::SHORTCUT);
    loop {
        let event = if next.is_some() { Event::Open } else { tray.wait() };
        match event {
            Event::Refreshed => {
                while let Ok(list) = refreshed.try_recv() {
                    match list {
                        Ok(list) => entries = Arc::new(list),
                        Err(e) if loading => {
                            report(&e);
                            return Ok(false);
                        }
                        Err(e) => log::line(&format!("refresh failed: {e}")),
                    }
                    loading = false;
                }
                if let (Some(p), Some((current, t))) = (picker.as_mut(), target.as_ref()) {
                    let _ = p.refresh(&entries, &picker::Aim::new(&entries, t, &recent, *current));
                }
            }
            Event::Open => {
                let Some(t) = next.take().or_else(|| tray.target()) else {
                    continue;
                };
                seq += 1;
                let aim = picker::Aim::new(&entries, &t, &recent, seq);
                // A hotkey while the picker is open moves it to the new window.
                let reused = picker.as_mut().is_some_and(|p| p.retarget(&aim).is_ok());
                if !reused {
                    let started = Instant::now();
                    match picker::Picker::open(&entries, loading, vault.icon_base(), &aim, tray.hwnd()) {
                        Ok(p) => picker = Some(p),
                        Err(e) => {
                            report(&e);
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
                let choice = picker.take().and_then(|mut p| p.take());
                let (Some((id, template, made_for)), Some((current, target))) = (choice, target.take()) else {
                    continue;
                };
                if made_for != current {
                    continue;
                }
                let Some(entry) = entries.iter().find(|e| e.id == id) else { continue };
                let perform = || {
                    let actions = sequence::parse(&template)?;
                    target.restore()?;
                    let values = vault.resolve(entry, &actions)?;
                    target.fill(entry, &values, &actions)
                };
                match perform() {
                    Ok(()) => {
                        let matched = matching::Window::new(&target.title, &target.exe).ranked(&entries);
                        let then = matched.iter().map(|&i| entries[i].id.clone()).collect();
                        recent.insert(target.exe.to_lowercase(), (entry.id.clone(), then));
                        tray.reset();
                    }
                    Err(e) => report(&e),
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

fn report(message: &str) {
    if message.is_empty() {
        return;
    }
    eprintln!("{message}");
    if !std::env::args().any(|a| a == "--demo" || a == "--picker" || a == "--unlock") {
        let text: Vec<u16> = message.encode_utf16().chain([0]).collect();
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                windows_sys::core::w!("BitTypeRS"),
                // MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST: a hidden dialog blocks the shortcut.
                0x30 | 0x1_0000 | 0x4_0000,
            );
        }
    }
}
