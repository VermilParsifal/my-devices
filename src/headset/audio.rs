use std::ptr::null;
use windows::Win32::{
    Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
    Media::Audio::{Endpoints::IAudioEndpointVolume, *},
    System::Com::{StructuredStorage::*, *},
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

unsafe fn endpoint(flow: EDataFlow, suffix: &str, change: Change) -> Result<State> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = en.EnumAudioEndpoints(
            flow,
            DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_DISABLED.0),
        )?;
        let mut state = State::Missing;
        for i in 0..devices.GetCount()? {
            let d = devices.Item(i)?;
            let mut v = d
                .OpenPropertyStore(STGM_READ)?
                .GetValue(&PKEY_Device_FriendlyName)?;
            let name = PropVariantToStringAlloc(&v);
            PropVariantClear(&mut v)?;
            let name = name?;
            let text = name.to_string().unwrap_or_default();
            CoTaskMemFree(Some(name.0.cast()));
            if !text.to_ascii_uppercase().ends_with(suffix) {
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
pub fn update(mic: bool, change: Change) -> Result<State> {
    update_device(
        if mic { eCapture } else { eRender },
        "(HATOR HYPERPUNK 3)",
        change,
    )
}
pub fn kiyo(change: Change) -> Result<State> {
    update_device(eCapture, "(RAZER KIYO)", change)
}
fn update_device(flow: EDataFlow, suffix: &str, change: Change) -> Result<State> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let result = endpoint(flow, suffix, change);
        CoUninitialize();
        result
    }
}
#[test]
#[ignore = "requires USB receiver"]
fn live_read() {
    for mic in [false, true] {
        println!("{:?}", update(mic, Change::Read).unwrap())
    }
}
