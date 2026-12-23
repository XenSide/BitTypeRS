use crate::sequence::{Action, DEFAULT};
use regex::RegexBuilder;
use std::os::windows::{io::AsRawHandle, process::CommandExt};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use serde::Deserialize;
use std::{
    io::{Read, Write},
    path::PathBuf,
    process::{Child, ChildStderr, Command, Output, Stdio},
};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

#[derive(Deserialize, Default, Zeroize, ZeroizeOnDrop)]
struct Login {
    username: Option<String>,
    password: Option<String>,
    totp: Option<String>,
    uris: Option<Vec<Uri>>,
}
#[derive(Deserialize, Zeroize)]
struct Uri {
    uri: Option<String>,
}
#[derive(Deserialize, Zeroize, ZeroizeOnDrop)]
struct Field {
    name: Option<String>,
    value: Option<String>,
}
#[derive(Deserialize)]
struct Item {
    id: String,
    name: String,
    login: Option<Login>,
    fields: Option<Vec<Field>>,
    #[serde(default)]
    reprompt: u32,
    #[serde(rename = "organizationId")]
    organization: Option<String>,
    #[serde(rename = "deletedDate")]
    deleted: Option<String>,
    #[serde(rename = "folderId")]
    folder: Option<String>,
}
#[derive(Deserialize)]
struct Folder {
    id: Option<String>,
    name: String,
}

#[derive(Clone, Debug, serde::Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub user: String,
    pub url: String,
    pub folder: String,
    pub template: String,
    pub rules: Vec<String>,
    pub uris: Vec<String>,
    /// Host of the first web URI, used for matching and the site icon.
    pub host: Option<String>,
    pub totp: bool,
}
impl Entry {
    /// Whether the picker can type this single field. Missing passwords only show when resolving.
    pub fn offers(&self, field: &str) -> bool {
        match field {
            "{USERNAME}" => !self.user.is_empty(),
            "{TOTP}" => self.totp,
            "{URL}" => !self.url.is_empty(),
            _ => true,
        }
    }
}

pub fn association(rule: &str, title: &str) -> bool {
    if rule.is_empty() || rule.len() > 512 {
        return false;
    }
    let pattern = if let Some(re) = rule.strip_prefix("//").and_then(|v| v.strip_suffix("//")) {
        re.to_owned()
    } else {
        format!(
            "^{}$",
            rule.split('*')
                .map(regex::escape)
                .collect::<Vec<_>>()
                .join(".*")
        )
    };
    RegexBuilder::new(&pattern)
        .case_insensitive(true)
        .size_limit(512 * 1024)
        .build()
        .is_ok_and(|r| r.is_match(title))
}
fn metadata(raw: &[u8], folders: &[Folder]) -> Result<Vec<Entry>, String> {
    let items: Vec<Item> =
        serde_json::from_slice(raw).map_err(|_| "Unexpected Bitwarden item data")?;
    let mut entries = Vec::new();
    for item in items {
        if item.deleted.is_some() || item.reprompt != 0 {
            continue;
        }
        let Some(login) = item.login else { continue };
        let user = login.username.clone().unwrap_or_default();
        let uris: Vec<_> = login
            .uris
            .iter()
            .flatten()
            .filter_map(|u| u.uri.clone())
            .collect();
        let url = uris
            .iter()
            .find(|u| u.starts_with("https://") || u.starts_with("http://"))
            .cloned()
            .unwrap_or_default();
        let host = crate::icons::domain(&url);
        let totp = login.totp.as_deref().is_some_and(|t| !t.is_empty());
        let mut template = if user.is_empty() {
            "{PASSWORD}{ENTER}"
        } else if login.password.as_deref().unwrap_or_default().is_empty() {
            "{USERNAME}{ENTER}"
        } else {
            DEFAULT
        }
        .to_owned();
        let mut rules = vec![];
        for f in item.fields.iter().flatten() {
            if let (Some(k), Some(v)) = (&f.name, &f.value) {
                if k.eq_ignore_ascii_case("Auto-Type")
                    && (item.organization.is_none() || v.eq_ignore_ascii_case("off"))
                {
                    template = v.clone()
                }
                if k.eq_ignore_ascii_case("Auto-Type Window") {
                    rules.push(v.clone())
                }
            }
        }
        if template.eq_ignore_ascii_case("off") {
            continue;
        }
        let folder = folders
            .iter()
            .find(|f| f.id.is_some() && f.id == item.folder)
            .map(|f| f.name.clone())
            .unwrap_or_default();
        entries.push(Entry {
            id: item.id,
            name: item.name,
            user,
            template,
            rules,
            uris,
            url,
            folder,
            host,
            totp,
        });
    }
    entries.sort_by_cached_key(|e| (e.name.to_lowercase(), e.user.to_lowercase()));
    Ok(entries)
}

pub fn demo_entries() -> Result<Vec<Entry>, String> {
    metadata(include_bytes!("demo.json"), &[])
}

#[derive(Clone)]
pub struct Vault {
    base: PathBuf,
    data: PathBuf,
    pub server: String,
    user: String,
    session: Zeroizing<String>,
    demo: bool,
}
pub struct Values {
    pub password: Zeroizing<String>,
    pub totp: Zeroizing<String>,
}

/// The Bitwarden desktop app's saved state, read straight from disk.
fn desktop_state() -> Option<serde_json::Value> {
    let file = PathBuf::from(std::env::var_os("APPDATA")?).join(r"Bitwarden\data.json");
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// Account and server from the CLI's own state file. Reading it costs nothing, where
/// `bw status` starts Node.js for about 650 ms.
struct Account {
    user: String,
    email: String,
    server: String,
}
fn account(data: &std::path::Path) -> Option<Account> {
    let state: serde_json::Value = serde_json::from_slice(&std::fs::read(data.join("data.json")).ok()?).ok()?;
    let user = state["global_account_activeAccountId"].as_str()?.to_owned();
    let email = state["global_account_accounts"][&user]["email"].as_str().unwrap_or_default().to_owned();
    let urls = |key: &str| state[key]["urls"]["base"].as_str().map(str::to_owned);
    let server = urls(&format!("user_{user}_environment_environment")).or_else(|| urls("global_environment_environment"))?;
    Some(Account { user, email, server })
}

/// Starts bw.exe and closes it to other processes like ours (`win::harden`): it holds
/// the session key and the decrypted vault while it runs.
// ponytail: std can't pass a security descriptor to CreateProcess, so the DACL lands a
// few microseconds after start; a process polling for bw.exe could open it in that gap.
// Spawn through CreateProcessW with lpProcessAttributes if that matters.
fn start(command: &mut Command) -> std::io::Result<Child> {
    let child = command.spawn()?;
    if let Err(e) = crate::win::harden(child.as_raw_handle() as _) {
        crate::log::line(&format!("bw.exe not hardened: {e}"));
    }
    Ok(child)
}
fn run(command: &mut Command) -> std::io::Result<Output> {
    start(command.stdout(Stdio::piped()))?.wait_with_output()
}

/// A `bw unlock` that got no key from the desktop app and now waits at its own password
/// prompt. Answering it saves a second Node.js start. Dropping it closes the process.
struct Prompt {
    child: Child,
    stderr: ChildStderr,
}
impl Prompt {
    fn answer(mut self, password: &str) -> std::io::Result<Output> {
        let mut line = Zeroizing::new(Vec::with_capacity(password.len() + 1));
        line.extend_from_slice(password.as_bytes());
        line.push(b'\n');
        // Borrowed, so the pipe stays open: the CLI gives up when its input ends.
        self.child.stdin.as_mut().ok_or(std::io::ErrorKind::BrokenPipe)?.write_all(&line)?;
        let (mut stdout, mut stderr) = (Vec::with_capacity(256), Vec::new());
        self.stderr.read_to_end(&mut stderr)?;
        self.child.stdout.as_mut().ok_or(std::io::ErrorKind::BrokenPipe)?.read_to_end(&mut stdout)?;
        Ok(Output { status: self.child.wait()?, stdout, stderr })
    }
}
impl Drop for Prompt {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
enum Unlock {
    Key(Zeroizing<Vec<u8>>),
    Prompt(Prompt),
}

impl Vault {
    fn command(&self) -> Command {
        let mut c = Command::new(self.base.join("bw.exe"));
        let root = self.base.join("root.pem");
        if root.is_file() {
            c.env("NODE_EXTRA_CA_CERTS", root);
        }
        c.env("BITWARDENCLI_APPDATA_DIR", &self.data)
            .env_remove("BW_SESSION")
            .env_remove("BW_CLIENTID")
            .env_remove("BW_CLIENTSECRET");
        if !self.session.is_empty() {
            c.env("BW_SESSION", self.session.as_str());
        }
        c
    }
    fn read(&self, args: &[&str]) -> Result<Zeroizing<Vec<u8>>, String> {
        let started = std::time::Instant::now();
        let out = run(self
            .command()
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .arg("--nointeraction")
            .stdin(Stdio::null())
            .stderr(Stdio::null()))
            .map_err(|_| "Cannot start bw.exe beside bittypers.exe")?;
        crate::log::line(&format!("bw {} {} in {} ms", args.join(" "), out.status, started.elapsed().as_millis()));
        let data = Zeroizing::new(out.stdout);
        if !out.status.success() {
            return Err(format!(
                "Bitwarden {} failed. Check your CLI login and permissions.",
                args[0]
            ));
        }
        Ok(data)
    }
    pub fn open(demo: bool) -> Result<Self, String> {
        let base: PathBuf = std::env::current_exe()
            .map_err(|_| "Application path")?
            .parent()
            .ok_or("Application path")?
            .into();
        let mut v = Self {
            base,
            data: PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA missing")?)
                .join("BitTypeRS/cli"),
            server: String::new(),
            user: String::new(),
            session: Zeroizing::default(),
            demo,
        };
        if demo {
            return Ok(v);
        }
        let Some(account) = account(&v.data) else {
            return Err("Sign in once with install.ps1, then start BitTypeRS again.".into());
        };
        let uri = url::Url::parse(&account.server).map_err(|_| "Configure an HTTPS server using install.ps1.")?;
        if uri.scheme() != "https" || uri.host_str().is_none() {
            return Err("Expected an HTTPS vault server.".into());
        }
        v.server = account.server.trim_end_matches('/').into();
        v.user = account.user;
        let host = uri.host_str().unwrap_or_default().to_owned();
        let mut problem = String::new();
        let mut prompt = None;
        let mut desktop = None;
        match v.unlock_with_desktop() {
            Some(Unlock::Key(key)) => desktop = Some(key),
            Some(Unlock::Prompt(waiting)) => prompt = Some(waiting),
            None => {}
        }
        let session = loop {
            if let Some(key) = desktop.take() {
                break key;
            }
            // An empty error means the user cancelled; the caller shows nothing.
            let password = crate::unlock::ask(&account.email, &host, &problem)?.ok_or_else(String::new)?;
            let started = std::time::Instant::now();
            // The first try goes to the CLI already waiting at its prompt, if there is one.
            let out = match prompt.take().map(|p| p.answer(&password)) {
                Some(Ok(out)) => out,
                _ => run(v
                    .command()
                    .args(["unlock", "--raw", "--nointeraction", "--passwordenv", "BITTYPERS_PASSWORD"])
                    .env("BITTYPERS_PASSWORD", password.as_str())
                    .creation_flags(CREATE_NO_WINDOW)
                    .stdin(Stdio::null())
                    .stderr(Stdio::piped()))
                    .map_err(|_| "Cannot start bw.exe beside bittypers.exe")?,
            };
            crate::log::line(&format!("bw unlock with password {} in {} ms", out.status, started.elapsed().as_millis()));
            let data = Zeroizing::new(out.stdout);
            if out.status.success() {
                break data;
            }
            let reason = String::from_utf8_lossy(&out.stderr);
            problem = match reason.trim() {
                // The CLI reports a wrong password as a failed decryption.
                r if r.to_lowercase().contains("invalid master password") || r.contains("decryption operation failed") => {
                    "Wrong master password. Try again.".into()
                }
                "" => "Unlock failed. Try again.".into(),
                // Last line: a prompt answered over the pipe leaves its own text before it.
                r => match r.lines().last() {
                    Some(l) if !l.contains('\x1b') => l.chars().take(90).collect(),
                    _ => "Unlock failed. Try again.".into(),
                },
            };
        };
        let key = std::str::from_utf8(&session)
            .map_err(|_| "Unexpected CLI output")?
            .trim()
            .rsplit(['\r', '\n'])
            .next()
            .unwrap_or("");
        if key.len() < 32
            || !key
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"+/=".contains(&c))
        {
            return Err("Invalid Bitwarden CLI unlock response.".into());
        }
        v.session.push_str(key);
        Ok(v)
    }
    /// Asks the unlocked Bitwarden desktop app for the key, the way `bw unlock` does when it
    /// gets no password: the desktop confirms with Windows Hello and answers over its IPC.
    /// Skipped when the desktop app is not running or has Windows Hello unlock off, since
    /// the attempt then only costs about two seconds before the password prompt.
    /// When the desktop declines anyway, the CLI falls back to its own password prompt;
    /// that prompt is the signal to show ours, and the same process then takes the password.
    fn unlock_with_desktop(&self) -> Option<Unlock> {
        let local = std::env::var_os("LOCALAPPDATA")?;
        if !PathBuf::from(local).join(r"Programs\Bitwarden\desktop_proxy.exe").is_file() {
            return None;
        }
        let key = format!("user_{}_biometricSettings_biometricUnlockEnabled", self.user);
        let hello = desktop_state().is_some_and(|state| state[&key] == serde_json::Value::Bool(true));
        if !hello || !crate::win::process_running("Bitwarden.exe") {
            crate::log::line("desktop unlock skipped: desktop app closed or Windows Hello unlock off");
            return None;
        }
        self.unlock_or_prompt()
    }
    /// Runs `bw unlock` until it has a key or stands at its password prompt.
    fn unlock_or_prompt(&self) -> Option<Unlock> {
        let started = std::time::Instant::now();
        let mut child = start(
            self.command()
                .args(["unlock", "--raw"])
                .env_remove("BW_NOINTERACTION")
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        )
        .ok()?;
        let mut stderr = child.stderr.take()?;
        let mut seen = Vec::new();
        let mut buffer = [0; 256];
        while let Ok(n @ 1..) = stderr.read(&mut buffer) {
            seen.extend_from_slice(&buffer[..n]);
            if seen.windows(15).any(|w| w == b"Master password") {
                crate::log::line(&format!("desktop unlock declined in {} ms", started.elapsed().as_millis()));
                return Some(Unlock::Prompt(Prompt { child, stderr }));
            }
        }
        let out = child.wait_with_output().ok()?;
        crate::log::line(&format!("desktop unlock {} in {} ms", out.status, started.elapsed().as_millis()));
        let key = Zeroizing::new(out.stdout);
        out.status.success().then_some(Unlock::Key(key))
    }
    /// The Bitwarden desktop app's vault timeout for this account, when it has one.
    pub fn lock_policy(&self) -> crate::tray::Policy {
        let key = format!("user_{}_vaultTimeoutSettings_vaultTimeout", self.user);
        match desktop_state() {
            Some(state) if !self.demo && !self.user.is_empty() && state.get(&key).is_some() => {
                crate::tray::Policy::from_desktop(&state[&key])
            }
            _ => crate::tray::Policy::DEFAULT,
        }
    }
    /// Vaultwarden and Bitwarden serve site icons at {server}/icons/{domain}/icon.png.
    pub fn icon_base(&self) -> String {
        if self.demo {
            "https://icons.bitwarden.net".into()
        } else {
            format!("{}/icons", self.server)
        }
    }
    pub fn lock(&self) {
        if !self.demo {
            let _ = self.read(&["lock"]);
        }
    }
    /// Both lists come from the local cache, so they run side by side.
    pub fn list(&self) -> Result<Vec<Entry>, String> {
        if self.demo {
            return demo_entries();
        }
        let (folders, items) = std::thread::scope(|scope| {
            let folders = scope.spawn(|| self.read(&["list", "folders"]));
            let items = self.read(&["list", "items"]);
            (folders.join().unwrap_or_else(|_| Err("Folder list crashed".into())), items)
        });
        let folders = serde_json::from_slice::<Vec<Folder>>(&folders?).map_err(|_| "Unexpected folder data")?;
        metadata(&items?, &folders)
    }
    /// Pulls server changes, then lists again. Runs in the background after unlocking.
    pub fn sync(&self) -> Result<Vec<Entry>, String> {
        if self.demo {
            return demo_entries();
        }
        self.read(&["sync"])?;
        self.list()
    }
    pub fn resolve(&self, e: &Entry, actions: &[Action]) -> Result<Values, String> {
        let mut values = Values {
            password: Zeroizing::default(),
            totp: Zeroizing::default(),
        };
        // `bw get totp` only exits with 1 here, like any other failure, so say it before asking.
        if actions.contains(&Action::Totp) && !e.totp {
            return Err("No TOTP code is saved for this login.".into());
        }
        if actions.contains(&Action::Password) {
            if self.demo {
                values.password.push_str(match e.id.as_str() {
                    "1" => "DemoPersonal!",
                    "2" => "Demo+{Tab}42!",
                    _ => "DemoStudio!",
                })
            } else {
                let item: Item = serde_json::from_slice(&self.read(&["get", "item", &e.id])?)
                    .map_err(|_| "Invalid item")?;
                let login = item.login.ok_or("Login unavailable")?;
                if item.id != e.id
                    || item.deleted.is_some()
                    || item.reprompt != 0
                    || login.username.as_deref().unwrap_or("") != e.user
                {
                    return Err("Login changed. Reopen Auto-Type.".into());
                }
                values
                    .password
                    .push_str(login.password.as_deref().unwrap_or(""));
            }
            if values.password.is_empty() {
                return Err("No password for this entry".into());
            }
        }
        if actions.contains(&Action::Totp) {
            if self.demo {
                values.totp.push_str("123456")
            } else {
                values.totp.push_str(
                    std::str::from_utf8(&self.read(&["get", "totp", &e.id])?)
                        .map_err(|_| "TOTP unavailable")?
                        .trim(),
                )
            }
            if values.totp.is_empty() {
                return Err("No TOTP for this entry".into());
            }
        }
        Ok(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn associations() {
        assert!(association("Log*in", "LOGin"));
        assert!(!association("Log?in", "Logxin"));
        assert!(association("//login [0-9]+//", "Login 42 - Client"));
        assert!(!association("//[//", "Login"));
        let e = demo_entries().unwrap();
        assert!(e.iter().any(|e| e.totp) && e.iter().all(|e| e.user.ends_with("example.test")));
    }
    #[test]
    fn reads_account_without_starting_the_cli() {
        let dir = std::env::temp_dir().join(format!("bittypers-account-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let state = r#"{"global_account_activeAccountId":"u1","global_account_accounts":{"u1":{"email":"me@example.test"}},
            "user_u1_environment_environment":{"urls":{"base":"https://vault.example.test"}}}"#;
        std::fs::write(dir.join("data.json"), state).unwrap();
        let a = account(&dir).unwrap();
        assert_eq!((a.user.as_str(), a.email.as_str(), a.server.as_str()), ("u1", "me@example.test", "https://vault.example.test"));
        std::fs::write(dir.join("data.json"), "{}").unwrap();
        assert!(account(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Performance regression guard: every CLI call pays a Node.js start, so the two
    /// lists must run side by side. Uses examples/fake_bw.rs, which `cargo test` builds.
    #[test]
    fn lists_run_in_parallel() {
        let examples = std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join("examples");
        let fake = examples.join("fake_bw.exe");
        assert!(fake.is_file(), "build the fake CLI first: cargo test builds examples/fake_bw.rs");
        let dir = std::env::temp_dir().join(format!("bittypers-perf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(&fake, dir.join("bw.exe")).unwrap();
        let vault = Vault {
            base: dir.clone(),
            data: dir.clone(),
            server: String::new(),
            user: "u1".into(),
            session: Zeroizing::new("A".repeat(88)),
            demo: false,
        };
        let started = std::time::Instant::now();
        let entries = vault.list().unwrap();
        let elapsed = started.elapsed();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(entries[0].folder, "Games");
        // Two serial calls take at least 800 ms; parallel ones about 400 ms.
        assert!(elapsed < std::time::Duration::from_millis(700), "list took {elapsed:?}");
    }

    /// The CLI that asked the desktop app must take the password itself: a second start
    /// costs about a second, and several on a busy PC.
    #[test]
    fn one_cli_start_takes_the_password() {
        let examples = std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join("examples");
        let dir = std::env::temp_dir().join(format!("bittypers-prompt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(examples.join("fake_bw.exe"), dir.join("bw.exe")).unwrap();
        let vault = Vault {
            base: dir.clone(),
            data: dir.clone(),
            server: String::new(),
            user: "u1".into(),
            session: Zeroizing::default(),
            demo: false,
        };
        let prompt = || match vault.unlock_or_prompt() {
            Some(Unlock::Prompt(p)) => p,
            _ => panic!("expected the password prompt"),
        };
        let good = prompt().answer("p@ss wörd€").unwrap();
        assert!(good.status.success());
        assert_eq!(good.stdout, "A".repeat(88).as_bytes());
        let bad = prompt().answer("wrong").unwrap();
        assert!(!bad.status.success());
        assert!(String::from_utf8_lossy(&bad.stderr).contains("decryption operation failed"));
        // Cancelling drops the prompt, which must end the process and free its exe.
        drop(prompt());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_fields_are_not_offered() {
        let mut e = demo_entries().unwrap().into_iter().find(|e| !e.totp && !e.url.is_empty()).unwrap();
        let offered = |e: &Entry| ["{USERNAME}", "{PASSWORD}", "{TOTP}", "{URL}"].map(|f| e.offers(f));
        assert_eq!(offered(&e), [true, true, false, true]);
        (e.totp, e.user, e.url) = (true, String::new(), String::new());
        assert_eq!(offered(&e), [false, true, true, false]);
    }

    #[test]
    fn a_login_without_totp_says_so() {
        let vault = Vault {
            base: PathBuf::new(),
            data: PathBuf::new(),
            server: String::new(),
            user: String::new(),
            session: Zeroizing::default(),
            demo: true,
        };
        let entries = demo_entries().unwrap();
        let resolve = |totp| vault.resolve(entries.iter().find(|e| e.totp == totp).unwrap(), &[Action::Password, Action::Totp]);
        assert_eq!(resolve(false).err().unwrap(), "No TOTP code is saved for this login.");
        assert_eq!(resolve(true).unwrap().totp.as_str(), "123456");
    }

    #[test]
    fn protected_items_are_skipped() {
        let data=br#"[{"id":"1","name":"private","login":{},"reprompt":1},{"id":"2","name":"old","login":{},"deletedDate":"x"},{"id":"3","name":"off","login":{},"fields":[{"name":"Auto-Type","value":"off"}]}]"#;
        assert!(metadata(data, &[]).unwrap().is_empty())
    }
}
