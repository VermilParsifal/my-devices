//! Core Audio control scoped to the Q6T capture endpoint. Shared input stream only during a user-requested check.
mod check;
pub use check::Check;
use std::{
    ptr::null,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Media::Audio::{
            Endpoints::{IAudioEndpointVolume, IAudioMeterInformation},
            *,
        },
        System::Com::*,
    },
    core::Result,
};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub percent: u32,
    pub muted: bool,
    pub db: f32,
    pub range: [f32; 2],
    pub peak: Option<f32>,
    pub rate: Option<u32>,
    pub channels: u32,
    pub hardware: u32,
}
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Status {
    #[default]
    Missing,
    Disabled,
    Error,
    Active(Reading),
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    Toggle,
    Step(i32),
    Level(u32),
    Gain(f32),
    Refresh,
    Meter,
    StartCheck,
    StopCheck,
}
#[derive(Clone)]
pub struct Client {
    pub tx: mpsc::Sender<Action>,
    check: Arc<Mutex<Check>>,
    pub latest: Arc<Mutex<Status>>,
}
impl Client {
    pub(crate) fn new(tx: mpsc::Sender<Action>) -> Self {
        Self {
            tx,
            check: Default::default(),
            latest: Default::default(),
        }
    }
    pub fn check(&self) -> Check {
        *self.check.lock().unwrap()
    }
    pub fn status(&self) -> Status {
        *self.latest.lock().unwrap()
    }
    pub fn start(ctx: eframe::egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let client = Self::new(tx);
        let check = client.check.clone();
        let latest = client.latest.clone();
        std::thread::spawn(move || {
            if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
                *latest.lock().unwrap() = Status::Error;
                return;
            }
            let mut probe = None;
            let mut mic = None;
            let mut fast_until = Instant::now();
            let mut action = Action::Refresh;
            'worker: loop {
                if matches!(action, Action::Meter | Action::StartCheck) {
                    fast_until = Instant::now() + Duration::from_millis(500);
                }
                let fast = Instant::now() < fast_until;
                let status = match process(&mut mic, action, fast) {
                    Ok(s) => s,
                    Err(_) => {
                        mic = None;
                        Status::Error
                    }
                };
                let next = check::update(&mut probe, mic.as_ref(), action, &status);
                if let Some(value) = next {
                    *check.lock().unwrap() = value;
                    ctx.request_repaint();
                }
                {
                    let mut old = latest.lock().unwrap();
                    if *old != status {
                        if !matches!(status, Status::Active(r) if !r.muted) {
                            *check.lock().unwrap() = Check::Idle;
                        }
                        *old = status;
                        drop(old);
                        ctx.request_repaint();
                    }
                }
                let interval = if mic.is_none() {
                    1500
                } else if fast {
                    65
                } else {
                    400
                };
                // Service audio independently of the much slower endpoint/UI refresh.
                let deadline = Instant::now() + Duration::from_millis(interval);
                action = loop {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    let wait = if let Some(p) = &mut probe {
                        if p.pump().is_err() {
                            probe = None;
                            *check.lock().unwrap() = Check::Failed;
                            ctx.request_repaint();
                        }
                        remaining.min(Duration::from_millis(8))
                    } else {
                        remaining
                    };
                    match rx.recv_timeout(wait) {
                        Ok(a) => break a,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break 'worker,
                        _ if Instant::now() >= deadline => break Action::Refresh,
                        _ => {}
                    }
                };
            }
            drop(probe);
            drop(mic);
            unsafe { CoUninitialize() }
        });
        client
    }
}
struct Device {
    device: IMMDevice,
    control: IAudioEndpointVolume,
    meter: Option<IAudioMeterInformation>,
    rate: Option<u32>,
    range: [f32; 2],
    hardware: u32,
    channels: u32,
}
const FIFINE: &str = r"USB\VID_3142&PID_0C66&MI_00\";
fn matches_parent(id: &str, prefix: &str) -> bool {
    id.get(..prefix.len())
        .is_some_and(|part| part.eq_ignore_ascii_case(prefix))
}
pub(crate) fn audio_parent_matches(d: &IMMDevice, prefix: &str) -> Result<bool> {
    unsafe {
        // Disabled endpoints can lack a live SWD node. Only use their stored
        // USB identity for display, never to select a target for volume writes.
        if d.GetState()? == DEVICE_STATE_DISABLED {
            use windows::Win32::{Foundation::PROPERTYKEY, System::Com::StructuredStorage::*};
            const USB_PARENT: PROPERTYKEY = PROPERTYKEY {
                fmtid: windows::core::GUID::from_u128(0xb3f8fa53_0004_438e_9003_51a46e139bfc),
                pid: 2,
            };
            if let Ok(mut value) = d
                .OpenPropertyStore(STGM_READ)
                .and_then(|props| props.GetValue(&USB_PARENT))
            {
                let text = PropVariantToStringAlloc(&value);
                let _ = PropVariantClear(&mut value);
                if let Ok(text) = text {
                    let name = text.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(text.0.cast()));
                    if let Some(parent) = name.strip_prefix("{1}.") {
                        return Ok(matches_parent(parent, prefix));
                    }
                }
            }
        }
        let id = d.GetId()?;
        let name = id.to_string();
        CoTaskMemFree(Some(id.0.cast()));
        let path: Vec<_> = format!(r"SWD\MMDEVAPI\{}", name?)
            .encode_utf16()
            .chain([0])
            .collect();
        let (mut node, mut parent) = (0, 0);
        let mut buf = [0u16; 256];
        Ok(
            CM_Locate_DevNodeW(&mut node, path.as_ptr(), 0) == CR_SUCCESS
                && CM_Get_Parent(&mut parent, node, 0) == CR_SUCCESS
                && CM_Get_Device_IDW(parent, buf.as_mut_ptr(), buf.len() as u32, 0) == CR_SUCCESS
                && matches_parent(&String::from_utf16_lossy(&buf), prefix),
        )
    }
}
fn process(slot: &mut Option<Device>, action: Action, fast: bool) -> Result<Status> {
    unsafe {
        if slot
            .as_ref()
            .is_some_and(|d| d.device.GetState().ok() != Some(DEVICE_STATE_ACTIVE))
        {
            *slot = None;
        }
        if slot.is_none() {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let list = en.EnumAudioEndpoints(
                eCapture,
                DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_DISABLED.0),
            )?;
            let mut missing = Status::Missing;
            for i in 0..list.GetCount()? {
                let device = list.Item(i)?;
                if !audio_parent_matches(&device, FIFINE)? {
                    continue;
                }
                if device.GetState()? != DEVICE_STATE_ACTIVE {
                    missing = Status::Disabled;
                    continue;
                }
                let control: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
                let meter = device.Activate(CLSCTX_ALL, None).ok();
                let rate = device
                    .Activate::<IAudioClient>(CLSCTX_ALL, None)
                    .and_then(|c| c.GetMixFormat())
                    .ok()
                    .map(|fmt| {
                        let rate = (*fmt).nSamplesPerSec;
                        CoTaskMemFree(Some(fmt.cast()));
                        rate
                    });
                let (mut min, mut max, mut step) = (0., 0., 0.);
                control.GetVolumeRange(&mut min, &mut max, &mut step)?;
                let hardware = control.QueryHardwareSupport().unwrap_or(0);
                let channels = control.GetChannelCount()?;
                *slot = Some(Device {
                    device,
                    control,
                    meter,
                    rate,
                    range: [min, max],
                    hardware,
                    channels,
                });
                break;
            }
            if slot.is_none() {
                return Ok(missing);
            }
        }
        let d = slot.as_ref().unwrap();
        let v = &d.control;
        match action {
            Action::Toggle => v.SetMute(!v.GetMute()?.as_bool(), null())?,
            Action::Step(n) => v.SetMasterVolumeLevelScalar(
                (v.GetMasterVolumeLevelScalar()? + n as f32 * 0.02).clamp(0., 1.),
                null(),
            )?,
            Action::Level(p) => v.SetMasterVolumeLevelScalar(p.min(100) as f32 / 100., null())?,
            Action::Gain(db) => v.SetMasterVolumeLevel(db.clamp(d.range[0], d.range[1]), null())?,
            Action::Refresh | Action::Meter | Action::StartCheck | Action::StopCheck => {}
        }
        let peak = if fast {
            d.meter.as_ref().and_then(|m| m.GetPeakValue().ok())
        } else {
            None
        };
        Ok(Status::Active(Reading {
            percent: (v.GetMasterVolumeLevelScalar()? * 100.).round() as u32,
            muted: v.GetMute()?.as_bool(),
            db: v.GetMasterVolumeLevel()?,
            range: d.range,
            peak,
            rate: d.rate,
            channels: d.channels,
            hardware: d.hardware,
        }))
    }
}
#[test]
fn only_q6t_audio_parent() {
    assert!(matches_parent(r"USB\VID_3142&PID_0c66&MI_00\9&abc", FIFINE));
    assert!(!matches_parent(
        r"USB\VID_3142&PID_0C66&MI_03\9&abc",
        FIFINE
    ));
    assert!(!matches_parent(
        r"USB\VID_379A&PID_6300&MI_00\9&abc",
        FIFINE
    ));
}
#[test]
#[ignore = "requires Fifine Q6T"]
fn live_read() {
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() }
    let s = process(&mut None, Action::Refresh, true).unwrap();
    unsafe { CoUninitialize() }
    println!("{s:?}");
    assert!(matches!(s, Status::Active(_)));
}
