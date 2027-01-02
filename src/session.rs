//! The tray receives Windows session events even when the editor is asleep.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use windows_sys::Win32::System::RemoteDesktop::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

// Odd generations are locked. Start closed until the first session query.
// A fast lock/unlock must still invalidate pending input on the HID worker.
static GENERATION: AtomicUsize = AtomicUsize::new(1);

// Steam hosts use the console session. Only the PC lighting sources pause.
static PLAY: AtomicBool = AtomicBool::new(true);
pub fn play() -> bool {
    PLAY.load(Ordering::Acquire)
}
pub fn set_play(active: bool) -> bool {
    PLAY.swap(active, Ordering::AcqRel) != active
}
pub fn lighting_epoch() -> usize {
    generation() | usize::from(play())
}

static REMOTE: AtomicBool = AtomicBool::new(false);
pub fn remote() -> bool {
    REMOTE.load(Ordering::Acquire)
}

pub fn generation() -> usize {
    GENERATION.load(Ordering::Acquire)
}

pub fn locked(epoch: usize) -> bool {
    epoch & 1 != 0
}

fn set_locked(value: bool) {
    let _ = GENERATION.try_update(Ordering::Release, Ordering::Relaxed, |old| {
        (locked(old) != value).then(|| old.wrapping_add(1))
    });
}

pub fn changed(event: u32) {
    match event {
        WTS_REMOTE_CONNECT | WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT => {
            set_locked(true);
            REMOTE.store(true, Ordering::Release);
        }
        WTS_SESSION_LOCK | WTS_SESSION_LOGOFF => {
            set_locked(true);
        }
        WTS_SESSION_UNLOCK | WTS_CONSOLE_CONNECT | WTS_SESSION_LOGON => refresh(),
        _ => {}
    }
}

pub fn refresh() {
    let remote = !local_console();
    set_locked(remote || unlocked() != Some(true));
    REMOTE.store(remote, Ordering::Release);
}

// An unlocked RDP desktop is also WTSActive. Require the physical console
// and its local transport; fail closed during desktop handoffs.
pub fn local_console() -> bool {
    let mut id = 0;
    let mut buffer = std::ptr::null_mut();
    let mut bytes = 0;
    unsafe {
        if ProcessIdToSessionId(std::process::id(), &mut id) == 0
            || WTSGetActiveConsoleSessionId() != id
            || WTSQuerySessionInformationW(
                WTS_CURRENT_SERVER_HANDLE,
                WTS_CURRENT_SESSION,
                WTSClientProtocolType,
                &mut buffer,
                &mut bytes,
            ) == 0
            || buffer.is_null()
        {
            return false;
        }
        let local = bytes as usize >= size_of::<u16>() && buffer.read_unaligned() == 0;
        WTSFreeMemory(buffer.cast());
        local
    }
}

fn unlocked() -> Option<bool> {
    let mut buffer = std::ptr::null_mut();
    let mut bytes = 0;
    unsafe {
        if WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buffer,
            &mut bytes,
        ) == 0
            || buffer.is_null()
        {
            return None;
        }
        let result = if bytes as usize >= size_of::<WTSINFOEXW>() {
            let info = &*buffer.cast::<WTSINFOEXW>();
            (info.Level == 1).then(|| {
                let session = &info.Data.WTSInfoExLevel1;
                session.SessionState == WTSActive
                    && session.SessionFlags as u32 == WTS_SESSIONSTATE_UNLOCK
            })
        } else {
            None
        };
        WTSFreeMemory(buffer.cast());
        result
    }
}

#[test]
fn session_edges_invalidate_earlier_input() {
    let start = generation();
    changed(WTS_SESSION_LOCK);
    assert!(locked(generation()));
    set_locked(false);
    assert!(!locked(generation()));
    assert_ne!(start, generation());
    let active = generation();
    set_play(true);
    assert!(locked(lighting_epoch()));
    assert!(!locked(generation()));
    set_play(false);
    assert!(!locked(lighting_epoch()));
    set_locked(false);
    assert_eq!(active, generation());
    changed(WTS_REMOTE_CONNECT);
    assert!(remote());
    assert!(locked(generation()));
    changed(WTS_CONSOLE_DISCONNECT);
    assert!(locked(generation()));
    REMOTE.store(false, Ordering::Release);
}

#[test]
#[ignore = "requires an unlocked interactive Windows desktop"]
fn live_unlocked_desktop() {
    assert_eq!(unlocked(), Some(true));
}

#[test]
#[ignore = "requires an active remote desktop"]
fn live_remote_desktop() {
    assert_eq!(unlocked(), Some(true));
    assert!(!local_console());
    assert!(
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetSystemMetrics(SM_REMOTESESSION) }
            != 0
    );
    changed(WTS_SESSION_UNLOCK);
    assert!(locked(generation()));
}
