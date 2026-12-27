use super::*;
use std::{fs, path::PathBuf};

const ROOT: &str = r"USB\VID_3142&PID_0C66\";

#[derive(PartialEq, Debug)]
pub(super) struct Identity {
    endpoint: String,
    usb: String,
}

fn parent(node: u32) -> Option<(u32, String)> {
    let mut parent = 0;
    let mut buf = [0u16; 256];
    unsafe {
        if CM_Get_Parent(&mut parent, node, 0) != CR_SUCCESS
            || CM_Get_Device_IDW(parent, buf.as_mut_ptr(), buf.len() as u32, 0) != CR_SUCCESS
        {
            return None;
        }
    }
    let len = buf.iter().position(|&x| x == 0)?;
    Some((
        parent,
        String::from_utf16_lossy(&buf[..len]).to_ascii_uppercase(),
    ))
}

fn identity(device: &IMMDevice) -> Result<Option<Identity>> {
    unsafe {
        let ptr = device.GetId()?;
        let name = ptr.to_string();
        CoTaskMemFree(Some(ptr.0.cast()));
        let endpoint = name?;
        let path: Vec<_> = format!(r"SWD\MMDEVAPI\{endpoint}")
            .encode_utf16()
            .chain([0])
            .collect();
        let mut node = 0;
        if CM_Locate_DevNodeW(&mut node, path.as_ptr(), 0) != CR_SUCCESS {
            return Ok(None);
        }
        let Some((audio, interface)) = parent(node) else {
            return Ok(None);
        };
        if !matches_parent(&interface, FIFINE) {
            return Ok(None);
        }
        let Some((_, usb)) = parent(audio) else {
            return Ok(None);
        };
        Ok(matches_parent(&usb, ROOT).then_some(Identity { endpoint, usb }))
    }
}

fn discover() -> Result<std::result::Result<(IMMDevice, Identity), Status>> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let list = en.EnumAudioEndpoints(
            eCapture,
            DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_DISABLED.0),
        )?;
        let mut found = None;
        let mut missing = Status::Missing;
        for i in 0..list.GetCount()? {
            let d = list.Item(i)?;
            match d.GetState()? {
                DEVICE_STATE_ACTIVE => {
                    if let Some(id) = identity(&d)? {
                        if found.is_some() {
                            return Ok(Err(Status::Ambiguous));
                        }
                        found = Some((d, id));
                    }
                }
                DEVICE_STATE_DISABLED if audio_parent_matches(&d, FIFINE).unwrap_or(false) => {
                    missing = Status::Disabled
                }
                _ => {}
            }
        }
        Ok(found.ok_or(missing))
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Profile {
    usb: String,
    level: f32,
    muted: bool,
}
impl Profile {
    fn for_device(&self, id: &str) -> bool {
        self.usb == id && matches_parent(id, ROOT) && (0.0..=1.0).contains(&self.level)
    }
}
#[derive(Default)]
pub(super) struct Binding {
    pub device: Option<Device>,
    pub changed: bool,
    scan: Option<Instant>,
    muted_usb: Option<String>,
    file: Option<PathBuf>,
    profile: Option<Profile>,
    save_error: bool,
}
pub(super) fn validated(action: Action, current: bool) -> Action {
    if current
        || matches!(
            action,
            Action::StopCheck | Action::Reconnect | Action::Rescan
        )
    {
        action
    } else {
        Action::Refresh
    }
}
impl Binding {
    pub fn new() -> Self {
        let file = std::env::var_os("LOCALAPPDATA")
            .map(|p| PathBuf::from(p).join("my-devices/fifine.json"));
        let profile = file
            .as_ref()
            .and_then(|p| fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        Self {
            file,
            profile,
            ..Default::default()
        }
    }
    fn save(&mut self, p: Option<Profile>) -> std::io::Result<()> {
        let path = self
            .file
            .as_ref()
            .ok_or_else(|| std::io::Error::other("LOCALAPPDATA"))?;
        if let Some(value) = &p {
            fs::create_dir_all(path.parent().unwrap())?;
            let tmp = path.with_extension("tmp");
            fs::write(&tmp, serde_json::to_vec(value)?)?;
            fs::rename(tmp, path)?;
        } else if path.try_exists()? {
            fs::remove_file(path)?;
        }
        self.profile = p;
        Ok(())
    }
    pub fn process(&mut self, action: &mut Action, fast: bool) -> Result<Status> {
        self.changed = false;
        let force = *action == Action::Reconnect;
        let invalid = self
            .device
            .as_ref()
            .is_none_or(|d| unsafe { d.device.GetState().ok() != Some(DEVICE_STATE_ACTIVE) });
        if invalid
            || !matches!(action, Action::Meter | Action::Refresh | Action::StopCheck)
            || self
                .scan
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(3))
        {
            self.scan = Some(Instant::now());
            let (endpoint, id) = match discover()? {
                Ok(pair) => pair,
                Err(status) => {
                    self.changed = self.device.take().is_some();
                    *action = validated(*action, false);
                    return Ok(status);
                }
            };
            let different = self.device.as_ref().is_none_or(|d| d.identity != id);
            if different || force || invalid {
                self.changed = true;
                *action = validated(*action, false);
                self.device = None;
                let profile = self.profile.as_ref().filter(|p| p.for_device(&id.usb));
                let d = Device::open(endpoint, id)?;
                // Never automatically unmute, even when restoring an unmuted profile.
                unsafe {
                    if self.muted_usb.as_ref() == Some(&d.identity.usb)
                        || ((invalid || different) && profile.is_some_and(|p| p.muted))
                    {
                        d.control.SetMute(true, null())?;
                    }
                    if (invalid || different)
                        && let Some(p) = profile
                    {
                        d.control.SetMasterVolumeLevelScalar(p.level, null())?;
                    }
                }
                self.device = Some(d);
            }
        }
        let d = self.device.as_ref().unwrap();
        let mut reading = d.read(*action, fast)?;
        let usb = d.identity.usb.clone();
        self.muted_usb = reading.muted.then(|| usb.clone());
        if *action == Action::Save {
            let level = unsafe { d.control.GetMasterVolumeLevelScalar()? };
            self.save_error = self
                .save(Some(Profile {
                    usb: usb.clone(),
                    level,
                    muted: reading.muted,
                }))
                .is_err();
        } else if *action == Action::Forget {
            self.save_error = self.save(None).is_err();
        }
        reading.profile = self
            .profile
            .as_ref()
            .filter(|p| p.for_device(&usb))
            .map(|p| ((p.level * 100.).round() as u32, p.muted));
        reading.profile_error = self.save_error;
        Ok(Status::Active(reading))
    }
}

#[test]
fn stale_commands_cannot_control_a_new_input() {
    for a in [
        Action::Level(25),
        Action::Gain(2.),
        Action::Toggle,
        Action::StartCheck,
        Action::Step(1),
        Action::Save,
        Action::Forget,
    ] {
        assert_eq!(validated(a, false), Action::Refresh);
        assert_eq!(validated(a, true), a);
    }
    assert_eq!(validated(Action::StopCheck, false), Action::StopCheck);
}
#[test]
fn usb_profile_excludes_remote_and_other_units() {
    let mut p = Profile {
        usb: format!("{ROOT}1234"),
        level: 0.96,
        muted: true,
    };
    assert!(p.for_device(&format!("{ROOT}1234")));
    assert!(!p.for_device(&format!("{ROOT}888")));
    assert!(!p.for_device("Remote Audio"));
    p.level = 1.01;
    assert!(!p.for_device(&p.usb));
}

#[test]
#[ignore = "Temporarily mute Q6T, unplug for 3 s and move it. Restores the same USB unit."]
fn live_move() {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
    }
    let mut state = Binding::default();
    let Status::Active(original) = state.process(&mut Action::Refresh, false).unwrap() else {
        panic!("No active Q6T")
    };
    let first = state.device.as_ref().unwrap();
    let usb = first.identity.usb.clone();
    let scalar = unsafe { first.control.GetMasterVolumeLevelScalar().unwrap() };
    println!("before {:?} sessions {:?}", original, first.users());
    state.profile = Some(Profile {
        usb: usb.clone(),
        level: scalar,
        muted: false,
    });
    if !original.muted {
        unsafe {
            first.control.SetMute(true, null()).unwrap();
        }
    }
    // Avoid stdout while the input is muted. A detached test runner may close
    // its pipe before the user has moved the cable.
    let mut gone = false;
    let mut result = None;
    for _ in 0..480 {
        if let Ok(s) = state.process(&mut Action::Rescan, false) {
            if let Status::Active(r) = s {
                let d = state.device.as_ref().unwrap();
                if d.identity.usb == usb && (gone || state.changed) {
                    result = Some(r);
                    break;
                }
            } else if !gone {
                gone = true;
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    // Reacquire after enumeration settles. Windows can invalidate the
    // original controls even if both USB and MMDevice IDs stay unchanged.
    drop(state.device.take());
    let mut restored = None;
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(250));
        let Ok(Ok((ep, id))) = discover() else {
            continue;
        };
        if id.usb != usb {
            continue;
        }
        let Ok(d) = Device::open(ep, id) else {
            continue;
        };
        unsafe {
            if d.control
                .SetMasterVolumeLevelScalar(scalar, null())
                .is_err()
                || d.control.SetMute(original.muted, null()).is_err()
            {
                continue;
            }
        }
        if let Ok(now) = d.read(Action::Refresh, false)
            && now.muted == original.muted
            && now.percent == original.percent
        {
            restored = Some(now);
            break;
        }
    }
    drop(state);
    unsafe {
        CoUninitialize();
    }
    println!("detached {gone}, rebound {result:?}, restored {restored:?}");
    assert!(restored.is_some());
    let r = result.expect("reconnect timeout");
    assert!(r.muted);
    assert_eq!(r.percent, original.percent);
}

#[test]
fn profile_roundtrip() {
    let path = std::env::temp_dir().join(format!("my-devices-q6t-{}.json", std::process::id()));
    let mut state = Binding {
        file: Some(path.clone()),
        ..Default::default()
    };
    let usb = format!("{ROOT}0001");
    for level in [0.51, 0.96] {
        state
            .save(Some(Profile {
                usb: usb.clone(),
                level,
                muted: true,
            }))
            .unwrap();
        let profile: Profile = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(profile.for_device(&usb) && profile.muted);
        assert_eq!(profile.level, level);
    }
    state.save(None).unwrap();
    assert!(!path.exists());
}
