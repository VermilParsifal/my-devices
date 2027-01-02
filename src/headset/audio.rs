use std::ptr::null;
use windows::Win32::{
    Media::Audio::{Endpoints::IAudioEndpointVolume, *},
    System::Com::*,
};
use windows::core::Result;

#[derive(Debug, Clone, Copy, Default)]
pub enum State {
    #[default]
    Missing,
    Disabled,
    Active {
        volume: f32,
        mute: bool,
        channels: Option<[f32; 2]>,
    },
}
#[derive(Clone, Copy)]
pub enum Change {
    Read,
    Volume(f32),
    Step(i32),
    Mute(bool),
    ToggleMute,
    Channel(u32, f32),
}

#[derive(Clone, Copy)]
enum Target {
    Usb(&'static str),
    Redmi(u64),
}
unsafe fn endpoint(flow: EDataFlow, target: Target, change: Change) -> Result<State> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = en.EnumAudioEndpoints(
            flow,
            DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_DISABLED.0),
        )?;
        let mut state = State::Missing;
        for i in 0..devices.GetCount()? {
            let d = devices.Item(i)?;
            let matches = match target {
                Target::Usb(parent) => crate::microphone::audio_parent_matches(&d, parent)?,
                Target::Redmi(addr) => {
                    d.GetState()? == DEVICE_STATE_ACTIVE
                        && identify(&d, Some(addr)).ok() == Some(Output::Redmi)
                }
            };
            if !matches {
                continue;
            }
            if d.GetState()? != DEVICE_STATE_ACTIVE {
                state = State::Disabled;
                continue;
            }
            let vol: IAudioEndpointVolume = d.Activate(CLSCTX_ALL, None)?;
            match change {
                Change::Read => {}
                Change::Volume(v) => vol.SetMasterVolumeLevelScalar(v, null())?,
                Change::Step(n) => {
                    let v = vol.GetMasterVolumeLevelScalar()?;
                    vol.SetMasterVolumeLevelScalar((v + n as f32 * 0.02).clamp(0., 1.), null())?;
                }
                Change::Mute(m) => vol.SetMute(m, null())?,
                Change::ToggleMute => vol.SetMute(!vol.GetMute()?.as_bool(), null())?,
                Change::Channel(i, v) => vol.SetChannelVolumeLevelScalar(i, v, null())?,
            }
            let channels = if vol.GetChannelCount()? == 2 {
                Some([
                    vol.GetChannelVolumeLevelScalar(0)?,
                    vol.GetChannelVolumeLevelScalar(1)?,
                ])
            } else {
                None
            };
            return Ok(State::Active {
                volume: vol.GetMasterVolumeLevelScalar()?,
                mute: vol.GetMute()?.as_bool(),
                channels,
            });
        }
        Ok(state)
    }
}
pub(crate) const HATOR: &str = r"USB\VID_379A&PID_6300&MI_00\";

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Output {
    #[default]
    Other,
    Hator,
    Redmi,
}

fn classify(id: &str, address: Option<u64>) -> Output {
    let id = id.to_ascii_uppercase();
    if id.starts_with(HATOR) {
        Output::Hator
    } else if id.starts_with(r"BTHENUM\{0000110B-")
        && address.is_some_and(|a| id.contains(&format!("&{a:012X}_")))
    {
        Output::Redmi
    } else {
        Output::Other
    }
}

// Only the stereo A2DP parent of this pair qualifies. Ignore Hands-Free.
pub(crate) fn default_output(address: Option<u64>) -> Result<Output> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        identify(&en.GetDefaultAudioEndpoint(eRender, eMultimedia)?, address)
    }
}

fn identify(d: &IMMDevice, address: Option<u64>) -> Result<Output> {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
    unsafe {
        let id = d.GetId()?;
        let name = id.to_string();
        CoTaskMemFree(Some(id.0.cast()));
        let path: Vec<_> = format!(r"SWD\MMDEVAPI\{}", name?)
            .encode_utf16()
            .chain([0])
            .collect();
        let mut node = 0;
        if CM_Locate_DevNodeW(&mut node, path.as_ptr(), 0) != CR_SUCCESS {
            return Ok(Output::Other);
        }
        let mut parent = 0;
        let mut buf = [0; 256];
        if CM_Get_Parent(&mut parent, node, 0) == CR_SUCCESS
            && CM_Get_Device_IDW(parent, buf.as_mut_ptr(), buf.len() as u32, 0) == CR_SUCCESS
        {
            return Ok(classify(&String::from_utf16_lossy(&buf), address));
        }
        Ok(Output::Other)
    }
}

#[test]
fn output_identity() {
    let a = Some(0x123456abcdef);
    assert_eq!(classify(HATOR, a), Output::Hator);
    for (service, expected) in [("110b", Output::Redmi), ("111e", Output::Other)] {
        let id = format!(r"BTHENUM\{{0000{service}-0000}}\A&0&123456ABCDEF_C00000000");
        assert_eq!(classify(&id, a), expected);
        assert_eq!(classify(&id, None), Output::Other);
        assert_eq!(classify(&id, Some(1)), Output::Other);
    }
    assert_eq!(classify(r"HDAUDIO\HDMI", a), Output::Other);
}
pub fn update(mic: bool, change: Change) -> Result<State> {
    update_device(
        if mic { eCapture } else { eRender },
        Target::Usb(HATOR),
        change,
    )
}
pub fn kiyo(change: Change) -> Result<State> {
    update_device(
        eCapture,
        Target::Usb(r"USB\VID_1532&PID_0E03&MI_02\"),
        change,
    )
}
pub(crate) fn redmi(address: u64, change: Change) -> Result<State> {
    update_device(eRender, Target::Redmi(address), change)
}
fn update_device(flow: EDataFlow, target: Target, change: Change) -> Result<State> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let result = endpoint(flow, target, change);
        CoUninitialize();
        result
    }
}
#[test]
#[ignore = "requires USB receiver"]
fn live_read() {
    println!("Kiyo {:?}", kiyo(Change::Read).unwrap());
    for mic in [false, true] {
        println!("{:?}", update(mic, Change::Read).unwrap())
    }
}
