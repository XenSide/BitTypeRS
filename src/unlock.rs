//! Master password prompt, in a child process like the picker (`bittypers --unlock`).
//! A console prompt fails when Windows hands new consoles to Windows Terminal: the window
//! never shows and the CLI reads end-of-file. The password goes back to the parent over
//! a pipe, and from there to the `bw unlock` already waiting at its prompt, or to a new
//! `bw unlock --passwordenv` in that one child's environment.
use serde::{Deserialize, Serialize};
use std::{
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    process::{Command, Stdio},
};
use windows_sys::Win32::{
    System::Threading::CREATE_NO_WINDOW,
    UI::WindowsAndMessaging::{AllowSetForegroundWindow, GetForegroundWindow},
};
use zeroize::Zeroizing;

#[derive(Serialize, Deserialize)]
pub(crate) struct Ask {
    pub email: String,
    pub server: String,
    pub problem: String,
    pub window: usize,
}

/// Shows the prompt and returns the password, or None when the user cancels.
pub fn ask(email: &str, server: &str, problem: &str) -> Result<Option<Zeroizing<String>>, String> {
    let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .arg("--unlock")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Could not open the unlock prompt: {e}"))?;
    unsafe { AllowSetForegroundWindow(child.id()) };
    let ask = Ask {
        email: email.into(),
        server: server.into(),
        problem: problem.into(),
        window: unsafe { GetForegroundWindow() } as usize,
    };
    let mut line = serde_json::to_vec(&ask).map_err(|e| e.to_string())?;
    line.push(b'\n');
    let mut stdin = child.stdin.take().unwrap();
    stdin
        .write_all(&line)
        .map_err(|_| "The unlock prompt closed.")?;
    drop(stdin);
    let mut password = Zeroizing::new(String::new());
    let _ = BufReader::new(child.stdout.take().unwrap()).read_line(&mut password);
    let status = child.wait();
    crate::log::line(&format!(
        "unlock prompt closed: {status:?}, password entered: {}",
        !password.trim().is_empty()
    ));
    let len = password.trim_end_matches(['\r', '\n']).len();
    password.truncate(len);
    Ok((!password.is_empty()).then_some(password))
}

/// Child process entry point: `bittypers --unlock`.
pub fn child() -> Result<(), String> {
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    let ask: Ask =
        serde_json::from_str(&line).map_err(|_| "Expected the unlock request on stdin")?;
    crate::picker::direct2d::unlock(ask).map_err(|e| e.to_string())
}
