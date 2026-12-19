use crate::sequence::{Action, DEFAULT};
use regex::RegexBuilder;
use std::os::windows::process::CommandExt;
use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::Threading::{CREATE_NO_WINDOW, OpenProcess, PROCESS_TERMINATE, TerminateProcess},
};
use serde::Deserialize;
use std::{
    path::PathBuf,
    process::{Command, Stdio},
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

pub fn has(text: &str, part: &str) -> bool {
    !part.trim().is_empty() && text.to_lowercase().contains(&part.to_lowercase())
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
impl Vault {
    fn command(&self) -> Command {
        let mut c = Command::new(self.base.join("bw.exe"));
        let root=self.base.join("root.pem");
        if root.is_file(){c.env("NODE_EXTRA_CA_CERTS", root);}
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
        let out = self
            .command()
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .arg("--nointeraction")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|_| "Cannot start bw.exe beside bittypers.exe")?;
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
        let mut v = Self {
            base: std::env::current_exe()
                .map_err(|_| "Application path")?
                .parent()
                .unwrap()
                .into(),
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
        let status: serde_json::Value =
            serde_json::from_slice(&v.read(&["status"])?).map_err(|_| "CLI status unavailable")?;
        let server = status["serverUrl"].as_str().unwrap_or_default();
        let uri = url::Url::parse(server).map_err(|_| "Configure an HTTPS server using install.ps1.")?;
        if uri.scheme() != "https" || uri.host_str().is_none() {
            return Err("Expected an HTTPS vault server.".into());
        }
        v.server = server.trim_end_matches('/').into();
        v.user = status["userId"].as_str().unwrap_or_default().into();
        if status["status"] == "unauthenticated" {
            return Err("Sign in once with install.ps1, then start BitTypeRS again.".into());
        }
        let email = status["userEmail"].as_str().unwrap_or_default().to_owned();
        let host = uri.host_str().unwrap_or_default().to_owned();
        let mut problem = String::new();
        let mut desktop = v.unlock_with_desktop();
        let session = loop {
            if let Some(key) = desktop.take() {
                break key;
            }
            // An empty error means the user cancelled; the caller shows nothing.
            let password = crate::unlock::ask(&email, &host, &problem)?.ok_or_else(String::new)?;
            let out = v
                .command()
                .args(["unlock", "--raw", "--nointeraction", "--passwordenv", "BITTYPERS_PASSWORD"])
                .env("BITTYPERS_PASSWORD", password.as_str())
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .output()
                .map_err(|_| "Cannot start bw.exe beside bittypers.exe")?;
            let data = Zeroizing::new(out.stdout);
            if out.status.success() {
                break data;
            }
            let reason = String::from_utf8_lossy(&out.stderr);
            problem = match reason.trim() {
                r if r.to_lowercase().contains("invalid master password") => "Wrong master password. Try again.".into(),
                "" => "Unlock failed. Try again.".into(),
                r => r.lines().next().unwrap_or(r).chars().take(90).collect(),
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
        v.read(&["sync"])?;
        Ok(v)
    }
    /// Asks the unlocked Bitwarden desktop app for the key, the way `bw unlock` does when it
    /// gets no password: the desktop confirms with Windows Hello and answers over its IPC.
    /// When the desktop cannot help, the CLI falls back to its own password prompt; that
    /// prompt is the signal to stop and show ours.
    fn unlock_with_desktop(&self) -> Option<Zeroizing<Vec<u8>>> {
        let local = std::env::var_os("LOCALAPPDATA")?;
        if !PathBuf::from(local).join(r"Programs\Bitwarden\desktop_proxy.exe").is_file() {
            return None;
        }
        let mut child = self
            .command()
            .args(["unlock", "--raw"])
            .env_remove("BW_NOINTERACTION")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .ok()?;
        let pid = child.id();
        let mut stderr = child.stderr.take()?;
        let watcher = std::thread::spawn(move || {
            let mut seen = Vec::new();
            let mut buffer = [0; 256];
            while let Ok(n @ 1..) = std::io::Read::read(&mut stderr, &mut buffer) {
                seen.extend_from_slice(&buffer[..n]);
                if seen.windows(15).any(|w| w == b"Master password") {
                    // Event-driven: the CLI printed its prompt, so the desktop said no.
                    unsafe {
                        let process = OpenProcess(PROCESS_TERMINATE, 0, pid);
                        if !process.is_null() {
                            TerminateProcess(process, 1);
                            CloseHandle(process);
                        }
                    }
                    return;
                }
            }
        });
        let out = child.wait_with_output().ok()?;
        let _ = watcher.join();
        let key = Zeroizing::new(out.stdout);
        out.status.success().then_some(key)
    }
    /// The Bitwarden desktop app's vault timeout for this account, when it has one.
    pub fn lock_policy(&self) -> crate::tray::Policy {
        let file = std::env::var_os("APPDATA")
            .map(|a| PathBuf::from(a).join(r"Bitwarden\data.json"))
            .and_then(|f| std::fs::read(f).ok());
        let key = format!("user_{}_vaultTimeoutSettings_vaultTimeout", self.user);
        match file.and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok()) {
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
    pub fn list(&self) -> Result<Vec<Entry>, String> {
        if self.demo {
            return demo_entries();
        }
        let folders = serde_json::from_slice::<Vec<Folder>>(&self.read(&["list", "folders"])?)
            .map_err(|_| "Unexpected folder data")?;
        metadata(&self.read(&["list", "items"])?, &folders)
    }
    pub fn resolve(&self, e: &Entry, actions: &[Action]) -> Result<Values, String> {
        let mut values = Values {
            password: Zeroizing::default(),
            totp: Zeroizing::default(),
        };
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
    fn protected_items_are_skipped() {
        let data=br#"[{"id":"1","name":"private","login":{},"reprompt":1},{"id":"2","name":"old","login":{},"deletedDate":"x"},{"id":"3","name":"off","login":{},"fields":[{"name":"Auto-Type","value":"off"}]}]"#;
        assert!(metadata(data, &[]).unwrap().is_empty())
    }
}
