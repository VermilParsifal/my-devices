//! The tray receives Windows session events even when the editor is asleep.
use std::sync::atomic::{AtomicUsize, Ordering};
use windows_sys::Win32::System::RemoteDesktop::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

// Odd generations are locked. Start closed until the first session query.
// A fast lock/unlock must still invalidate pending input on the HID worker.
static GENERATION: AtomicUsize = AtomicUsize::new(1);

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
        WTS_SESSION_LOCK | WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT | WTS_SESSION_LOGOFF => {
            set_locked(true);
        }
        WTS_SESSION_UNLOCK => set_locked(false),
        WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT | WTS_SESSION_LOGON => refresh(),
        _ => {}
    }
}

pub fn refresh() {
    set_locked(!unlocked().unwrap_or(false));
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
    changed(WTS_SESSION_UNLOCK);
    assert!(!locked(generation()));
    assert_ne!(start, generation());
    let active = generation();
    changed(WTS_SESSION_UNLOCK);
    assert_eq!(active, generation());
    changed(WTS_CONSOLE_DISCONNECT);
    assert!(locked(generation()));
}

#[test]
#[ignore = "requires an unlocked interactive Windows desktop"]
fn live_unlocked_desktop() {
    assert_eq!(unlocked(), Some(true));
}
