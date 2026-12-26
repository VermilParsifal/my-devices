use crate::{actions, bindings::Discord, SharedState};
mod stream;
use std::sync::{atomic::Ordering, mpsc, Arc};
use windows::Win32::{
    Foundation::HWND,
    System::{Com::*, Variant::VARIANT},
    UI::Accessibility::*,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub(crate) fn belongs_to(window: windows_sys::Win32::Foundation::HWND, pid: usize) -> bool {
    let mut actual = 0;
    if window.is_null() || pid == 0 {
        return false;
    }
    unsafe {
        GetWindowThreadProcessId(window, &mut actual);
    }
    actual as usize == pid
}

pub fn worker(shared: Arc<SharedState>) -> mpsc::SyncSender<(Discord, String)> {
    let (tx, rx) = mpsc::sync_channel::<(Discord, String)>(0);
    std::thread::Builder::new()
        .name("discord-controls".into())
        .spawn(move || {
            while let Ok((command, keys)) = rx.recv() {
                if shared.quit.load(Ordering::Relaxed) {
                    break;
                }
                let result = if command == Discord::Overlay {
                    actions::send_hotkey(&keys).map(|_| "Отправлено сочетание оверлея")
                } else {
                    with_automation(|uia| execute(uia, command, &shared))
                };
                let message = result.map(str::to_owned).unwrap_or_else(|e| e);
                shared.update_status(|s| s.last_note = Some(format!("Discord · {message}")));
            }
        })
        .expect("Discord controls");
    tx
}

fn with_automation<T>(f: impl FnOnce(&IUIAutomation) -> Result<T, String>) -> Result<T, String> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(|e| e.to_string())?;
        let result = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| e.to_string())
            .and_then(|uia| f(&uia));
        CoUninitialize();
        result
    }
}

fn control(
    uia: &IUIAutomation,
    cmd: Discord,
) -> Result<(HWND, IUIAutomationTogglePattern, bool), String> {
    unsafe {
        let condition = uia
            .CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(cmd.code()))
            .map_err(|e| e.to_string())?;
        let mut handle = std::ptr::null_mut();
        // Phoenix uses the same class as other GPUI apps. Verify the process
        // before searching its accessibility subtree, never match by title.
        loop {
            handle = FindWindowExW(
                std::ptr::null_mut(),
                handle,
                windows_sys::core::w!("Zed::Window"),
                std::ptr::null(),
            );
            if handle.is_null() {
                break;
            }
            if !actions::is_discord_window(handle) {
                continue;
            }
            let Ok(root) = uia.ElementFromHandle(HWND(handle)) else {
                continue;
            };
            let Ok(button) = root.FindFirst(TreeScope_Descendants, &condition) else {
                continue;
            };
            if !button
                .CurrentIsEnabled()
                .is_ok_and(|enabled| enabled.as_bool())
            {
                continue;
            }
            let Ok(pattern) =
                button.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
            else {
                continue;
            };
            let state = pattern.CurrentToggleState().map_err(|e| e.to_string())?;
            if state == ToggleState_Off || state == ToggleState_On {
                return Ok((HWND(handle), pattern, state == ToggleState_On));
            }
        }
    }
    Err(match cmd {
        Discord::SmartShare => "Открой Discord Phoenix и подключись к звонку",
        _ => "Открой главное окно Discord Phoenix",
    }
    .into())
}

fn execute(
    uia: &IUIAutomation,
    cmd: Discord,
    shared: &Arc<SharedState>,
) -> Result<&'static str, String> {
    let (window, pattern, on) = control(uia, cmd)?;
    if cmd == Discord::SmartShare {
        return stream::toggle(uia, window, pattern, on, shared);
    }
    unsafe {
        pattern.Toggle().map_err(|e| e.to_string())?;
    }
    Ok("Нажат переключатель голосовой связи")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_stream_actions_migrate_to_one_toggle() {
        for name in ["share", "stop_share", "smart_share"] {
            let action: Discord = serde_json::from_value(serde_json::json!(name)).unwrap();
            assert_eq!(action, Discord::SmartShare);
            assert_eq!(serde_json::to_value(action).unwrap(), "smart_share");
        }
    }
    #[test]
    #[ignore = "needs Discord Phoenix in a call, reads controls without invoking them"]
    fn phoenix_read_only() {
        with_automation(|uia| {
            for cmd in [Discord::Mute, Discord::Deafen, Discord::SmartShare] {
                let (hwnd, _, state) = control(uia, cmd)?;
                if cmd == Discord::SmartShare && state {
                    let root = unsafe { uia.ElementFromHandle(hwnd) }.map_err(|e| e.to_string())?;
                    assert!(stream::stop_button(uia, &root).is_some());
                }
                println!("{cmd:?} {state}");
            }
            Ok(())
        })
        .unwrap();
    }
}
