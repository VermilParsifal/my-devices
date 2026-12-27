use super::*;

const DURATION: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Check {
    #[default]
    Idle,
    Listening(f32),
    Signal(f32),
    Quiet,
    Failed,
}

pub(super) struct Probe {
    client: IAudioClient,
    input: IAudioCaptureClient,
    device: IMMDevice,
    start: Instant,
    peak: f32,
    packets: bool,
}

impl Drop for Probe {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

impl Probe {
    fn start(device: &IMMDevice) -> Result<Self> {
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let format = client.GetMixFormat()?;
            let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 2_000_000, 0, format, None);
            CoTaskMemFree(Some(format.cast()));
            init?;
            let input = client.GetService::<IAudioCaptureClient>()?;
            client.Start()?;
            Ok(Self {
                client,
                input,
                device: device.clone(),
                start: Instant::now(),
                peak: 0.,
                packets: false,
            })
        }
    }

    fn poll(&mut self, peak: Option<f32>) -> Result<Check> {
        // Drain WASAPI packets without copying any audio. Read only the Windows meter.
        unsafe {
            for _ in 0..32 {
                if self.input.GetNextPacketSize()? == 0 {
                    break;
                }
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                self.input
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                self.input.ReleaseBuffer(frames)?;
                self.packets |= frames > 0;
            }
        }
        if self.packets {
            if let Some(value) = peak {
                self.peak = self.peak.max(value);
            }
        }
        let remaining = DURATION.saturating_sub(self.start.elapsed());
        Ok(if remaining.is_zero() {
            result(self.packets, peak.map(|_| self.peak))
        } else {
            Check::Listening(remaining.as_secs_f32())
        })
    }
}

fn result(packets: bool, peak: Option<f32>) -> Check {
    match peak {
        Some(value) if packets && value.is_finite() => {
            if value >= 0.001 {
                Check::Signal(value)
            } else {
                Check::Quiet
            }
        }
        _ => Check::Failed,
    }
}

pub(super) fn update(
    probe: &mut Option<Probe>,
    device: Option<&Device>,
    action: Action,
    visible: bool,
    status: &Status,
) -> Option<Check> {
    let starting = action == Action::StartCheck;
    if action == Action::StopCheck {
        *probe = None;
        return Some(Check::Idle);
    }
    if !starting && probe.is_none() {
        return None;
    }
    let state = match (device, status) {
        (Some(d), Status::Active(r)) if visible && !r.muted => {
            if starting {
                *probe = Probe::start(&d.device).ok();
            }
            match probe {
                Some(p) if p.device == d.device => p.poll(r.peak).unwrap_or(Check::Failed),
                _ => Check::Failed,
            }
        }
        _ => Check::Idle,
    };
    if !matches!(state, Check::Listening(_)) {
        *probe = None;
    }
    Some(state)
}

#[test]
fn distinguish_silence_from_capture_failure() {
    assert_eq!(result(false, Some(0.5)), Check::Failed);
    assert_eq!(result(true, None), Check::Failed);
    assert_eq!(result(true, Some(0.0001)), Check::Quiet);
    assert_eq!(result(true, Some(0.05)), Check::Signal(0.05));
}

#[test]
#[ignore = "activates the Fifine Q6T input for five seconds"]
fn live_check() {
    let mic = Client::start(Default::default());
    mic.tx.send(Action::StartCheck).unwrap();
    for _ in 0..35 {
        std::thread::sleep(Duration::from_millis(200));
        let state = mic.check();
        if matches!(state, Check::Signal(_) | Check::Quiet) {
            println!("{state:?}");
            return;
        }
        assert!(matches!(state, Check::Listening(_)), "{state:?}");
        mic.tx.send(Action::Meter).unwrap();
    }
    panic!("check did not finish");
}
