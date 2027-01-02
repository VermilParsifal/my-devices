//! Actions shared by device bindings. No dependency on a specific HID transport.
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
mod discord;
pub use discord::Mixer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    ToggleFifine,
}

pub const MICROPHONE: &[(Action, &str)] = &[(Action::ToggleFifine, "Мьют Fifine Q6T")];

impl Action {
    pub fn run(self, mic: &crate::microphone::Commands) {
        match self {
            Self::ToggleFifine => {
                // The Q6T worker validates the endpoint generation and reads GetMute.
                let _ = mic.send(crate::microphone::Action::Toggle);
            }
        }
    }
}

fn zoom_events(up: bool, held: bool) -> [INPUT; 3] {
    let mut v: [INPUT; 3] = unsafe { std::mem::zeroed() };
    for i in [0, 2] {
        v[i].r#type = INPUT_KEYBOARD;
        v[i].Anonymous.ki.wVk = VK_LCONTROL;
    }
    v[2].Anonymous.ki.dwFlags = KEYEVENTF_KEYUP;
    v[1].r#type = INPUT_MOUSE;
    v[1].Anonymous.mi.dwFlags = MOUSEEVENTF_WHEEL;
    v[1].Anonymous.mi.mouseData = if up { 120 } else { (-120i32) as u32 };
    if held {
        v.swap(0, 1);
    }
    v
}
pub fn zoom(up: bool) -> Result<(), &'static str> {
    unsafe {
        let held = [VK_LCONTROL, VK_RCONTROL, VK_CONTROL]
            .iter()
            .any(|&k| GetAsyncKeyState(k as i32) < 0);
        let v = zoom_events(up, held);
        let count = if held { 1 } else { 3 };
        let size = size_of::<INPUT>() as i32;
        let sent = SendInput(count, v.as_ptr(), size);
        if sent == count {
            return Ok(());
        }
        if sent != 0 && !held {
            SendInput(1, &v[2], size);
        }
        Err("Windows заблокировала масштабирование")
    }
}
#[test]
fn zoom_keeps_physical_ctrl_and_position() {
    for held in [true, false] {
        for up in [true, false] {
            let v = zoom_events(up, held);
            let wheel = v[usize::from(!held)];
            assert_eq!(wheel.r#type, INPUT_MOUSE);
            unsafe {
                assert_eq!(wheel.Anonymous.mi.dwFlags, MOUSEEVENTF_WHEEL);
                assert_eq!(
                    wheel.Anonymous.mi.mouseData as i32,
                    if up { 120 } else { -120 }
                );
                if !held {
                    assert_eq!(v[0].Anonymous.ki.wVk, VK_LCONTROL);
                    assert_eq!(v[2].Anonymous.ki.dwFlags, KEYEVENTF_KEYUP);
                }
            }
        }
    }
}
