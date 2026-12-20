//! Windows owns editing, IME, clipboard shortcuts and undo. Only DirectWrite
//! paints the field. The native password control is read once, on submit.
use super::*;
use std::io::Write;
use windows::Win32::Graphics::DirectWrite::{DWRITE_HIT_TEST_METRICS, IDWriteTextLayout};
use windows_sys::Win32::UI::Controls::{EM_EMPTYUNDOBUFFER, EM_GETSEL, EM_SETLIMITTEXT, EM_SETSEL};
use zeroize::Zeroizing;

pub(super) struct Editor {
    pub hwnd: HWND,
    password: bool,
    /// Eye button toggle, and Tab held down: either shows the password as typed.
    pub reveal: bool,
    pub peek: bool,
    pub layout: Option<IDWriteTextLayout>,
    pub offset: f32,
    pub anchor: Option<u32>,
    last: (u32, u32),
    active: u32,
}
impl Editor {
    pub fn new(parent: HWND, password: bool) -> Result<Self> {
        unsafe {
            // Keep the child clipped by its parent. A real, enabled edit control
            // receives the OS's key translations without a keyboard hook.
            let style = ES_AUTOHSCROLL | if password { ES_PASSWORD } else { 0 };
            let hwnd = CreateWindowExW(
                0,
                w!("EDIT").as_ptr(),
                null(),
                WS_CHILD | WS_VISIBLE | style as u32,
                -4096,
                0,
                4000,
                28,
                parent,
                1 as _,
                GetModuleHandleW(null()),
                null(),
            );
            if hwnd.is_null() {
                return Err(Error::from_thread());
            }
            SendMessageW(hwnd, EM_SETLIMITTEXT, 4096, 0);
            Ok(Self {
                hwnd,
                password,
                reveal: false,
                peek: false,
                layout: None,
                offset: 0.,
                anchor: None,
                last: (0, 0),
                active: 0,
            })
        }
    }
    fn value(&self) -> Zeroizing<String> {
        unsafe {
            let mut buf = Zeroizing::new(vec![0u16; GetWindowTextLengthW(self.hwnd) as usize + 1]);
            let n = GetWindowTextW(self.hwnd, buf.as_mut_ptr(), buf.len() as i32);
            Zeroizing::new(String::from_utf16_lossy(&buf[..n as usize]))
        }
    }
    pub fn display(&self) -> Zeroizing<String> {
        if self.password && !self.reveal && !self.peek {
            Zeroizing::new("•".repeat(unsafe { GetWindowTextLengthW(self.hwnd) } as usize))
        } else {
            self.value()
        }
    }
    pub fn submit(&mut self) -> bool {
        debug_assert!(self.password);
        let value = self.value();
        if value.is_empty() || value.contains(['\n', '\r']) {
            return false;
        }
        let mut pipe = std::io::stdout().lock();
        let _ = pipe
            .write_all(value.as_bytes())
            .and_then(|_| pipe.write_all(b"\n"))
            .and_then(|_| pipe.flush());
        self.clear();
        true
    }
    pub fn clear(&mut self) {
        unsafe {
            SetWindowTextW(self.hwnd, w!("").as_ptr());
            SendMessageW(self.hwnd, EM_EMPTYUNDOBUFFER, 0, 0);
        }
        self.layout = None;
        self.offset = 0.;
        self.anchor = None;
    }
    pub fn selection(&mut self) -> (u32, u32, u32) {
        let (mut a, mut b) = (0u32, 0u32);
        unsafe {
            SendMessageW(
                self.hwnd,
                EM_GETSEL,
                (&raw mut a) as usize,
                (&raw mut b) as isize,
            );
        }
        if (a, b) != self.last {
            self.active = if b == self.last.1 && a != self.last.0 {
                a
            } else {
                b
            };
            self.last = (a, b);
        }
        (a, b, self.active)
    }
    pub fn select(&mut self, start: u32, end: i32) {
        unsafe {
            SendMessageW(self.hwnd, EM_SETSEL, start as _, end as _);
        }
        self.last = (start.min(end as u32), start.max(end as u32));
        self.active = end as u32;
    }
    pub fn mouse(&mut self, x: f32, down: bool) {
        let mut hit = DWRITE_HIT_TEST_METRICS::default();
        let (mut trailing, mut inside) = (windows::core::BOOL(0), windows::core::BOOL(0));
        let Some(layout) = &self.layout else { return };
        if unsafe {
            layout.HitTestPoint(
                x - 44. + self.offset,
                14.,
                &mut trailing,
                &mut inside,
                &mut hit,
            )
        }
        .is_err()
        {
            return;
        }
        let end = hit.textPosition + if trailing.as_bool() { hit.length } else { 0 };
        if down {
            self.anchor = Some(end)
        }
        if let Some(start) = self.anchor {
            self.select(start, end as i32)
        }
    }
    pub fn dispatch(&mut self, m: &mut MSG) {
        if m.message == WM_KEYDOWN && m.wParam == 0x41 && control_down() {
            self.select(0, -1);
            return;
        }
        unsafe {
            m.hwnd = self.hwnd;
            TranslateMessage(m);
            DispatchMessageW(m);
        }
    }
}
impl Drop for Editor {
    fn drop(&mut self) {
        if self.password && unsafe { IsWindow(self.hwnd) } != 0 {
            self.clear()
        }
    }
}
