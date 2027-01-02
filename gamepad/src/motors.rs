use crate::hid::RawState;
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::Input::XboxController::*;

pub const DURATION: Duration = Duration::from_millis(500);
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Motor {
    Left,
    Right,
    Both,
}

impl Motor {
    pub fn levels(self, strength: [u8; 2]) -> (u8, u8) {
        let [left, right] = strength.map(|v| (v.min(100) as u16 * 255 / 100) as u8);
        match self {
            Self::Left => (left, 0),
            Self::Right => (0, right),
            Self::Both => (left, right),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Pulse {
    pub motor: Motor,
    pub strength: [u8; 2],
    pub until: Instant,
}
impl Pulse {
    pub fn new(motor: Motor, strength: [u8; 2]) -> Self {
        Self {
            motor,
            strength,
            until: Instant::now() + DURATION,
        }
    }
    pub fn output(&self, now: Instant) -> Option<(u8, u8)> {
        (now < self.until).then(|| self.motor.levels(self.strength))
    }
}

pub(crate) fn read(index: u32) -> Option<RawState> {
    let mut state: XINPUT_STATE = unsafe { std::mem::zeroed() };
    if unsafe { XInputGetState(index, &mut state) } != 0 {
        return None;
    }
    Some(decode(state.Gamepad))
}

pub(crate) fn decode(pad: XINPUT_GAMEPAD) -> RawState {
    let pressed = |mask| pad.wButtons & mask != 0;
    let axis = |value: i16| ((value as i32 + 32768) >> 8) as u8;
    RawState {
        lx: axis(pad.sThumbLX),
        ly: 255 - axis(pad.sThumbLY),
        rx: axis(pad.sThumbRX),
        ry: 255 - axis(pad.sThumbRY),
        lt: pad.bLeftTrigger,
        rt: pad.bRightTrigger,
        guide: pressed(0x0400), // Guide is exposed by XInputGetStateEx only.
        a: pressed(XINPUT_GAMEPAD_A),
        b: pressed(XINPUT_GAMEPAD_B),
        x: pressed(XINPUT_GAMEPAD_X),
        y: pressed(XINPUT_GAMEPAD_Y),
        lb: pressed(XINPUT_GAMEPAD_LEFT_SHOULDER),
        rb: pressed(XINPUT_GAMEPAD_RIGHT_SHOULDER),
        l3: pressed(XINPUT_GAMEPAD_LEFT_THUMB),
        r3: pressed(XINPUT_GAMEPAD_RIGHT_THUMB),
        back: pressed(XINPUT_GAMEPAD_BACK),
        start: pressed(XINPUT_GAMEPAD_START),
        hat: match pad.wButtons & 15 {
            1 => 0,
            9 => 1,
            8 => 2,
            10 => 3,
            2 => 4,
            6 => 5,
            4 => 6,
            5 => 7,
            _ => 8,
        },
        ..Default::default()
    }
}

// XInput does not expose a VID/PID for each slot. Never guess between controllers.
fn single_slot() -> Option<u32> {
    let mut slots = (0..4).filter(|&index| read(index).is_some());
    let slot = slots.next()?;
    slots.next().is_none().then_some(slot)
}

pub struct Xbox {
    slot: Option<u32>,
    next_scan: Instant,
    // Each pulse owns its timeout even if the settings page is closed.
    running: Option<(std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>)>,
}

impl Xbox {
    pub fn new() -> Self {
        Self {
            slot: None,
            next_scan: Instant::now(),
            running: None,
        }
    }
    pub fn sample(&mut self) -> Option<RawState> {
        if Instant::now() >= self.next_scan {
            self.slot = single_slot();
            self.next_scan = Instant::now() + Duration::from_secs(2);
        }
        read(self.slot?)
    }
    pub fn stop(&mut self) {
        if let Some((stop, thread)) = self.running.take() {
            let _ = stop.send(());
            let _ = thread.join();
        }
    }
    pub fn play(&mut self, pulse: Pulse) -> bool {
        self.stop();
        let Some(slot) = self.slot else { return false };
        if single_slot() != Some(slot) {
            return false;
        }
        let (l, r) = pulse.motor.levels(pulse.strength);
        let command = XINPUT_VIBRATION {
            wLeftMotorSpeed: l as u16 * 257,
            wRightMotorSpeed: r as u16 * 257,
        };
        let (stop, rx) = std::sync::mpsc::channel();
        let (tx, started) = std::sync::mpsc::sync_channel(1);
        let Ok(thread) = std::thread::Builder::new()
            .name("xinput-test".into())
            .spawn(move || {
                let ok = unsafe { XInputSetState(slot, &command) } == 0;
                let _ = tx.send(ok);
                if ok {
                    let _ = rx.recv_timeout(DURATION);
                    unsafe {
                        XInputSetState(
                            slot,
                            &XINPUT_VIBRATION {
                                wLeftMotorSpeed: 0,
                                wRightMotorSpeed: 0,
                            },
                        );
                    }
                }
            })
        else {
            return false;
        };
        self.running = Some((stop, thread));
        started
            .recv_timeout(Duration::from_millis(100))
            .unwrap_or(false)
    }
}
impl Drop for Xbox {
    fn drop(&mut self) {
        self.stop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolates_motors_and_expires() {
        assert_eq!(Motor::Left.levels([40, 70]), (102, 0));
        assert_eq!(Motor::Right.levels([40, 70]), (0, 178));
        assert_eq!(Motor::Both.levels([40, 70]), (102, 178));
        assert_eq!(Motor::Both.levels([0, 100]), (0, 255));
        let pulse = Pulse::new(Motor::Right, [0, 100]);
        assert_eq!(pulse.output(pulse.until - DURATION), Some((0, 255)));
        assert_eq!(pulse.output(pulse.until), None);
    }
    #[test]
    fn maps_xbox_to_controller_coordinates() {
        let mut pad: XINPUT_GAMEPAD = unsafe { std::mem::zeroed() };
        pad.wButtons = XINPUT_GAMEPAD_A | XINPUT_GAMEPAD_DPAD_RIGHT | XINPUT_GAMEPAD_DPAD_UP;
        pad.sThumbLY = i16::MAX;
        pad.sThumbRX = i16::MIN;
        pad.bLeftTrigger = 62;
        let s = decode(pad);
        assert!(s.a && !s.b);
        assert_eq!((s.ly, s.rx, s.hat, s.lt), (0, 0, 1, 62));
    }
}
