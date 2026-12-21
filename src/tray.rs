//! Windows delivers hotkeys, session changes and the idle deadline to one hidden window.
//! Only a shortcut in conflict needs a slow fallback timer.
//! The picker runs in a child process; its result arrives here as a posted message.
use crate::hotkey::{Kind, KINDS, Shortcut};
use crate::win::Target;
use std::{cell::{Cell,RefCell},ptr::{null,null_mut},time::Duration};
use windows_sys::{core::w,Win32::{
    Foundation::*,System::{LibraryLoader::GetModuleHandleW,RemoteDesktop::*,Threading::CreateMutexW},
    UI::{Shell::*,WindowsAndMessaging::*},
}};

const RETRY:usize=12;
const RETRY_MS:u32=5*60*1000;
const SHOW_MENU:u32=WM_APP+20;
const NOTIFY:u32=WM_APP+17;
pub const PICKED:u32=WM_APP+18;
pub const REFRESHED:u32=WM_APP+19;
const TIMEOUT:usize=10;
const RELEASE_PICKER:usize=11;
const WARM_MS:u32=10_000;
/// When BitTypeRS locks itself. Copied from the Bitwarden desktop app's vault timeout, so
/// BitTypeRS never asks for Windows Hello while the desktop app is still unlocked.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Policy{pub idle:Option<Duration>,pub on_lock:bool,pub on_sleep:bool}
impl Policy{
    /// Without a desktop app to follow: 15 minutes without a fill, Windows lock or sleep.
    pub const DEFAULT:Self=Self{idle:Some(Duration::from_secs(900)),on_lock:true,on_sleep:true};
    /// Maps the desktop's `vaultTimeout` value (minutes or a named trigger).
    pub fn from_desktop(timeout:&serde_json::Value)->Self{
        let none=Self{idle:None,on_lock:false,on_sleep:false};
        match timeout{
            serde_json::Value::Number(n)=>match n.as_u64(){
                Some(m @ 1..)=>Self{idle:Some(Duration::from_secs(m*60)),..none},
                _=>Self{on_lock:true,on_sleep:true,..none},
            },
            serde_json::Value::String(s)=>match s.as_str(){
                "onLocked"|"onIdle"=>Self{on_lock:true,on_sleep:true,..none},
                "onSleep"=>Self{on_sleep:true,..none},
                "onRestart"|"never"=>none,
                _=>Self::DEFAULT,
            },
            _=>Self::DEFAULT,
        }
    }
}

/// Pending events are bits so one never hides another; wait() returns the most urgent.
#[derive(Clone,Copy,PartialEq,Eq)]
pub enum Event{Open=1,Picked=2,Lock=4,Quit=8,Refreshed=16,ReleasePicker=32}

thread_local! {
    static EVENTS:Cell<u8>=const{Cell::new(0)};
    static EDIT:Cell<Option<Kind>>=const{Cell::new(None)};
    // Captured when the hotkey arrives, while the user's window still has focus.
    static TARGET:RefCell<Option<Target>>=const{RefCell::new(None)};
    static LOCKED:Cell<bool>=const{Cell::new(true)};
    static MENU_PENDING:Cell<bool>=const{Cell::new(false)};
    static RETRYING:Cell<bool>=const{Cell::new(false)};
    static POLICY:Cell<Policy>=const{Cell::new(Policy::DEFAULT)};
    static PICKED_PID:Cell<u32>=const{Cell::new(0)};
    static RESTART:Cell<u32>=const{Cell::new(0)};
    static ICON:Cell<HICON>=const{Cell::new(null_mut())};
}

/// Which picker process sent the last Picked event.
pub fn picked_pid()->u32{PICKED_PID.get()}
/// The notice pumps messages on the tray thread. Leave these events for wait().
pub fn interrupt_notice()->bool{
    EDIT.get().is_some() || EVENTS.get() & (Event::Open as u8 | Event::Lock as u8 | Event::Quit as u8) != 0
}
fn signal(event:Event){EVENTS.set(EVENTS.get()|event as u8)}
fn wide(s:&str)->Vec<u16>{s.encode_utf16().chain([0]).collect()}
fn data(hwnd:HWND)->NOTIFYICONDATAW{
    let mut icon=NOTIFYICONDATAW{
        cbSize:size_of::<NOTIFYICONDATAW>() as u32,hWnd:hwnd,uID:1,
        uFlags:NIF_ICON|NIF_TIP|NIF_MESSAGE|NIF_SHOWTIP,uCallbackMessage:NOTIFY,hIcon:ICON.get(),..Default::default()
    };
    let state=if LOCKED.get(){"locked"}else{"ready"};
    let tip=wide(&match KINDS.into_iter().find(|k| !k.active()){
        Some(k)=>format!("BitTypeRS ({state})  ·  Waiting for {}",k.shortcut()),
        None=>format!("BitTypeRS ({state})  ·  {}",Kind::AutoType.shortcut()),
    });
    icon.szTip[..tip.len()].copy_from_slice(&tip);
    icon
}
fn add_icon(hwnd:HWND)->bool{
    unsafe{
        let mut icon=data(hwnd);
        if Shell_NotifyIconW(NIM_ADD,&icon)==0{return false}
        icon.Anonymous.uVersion=NOTIFYICON_VERSION_4;
        Shell_NotifyIconW(NIM_SETVERSION,&icon);
        true
    }
}
fn update(hwnd:HWND){
    unsafe{
        let waiting=KINDS.iter().any(|k|!k.active());
        if waiting && !RETRYING.get(){
            RETRYING.set(SetTimer(hwnd,RETRY,RETRY_MS,None)!=0);
        }else if !waiting && RETRYING.replace(false){
            KillTimer(hwnd,RETRY);
        }
        Shell_NotifyIconW(NIM_MODIFY,&data(hwnd));
    }
}
fn retry(hwnd:HWND){
    let mut changed=false;
    for kind in KINDS{
        if !kind.active() && kind.retry(hwnd){
            crate::log::line(&format!("{} shortcut available",kind.name()));
            changed=true;
        }
    }
    if changed {update(hwnd)}
}
pub fn change(hwnd:HWND,kind:Kind,key:Shortcut)->Result<(),&'static str>{
    kind.change(hwnd,key)?;
    update(hwnd);
    Ok(())
}
fn menu(hwnd:HWND){
    unsafe {
        retry(hwnd);
        let mut pt=POINT::default();
        GetCursorPos(&mut pt);
        let popup=CreatePopupMenu();
        if popup.is_null(){return}
        let header=wide(if LOCKED.get(){"BitTypeRS  ·  Locked"}else{"BitTypeRS  ·  Ready"});
        AppendMenuW(popup,MF_GRAYED,0,header.as_ptr());
        AppendMenuW(popup,MF_SEPARATOR,0,null());
        for kind in KINDS{
            let status=if kind.active(){""}else{" (waiting)"};
            let label=wide(&format!("Change {} shortcut…\t{}{status}",kind.name(),kind.shortcut()).replace('&',"&&"));
            AppendMenuW(popup,MF_STRING,3+kind as usize,label.as_ptr());
        }
        AppendMenuW(popup,MF_SEPARATOR,0,null());
        AppendMenuW(popup,if LOCKED.get(){MF_GRAYED}else{MF_STRING},1,w!("Lock now"));
        AppendMenuW(popup,MF_STRING,2,w!("Quit"));
        // Give the menu a visible owner even before the first picker opens.
        SetWindowPos(hwnd,HWND_TOP,0,0,0,0,SWP_NOMOVE|SWP_NOSIZE|SWP_SHOWWINDOW|SWP_NOACTIVATE);
        SetForegroundWindow(hwnd);
        let chosen=TrackPopupMenu(popup,TPM_RETURNCMD|TPM_RIGHTBUTTON|TPM_BOTTOMALIGN,pt.x,pt.y,0,hwnd,null());
        PostMessageW(hwnd,WM_NULL,0,0);
        ShowWindow(hwnd,SW_HIDE);
        DestroyMenu(popup);
        match chosen{1=>signal(Event::Lock),2=>{crate::log::line("quit: tray menu");signal(Event::Quit)},
            3=>EDIT.set(Some(Kind::AutoType)),4=>EDIT.set(Some(Kind::Lock)),_=>{Shell_NotifyIconW(NIM_SETFOCUS,&data(hwnd));}}
    }
}
unsafe extern "system" fn procedure(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT{
    unsafe {
        match msg{
            // The picker's own window yields no target; the open picker keeps its current one.
            WM_HOTKEY if Kind::AutoType.matches(wp as i32)=>match Target::capture(){
                Some(t)=>{
                    crate::log::line(&format!("shortcut in {}",t.exe));
                    TARGET.replace(Some(t));
                    signal(Event::Open)
                }
                None=>crate::log::line("shortcut ignored: no usable window in front (BitTypeRS itself, or a protected process)"),
            },
            WM_HOTKEY if Kind::Lock.matches(wp as i32)=>signal(Event::Lock),
            WM_TIMER if wp==RETRY=>retry(hwnd),
            WM_TIMER if wp==TIMEOUT=>signal(Event::Lock),
            WM_TIMER if wp==RELEASE_PICKER=>{
                KillTimer(hwnd,RELEASE_PICKER);
                signal(Event::ReleasePicker);
            }
            WM_WTSSESSION_CHANGE if POLICY.get().on_lock && matches!(wp as u32,WTS_SESSION_LOCK|WTS_REMOTE_DISCONNECT|WTS_CONSOLE_DISCONNECT)=>signal(Event::Lock),
            WM_WTSSESSION_CHANGE if wp as u32==WTS_SESSION_UNLOCK=>retry(hwnd),
            WM_POWERBROADCAST if wp as u32==PBT_APMRESUMEAUTOMATIC=>retry(hwnd),
            WM_POWERBROADCAST if POLICY.get().on_sleep && wp as u32==PBT_APMSUSPEND=>signal(Event::Lock),
            // Only a real end of session quits. Another program's WM_CLOSE must not end the
            // tray silently, and WM_ENDSESSION with FALSE means a shutdown was cancelled.
            WM_ENDSESSION if wp!=0=>{crate::log::line("quit: Windows session ending");signal(Event::Quit)}
            WM_CLOSE|WM_ENDSESSION=>crate::log::line(&format!("ignored message {msg:#x} wParam {wp}")),
            PICKED=>{PICKED_PID.set(wp as u32);signal(Event::Picked)},
            REFRESHED=>signal(Event::Refreshed),
            NOTIFY=>{
                // Version 4 packs the icon ID into the high word. Some shells
                // also send a button-up for the same context-menu request.
                let event=lp as u32 & 0xffff;
                let open=matches!(event,WM_CONTEXTMENU|WM_LBUTTONUP|WM_RBUTTONUP|NIN_SELECT) || event==(NIN_SELECT|1);
                if open && !MENU_PENDING.get(){
                    MENU_PENDING.set(PostMessageW(hwnd,SHOW_MENU,0,0)!=0);
                }
            }
            SHOW_MENU=>{menu(hwnd);MENU_PENDING.set(false);}
            n if n!=0 && n==RESTART.get()=>{retry(hwnd);add_icon(hwnd);}
            _=>return DefWindowProcW(hwnd,msg,wp,lp)
        }
        // A synchronous broadcast can run inside GetMessage without returning
        // a queued message. Wake the tray or notice loop to handle lock/quit.
        if matches!(msg,WM_POWERBROADCAST|WM_WTSSESSION_CHANGE|WM_ENDSESSION) && interrupt_notice(){
            PostMessageW(hwnd,WM_NULL,0,0);
        }
    }
    0
}

pub struct Tray(HWND,HANDLE);
impl Tray {
    pub fn new()->Result<Self,String>{
        unsafe {
            let class=WNDCLASSW{lpfnWndProc:Some(procedure),hInstance:GetModuleHandleW(null()),lpszClassName:w!("BitTypeRS.Events"),..Default::default()};
            if RegisterClassW(&class)==0{return Err("Could not register the tray window.".into())}
            let hwnd=CreateWindowExW(WS_EX_TOOLWINDOW,class.lpszClassName,w!("BitTypeRS events"),WS_POPUP,-32000,-32000,1,1,null_mut(),null_mut(),class.hInstance,null());
            if hwnd.is_null(){return Err("Could not create the tray window.".into())}
            let mut tray=Self(hwnd,null_mut());
            if crate::bench::active(){return Ok(tray)}
            tray.1=CreateMutexW(null(),0,w!("Local\\BitTypeRS.Tray"));
            if tray.1.is_null(){return Err("Could not check for another BitTypeRS instance.".into())}
            if GetLastError()==ERROR_ALREADY_EXISTS{return Err("BitTypeRS is already running. Right-click its tray icon to change shortcuts.".into())}
            let demo=std::env::args().any(|a|a=="--demo");
            for kind in KINDS{if !demo{kind.load()}}
            let bytes=include_bytes!("../assets/key.png");
            let icon=CreateIconFromResourceEx(bytes.as_ptr(),bytes.len() as u32,1,0x30000,32,32,0);
            ICON.set(icon);
            RESTART.set(RegisterWindowMessageW(w!("TaskbarCreated")));
            if icon.is_null() || !add_icon(hwnd){return Err("Could not add BitTypeRS to the notification area.".into())}
            if WTSRegisterSessionNotification(hwnd,NOTIFY_FOR_THIS_SESSION)==0{return Err("Could not watch for session lock.".into())}
            for kind in KINDS{
                if !kind.retry(hwnd){
                    if demo{return Err(format!("{} is unavailable.",kind.shortcut()))}
                    crate::log::line(&format!("waiting for {} shortcut",kind.name()));
                }
            }
            update(hwnd);
            EDIT.set(KINDS.into_iter().find(|k|!k.active()));
            Ok(tray)
        }
    }
    /// Restart the idle countdown: one WM_TIMER when it runs out, not a poll.
    pub fn reset(&self){
        unsafe{
            match POLICY.get().idle{
                Some(idle)=>{SetTimer(self.0,TIMEOUT,idle.as_millis().min(u32::MAX as u128) as u32,None);}
                None=>{KillTimer(self.0,TIMEOUT);}
            }
        }
    }
    /// One wakeup after a choice. Reopening or locking cancels it.
    pub fn park_picker(&self)->bool{
        unsafe{SetTimer(self.0,RELEASE_PICKER,WARM_MS,None)!=0}
    }
    pub fn cancel_release(&self){
        unsafe{KillTimer(self.0,RELEASE_PICKER);}
        EVENTS.set(EVENTS.get() & !(Event::ReleasePicker as u8));
    }
    pub fn set_policy(&self,policy:Policy){POLICY.set(policy)}
    pub fn set_locked(&self,locked:bool){
        LOCKED.set(locked);
        unsafe{
            if locked{self.cancel_release();KillTimer(self.0,TIMEOUT);}else{self.reset()}
            Shell_NotifyIconW(NIM_MODIFY,&data(self.0));
        }
    }
    pub fn hwnd(&self)->HWND{self.0}
    pub fn wait(&self)->Event{
        let mut msg=MSG::default();
        loop{
            for e in [Event::Quit,Event::Lock,Event::Picked,Event::Open,Event::Refreshed,Event::ReleasePicker]{
                let pending=EVENTS.get();
                if pending&e as u8!=0{
                    EVENTS.set(pending&!(e as u8));
                    if e!=Event::Open || TARGET.with_borrow(Option::is_some){return e}
                }
            }
            if let Some(kind)=EDIT.take(){
                if let Err(err)=crate::picker::direct2d::shortcut(self.0,kind){
                    crate::log::line(&format!("Could not open shortcut settings: {err}"));
                }
                continue;
            }
            unsafe{
                if GetMessageW(&mut msg,null_mut(),0,0)<=0{
                    crate::log::line("quit: message loop ended (WM_QUIT)");
                    return Event::Quit
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    pub fn target(&self)->Option<Target>{TARGET.take()}
}
impl Drop for Tray{
    fn drop(&mut self){
        unsafe{
            if crate::bench::active(){DestroyWindow(self.0);return}
            WTSUnRegisterSessionNotification(self.0);
            Shell_NotifyIconW(NIM_DELETE,&data(self.0));
            let icon=ICON.replace(null_mut());
            if !icon.is_null(){DestroyIcon(icon);}
            DestroyWindow(self.0);
            if !self.1.is_null(){CloseHandle(self.1);}
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn follows_desktop_timeout(){
        let none=Policy{idle:None,on_lock:false,on_sleep:false};
        assert_eq!(Policy::from_desktop(&serde_json::json!("onRestart")),none);
        assert_eq!(Policy::from_desktop(&serde_json::json!("never")),none);
        assert_eq!(Policy::from_desktop(&serde_json::json!(5)),Policy{idle:Some(Duration::from_secs(300)),..none});
        assert_eq!(Policy::from_desktop(&serde_json::json!("onLocked")),Policy{on_lock:true,on_sleep:true,..none});
        assert_eq!(Policy::from_desktop(&serde_json::json!("onSleep")),Policy{on_sleep:true,..none});
        assert_eq!(Policy::from_desktop(&serde_json::json!("custom?")),Policy::DEFAULT);
    }
}
