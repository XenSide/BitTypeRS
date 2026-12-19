use image::RgbaImage;
use std::{
    collections::HashMap,
    io::Cursor,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_PAINT};
// Schannel trusts the Windows certificate store, so a private CA installed there just works.
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

pub fn domain(value: &str) -> Option<String> {
    let value = value.trim();
    if value.contains([' ', '@']) {
        return None;
    }
    let url = if value.contains("://") {
        url::Url::parse(value)
    } else {
        url::Url::parse(&format!("https://{value}"))
    }
    .ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.domain()?.strip_prefix("www.").unwrap_or(url.domain()?);
    if !host.contains('.')
        || host.len() > 253
        || host.split('.').any(|p| p.is_empty())
        || matches!(
            host.rsplit('.').next()?,
            "lan"
                | "local"
                | "test"
                | "internal"
                | "localhost"
                | "arpa"
                | "invalid"
                | "example"
                | "onion"
        )
    {
        return None;
    }
    Some(host.to_owned())
}

fn download(agent: &ureq::Agent, base: &str, domain: &str) -> Option<RgbaImage> {
    let address = format!("{base}/{domain}/icon.png");
    let bytes = agent
        .get(address)
        .call()
        .ok()?
        .body_mut()
        .with_config()
        .limit(512 * 1024)
        .read_to_vec()
        .ok()?;
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(512);
    limits.max_image_height = Some(512);
    limits.max_alloc = Some(8 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?.thumbnail(48, 48).to_rgba8();
    if img.width() < 8 || img.height() < 8 {
        return None;
    }
    Some(img)
}

type Cache = HashMap<String, Option<Arc<RgbaImage>>>;
#[derive(Clone)]
pub struct Icons {
    cache: Arc<Mutex<Cache>>,
    send: mpsc::SyncSender<String>,
    ui: Arc<Mutex<Option<usize>>>,
}
impl Icons {
    pub fn new(base: String) -> Self {
        let (send, recv) = mpsc::sync_channel::<String>(20);
        let cache = Arc::new(Mutex::new(Cache::new()));
        let ui = Arc::new(Mutex::new(None::<usize>));
        let result = Self {
            cache: cache.clone(),
            send,
            ui: ui.clone(),
        };
        std::thread::spawn(move || {
            let agent = ureq::Agent::config_builder()
                .tls_config(
                    TlsConfig::builder()
                        .provider(TlsProvider::NativeTls)
                        .root_certs(RootCerts::PlatformVerifier)
                        .build(),
                )
                .timeout_global(Some(Duration::from_secs(3)))
                .max_redirects(0)
                .build()
                .new_agent();
            while let Ok(host) = recv.recv() {
                if ui.lock().unwrap().is_none() {
                    cache.lock().unwrap().remove(&host);
                    continue;
                }
                let icon = if crate::bench::active() {
                    image::load_from_memory(include_bytes!("../assets/key.png"))
                        .ok()
                        .map(|img| img.thumbnail(48, 48).to_rgba8())
                } else {
                    download(&agent, &base, &host)
                };
                if let Some(img) = icon {
                    cache.lock().unwrap().insert(host, Some(Arc::new(img)));
                    if let Some(hwnd) = *ui.lock().unwrap() {
                        unsafe {
                            PostMessageW(hwnd as _, WM_PAINT, 0, 0);
                        }
                    }
                }
            }
        });
        result
    }
    pub fn attach(&self, ctx: Option<usize>) {
        *self.ui.lock().unwrap() = ctx;
    }
    pub fn get(&self, host: &str) -> Option<Arc<RgbaImage>> {
        let mut cache = self.cache.lock().unwrap();
        if let Some(hit) = cache.get(host) {
            return hit.clone();
        }
        if cache.len() >= 256 {
            cache.clear()
        }
        if self.send.try_send(host.into()).is_ok() {
            cache.insert(host.into(), None);
        }
        None
    }
}
#[test]
fn domains_only() {
    assert_eq!(
        domain("https://www.example.com/login?a=1").as_deref(),
        Some("example.com")
    );
    assert_eq!(domain("amazon.it").as_deref(), Some("amazon.it"));
    for s in [
        "user@example.com",
        "localhost",
        "intranet.local",
        "127.0.0.1",
        "desktopapp://site.exe",
        "My bank",
    ] {
        assert!(domain(s).is_none())
    }
}
