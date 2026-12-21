//! Global shortcuts live on the tray thread. Reserve a replacement before
//! saving or giving up the old binding, including when both keys are busy.
use std::{cell::Cell, fmt};
use windows_sys::{
    Win32::{Foundation::*, System::Registry::*, UI::Input::KeyboardAndMouse::*},
    core::{PCWSTR, w},
};

#[cfg(not(test))]
fn settings() -> PCWSTR {
    w!(r"Software\BitTypeRS")
}
#[cfg(test)]
fn settings() -> PCWSTR {
    static PATH: std::sync::OnceLock<Vec<u16>> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        format!(r"Software\BitTypeRS.Test.{}", std::process::id())
            .encode_utf16()
            .chain([0])
            .collect()
    })
    .as_ptr()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    AutoType,
    Lock,
}
pub const KINDS: [Kind; 2] = [Kind::AutoType, Kind::Lock];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Shortcut {
    modifiers: u32,
    key: u16,
}

impl Shortcut {
    pub fn from_key(modifiers: u32, key: u16) -> Result<Self, &'static str> {
        if modifiers & !(MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_WIN) != 0
            || modifiers & (MOD_CONTROL | MOD_ALT | MOD_WIN) == 0
        {
            return Err("Hold Ctrl, Alt or Win and press a key.");
        }
        if key == VK_F12 {
            return Err("Windows reserves F12 for debugging. Choose another key.");
        }
        if !matches!(key, 0x30..=0x39 | 0x41..=0x5a | VK_F1..=VK_F24 | VK_NUMPAD0..=VK_DIVIDE
            | VK_SPACE | VK_PRIOR..=VK_DOWN | VK_INSERT | VK_DELETE | VK_OEM_1..=VK_OEM_3
            | VK_OEM_4..=VK_OEM_8 | VK_OEM_102)
        {
            return Err("Choose a letter, number, function key or navigation key.");
        }
        Ok(Self { modifiers, key })
    }

    pub fn held() -> u32 {
        let down = |key: u16| unsafe { GetKeyState(key.into()) < 0 };
        let mut mods = 0;
        for (vk, flag) in [
            (VK_CONTROL, MOD_CONTROL),
            (VK_MENU, MOD_ALT),
            (VK_SHIFT, MOD_SHIFT),
            (VK_LWIN, MOD_WIN),
            (VK_RWIN, MOD_WIN),
        ] {
            if down(vk) {
                mods |= flag;
            }
        }
        mods
    }

    pub fn parts(self) -> impl Iterator<Item = String> {
        [
            (MOD_CONTROL, "Ctrl"),
            (MOD_ALT, "Alt"),
            (MOD_SHIFT, "Shift"),
            (MOD_WIN, "Win"),
        ]
        .into_iter()
        .filter(move |(flag, _)| self.modifiers & flag != 0)
        .map(|(_, label)| label.to_string())
        .chain(std::iter::once(self.key_name()))
    }

    fn key_name(self) -> String {
        match self.key {
            0x30..=0x39 | 0x41..=0x5a => (self.key as u8 as char).to_string(),
            VK_F1..=VK_F24 => format!("F{}", self.key - VK_F1 + 1),
            VK_NUMPAD0..=VK_NUMPAD9 => format!("Num {}", self.key - VK_NUMPAD0),
            _ => unsafe {
                let scan = MapVirtualKeyW(self.key.into(), MAPVK_VK_TO_VSC_EX);
                let extended = if scan > 255 { 1 << 24 } else { 0 };
                let mut buf = [0; 32];
                let len = GetKeyNameTextW(
                    ((scan as i32 & 255) << 16) | extended,
                    buf.as_mut_ptr(),
                    buf.len() as i32,
                );
                if len > 0 {
                    String::from_utf16_lossy(&buf[..len as usize])
                } else {
                    format!("Key {}", self.key)
                }
            },
        }
    }

    fn register(self, hwnd: HWND, id: i32) -> bool {
        unsafe { RegisterHotKey(hwnd, id, self.modifiers | MOD_NOREPEAT, self.key.into()) != 0 }
    }
}

impl fmt::Display for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.parts().collect::<Vec<_>>().join("+"))
    }
}

#[derive(Clone, Copy)]
struct Binding {
    shortcut: Shortcut,
    id: Option<i32>,
}

thread_local! {
    static BINDINGS: Cell<[Binding; 2]> = const { Cell::new([
        Binding {shortcut: Kind::AutoType.default_key(), id: None},
        Binding {shortcut: Kind::Lock.default_key(), id: None},
    ]) };
}

impl Kind {
    pub const fn default_key(self) -> Shortcut {
        match self {
            Self::AutoType => Shortcut {
                modifiers: MOD_CONTROL | MOD_SHIFT,
                key: VK_K,
            },
            Self::Lock => Shortcut {
                modifiers: MOD_CONTROL | MOD_SHIFT | MOD_ALT,
                key: VK_L,
            },
        }
    }
    fn value(self) -> PCWSTR {
        match self {
            Self::AutoType => w!("AutoTypeShortcut"),
            Self::Lock => w!("LockShortcut"),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::AutoType => "Auto-Type",
            Self::Lock => "Lock",
        }
    }
    fn binding(self) -> Binding {
        BINDINGS.get()[self as usize]
    }
    fn set(self, binding: Binding) {
        let mut bindings = BINDINGS.get();
        bindings[self as usize] = binding;
        BINDINGS.set(bindings);
    }
    pub fn shortcut(self) -> Shortcut {
        self.binding().shortcut
    }
    pub fn active(self) -> bool {
        self.binding().id.is_some()
    }
    pub fn matches(self, id: i32) -> bool {
        self.binding().id == Some(id)
    }

    pub fn load(self) {
        let mut data = 0u32;
        let mut bytes = size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                settings(),
                self.value(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&raw mut data).cast(),
                &mut bytes,
            )
        };
        if status == ERROR_SUCCESS
            && let Ok(shortcut) = Shortcut::from_key(data >> 16, data as u16)
        {
            self.set(Binding { shortcut, id: None });
        }
    }
    pub fn retry(self, hwnd: HWND) -> bool {
        if self.active() {
            return true;
        }
        let id = self as i32 + 1;
        let shortcut = self.shortcut();
        if !shortcut.register(hwnd, id) {
            return false;
        }
        self.set(Binding {
            shortcut,
            id: Some(id),
        });
        true
    }
    pub fn change(self, hwnd: HWND, shortcut: Shortcut) -> Result<(), &'static str> {
        let old = self.binding();
        if shortcut == old.shortcut {
            return self
                .retry(hwnd)
                .then_some(())
                .ok_or("Still in use. Choose another shortcut or try again later.");
        }
        if KINDS.iter().any(|k| k.shortcut() == shortcut) {
            return Err("BitTypeRS already uses this shortcut. Choose another one.");
        }
        // Each action owns two IDs. RegisterHotKey doesn't replace an old
        // registration with the same ID on modern Windows.
        let base = self as i32 + 1;
        let id = if old.id == Some(base) { base + 2 } else { base };
        if !shortcut.register(hwnd, id) {
            return Err("This shortcut is unavailable. Try a different combination.");
        }
        let data = shortcut.modifiers << 16 | u32::from(shortcut.key);
        unsafe {
            if RegSetKeyValueW(
                HKEY_CURRENT_USER,
                settings(),
                self.value(),
                REG_DWORD,
                (&raw const data).cast(),
                size_of::<u32>() as u32,
            ) != ERROR_SUCCESS
            {
                UnregisterHotKey(hwnd, id);
                return Err("Couldn’t save the shortcut. Your previous setting is unchanged.");
            }
            if let Some(old_id) = old.id {
                UnregisterHotKey(hwnd, old_id);
            }
        }
        self.set(Binding {
            shortcut,
            id: Some(id),
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::null_mut;

    #[test]
    fn shortcut_names_and_validation() {
        assert_eq!(Kind::AutoType.default_key().to_string(), "Ctrl+Shift+K");
        assert_eq!(Kind::Lock.default_key().to_string(), "Ctrl+Alt+Shift+L");
        assert_eq!(
            Shortcut::from_key(MOD_ALT | MOD_WIN, VK_F8)
                .unwrap()
                .to_string(),
            "Alt+Win+F8"
        );
        for (mods, key) in [
            (0, VK_A),
            (MOD_SHIFT, VK_1),
            (MOD_CONTROL, VK_F12),
            (MOD_CONTROL, VK_ESCAPE),
            (MOD_CONTROL, VK_SHIFT),
            (MOD_NOREPEAT | MOD_CONTROL, VK_A),
        ] {
            assert!(Shortcut::from_key(mods, key).is_err());
        }
    }

    #[test]
    fn reserve_before_save_restore_and_retry() {
        // Use thread-bound test keys and a private registry subkey. No real settings or input.
        struct Cleanup;
        impl Drop for Cleanup {
            fn drop(&mut self) {
                unsafe {
                    for id in [1, 3, 91, 92] {
                        UnregisterHotKey(null_mut(), id);
                    }
                    RegDeleteKeyW(HKEY_CURRENT_USER, settings());
                }
            }
        }
        let _cleanup = Cleanup;
        let kind = Kind::AutoType;
        let a = Shortcut::from_key(MOD_CONTROL | MOD_SHIFT | MOD_ALT, VK_F23).unwrap();
        let b = Shortcut::from_key(MOD_CONTROL | MOD_SHIFT | MOD_ALT, VK_F24).unwrap();
        let hwnd = null_mut();
        assert!(a.register(hwnd, 91));
        kind.set(Binding {
            shortcut: a,
            id: None,
        });
        assert!(!kind.retry(hwnd));
        assert!(!kind.active());
        unsafe {
            UnregisterHotKey(hwnd, 91);
        }
        assert!(kind.retry(hwnd));
        assert!(kind.active());
        assert!(b.register(hwnd, 92));
        assert!(kind.change(hwnd, b).is_err());
        assert_eq!(kind.shortcut(), a);
        assert!(!a.register(hwnd, 91));
        assert!(kind.change(hwnd, Kind::Lock.shortcut()).is_err());
        unsafe {
            UnregisterHotKey(hwnd, 92);
        }
        kind.change(hwnd, b).unwrap();
        assert!(a.register(hwnd, 91));
        assert!(!b.register(hwnd, 92));
        unsafe {
            UnregisterHotKey(hwnd, kind.binding().id.unwrap());
        }
        kind.set(Binding {
            shortcut: a,
            id: None,
        });
        kind.load();
        assert_eq!(kind.shortcut(), b);
        assert!(kind.retry(hwnd));
    }
}
