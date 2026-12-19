//! The tray sends metadata and target updates to a short-lived native picker.
//! Choices travel back by id. Closing the pipe also closes a parked picker.
use crate::{
    bench,
    icons::Icons,
    matching, tray,
    vault::Entry,
    win::{self, Target},
};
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
    UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, PostMessageW, SW_HIDE, ShowWindow, WM_PAINT,
    },
};

pub(crate) mod direct2d;

pub(crate) const WIDTH: f32 = 640.;
pub(crate) const HEADER: f32 = 58.;
pub(crate) const SECTION: f32 = 30.;
const ROW: f32 = 38.;
pub(crate) const FOOTER: f32 = 50.;
const MAX_ROWS: usize = 8;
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
    pub fn open(
        entries: &[Entry],
        loading: bool,
        icons: String,
        aim: &Aim,
        notify: HWND,
    ) -> Result<Self, String> {
        let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
            .arg(if bench::active() {
                "--picker-secondary"
            } else {
                "--picker"
            })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(if bench::active() {
                Stdio::inherit()
            } else {
                Stdio::null()
            })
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
        let mut picker = Self {
            child,
            stdin,
            choice,
        };
        picker.send(&Init {
            entries: entries.to_vec(),
            icons,
            loading,
        })?;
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
        self.send(&Update {
            entries: None,
            aim: Some(aim.clone()),
        })
    }
    /// New logins for the same target, after unlocking or a background sync.
    pub fn refresh(&mut self, entries: &[Entry], aim: Option<Aim>) -> Result<(), String> {
        self.send(&Update {
            entries: Some(entries.to_vec()),
            aim,
        })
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

struct View {
    parked: bool,
    entries: Vec<Entry>,
    loading: bool,
    icons: Icons,
    aim: Aim,
    inbox: Arc<Mutex<Inbox>>,
    matches: Vec<usize>,
    all: bool,
    query: String,
    selected: usize,
    scroll: bool,
    hwnd: HWND,
}

enum Incoming {
    Idle,
    Refresh,
    Retarget,
}

impl View {
    fn receive(&mut self) -> Result<Incoming, ()> {
        let (aim, entries, gone) = {
            let mut inbox = self.inbox.lock().unwrap();
            (inbox.aim.take(), inbox.entries.take(), inbox.gone)
        };
        if gone {
            return Err(());
        }
        if entries.is_none() && aim.is_none() {
            return Ok(Incoming::Idle);
        }
        // Keep the selected login by id if a background sync reorders the list.
        let selected = if entries.is_some() && !self.parked && !self.loading {
            self.visible()
                .get(self.selected)
                .map(|&i| self.entries[i].id.clone())
        } else {
            None
        };
        let first = self.loading;
        if let Some(entries) = entries {
            self.entries = entries;
            self.loading = false;
            self.scroll = true;
        }
        if let Some(aim) = aim {
            if aim.seq != self.aim.seq {
                self.retarget(aim);
                return Ok(Incoming::Retarget);
            } else {
                // A refresh for this target preserves the search and selection.
                self.matches = aim
                    .matches
                    .iter()
                    .copied()
                    .filter(|&i| i < self.entries.len())
                    .collect();
                if first {
                    (self.all, self.selected) =
                        initial_scope(&aim.matches, aim.previous, self.entries.len());
                }
                self.aim = aim;
            }
        }
        if let Some(id) = selected {
            self.selected = self
                .visible()
                .iter()
                .position(|&i| self.entries[i].id == id)
                .unwrap_or(0);
        }
        Ok(Incoming::Refresh)
    }

    fn retarget(&mut self, aim: Aim) {
        (self.all, self.selected) = initial_scope(&aim.matches, aim.previous, self.entries.len());
        self.matches = aim
            .matches
            .iter()
            .copied()
            .filter(|&i| i < self.entries.len())
            .collect();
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

    fn submit(&mut self, idx: usize, action: Option<&str>) {
        let e = &self.entries[idx];
        let pick = Pick {
            id: e.id.clone(),
            template: action.unwrap_or(&e.template).into(),
            seq: self.aim.seq,
        };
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
    let mut view = View {
        parked: false,
        entries: init.entries,
        loading: init.loading,
        icons,
        aim: Aim {
            title: String::new(),
            exe: String::new(),
            window: 0,
            matches: vec![],
            previous: None,
            seq: 0,
        },
        inbox: inbox.clone(),
        matches: vec![],
        all: false,
        query: String::new(),
        selected: 0,
        scroll: true,
        hwnd: std::ptr::null_mut(),
    };
    view.retarget(aim);
    direct2d::picker(view).map_err(|e| e.to_string())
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
        let then = fresh
            .matches
            .iter()
            .map(|&i| entries[i].id.clone())
            .collect();
        let recent = Recent::from([("firefox.exe".into(), (entries[steam].id.clone(), then))]);
        assert_eq!(
            Aim::new(&entries, &github, &recent, 2).previous,
            Some(steam)
        );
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
