#![windows_subsystem = "windows"]
mod icons;
mod matching;
mod picker;
mod sequence;
mod tray;
mod unlock;
mod vault;
mod win;

use std::collections::HashMap;
use tray::Event;
use vault::Vault;

fn main() {
    let result = match std::env::args().nth(1).as_deref() {
        Some("--picker") => picker::child(),
        Some("--unlock") => unlock::child(),
        _ => run(),
    };
    if let Err(message) = result {
        report(&message);
        std::process::exit(1)
    }
}

fn run() -> Result<(), String> {
    let demo = std::env::args().any(|a| a == "--demo");
    let tray = tray::Tray::new()?;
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
                Event::Quit => return Ok(()),
                _ => {}
            }
        }
        waiting = true;
        match Vault::open(demo).and_then(|v| Ok((v.list()?, v))) {
            Ok((entries, vault)) => {
                let quit = serve(&tray, &vault, &entries, pending.take());
                vault.lock();
                if quit? {
                    return Ok(());
                }
            }
            Err(e) => report(&e),
        }
    }
}

/// Runs until the vault should lock. Returns true when the user quit.
fn serve(
    tray: &tray::Tray,
    vault: &Vault,
    entries: &[vault::Entry],
    mut next: Option<win::Target>,
) -> Result<bool, String> {
    tray.set_policy(vault.lock_policy());
    tray.set_locked(false);
    // Entry indexes stay valid for this snapshot of the vault; they are forgotten at lock.
    let mut recent = HashMap::new();
    let mut picker: Option<picker::Picker> = None;
    let mut target = None;
    let mut seq = 0;
    println!("Ready. {} to choose a login.", tray::SHORTCUT);
    loop {
        let event = if next.is_some() { Event::Open } else { tray.wait() };
        match event {
            Event::Open => {
                let Some(t) = next.take().or_else(|| tray.target()) else {
                    continue;
                };
                seq += 1;
                let aim = picker::Aim::new(entries, &t, &recent, seq);
                // A hotkey while the picker is open moves it to the new window.
                let reused = picker.as_mut().is_some_and(|p| p.retarget(&aim).is_ok());
                if !reused {
                    match picker::Picker::open(entries, vault.icon_base(), &aim, tray.hwnd()) {
                        Ok(p) => picker = Some(p),
                        Err(e) => {
                            report(&e);
                            continue;
                        }
                    }
                }
                target = Some((seq, t));
            }
            Event::Picked => {
                if picker.as_ref().is_some_and(|p| p.pid() != tray::picked_pid()) {
                    continue;
                }
                let choice = picker.take().and_then(|mut p| p.take());
                let (Some((idx, template, made_for)), Some((current, target))) = (choice, target.take()) else {
                    continue;
                };
                if made_for != current {
                    continue;
                }
                let Some(entry) = entries.get(idx) else { continue };
                let perform = || {
                    let actions = sequence::parse(&template)?;
                    target.restore()?;
                    let values = vault.resolve(entry, &actions)?;
                    target.fill(entry, &values, &actions)
                };
                match perform() {
                    Ok(()) => {
                        recent.insert(target.exe.to_lowercase(), idx);
                        tray.reset();
                    }
                    Err(e) => report(&e),
                }
            }
            Event::Quit => return Ok(true),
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
