use super::*;

#[cfg(test)]
static SENT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
const RATE: usize = 48_000;
// Keep at most 40 ms queued even when the UI or audio worker stalls.
const QUEUE: u32 = RATE as u32 / 25;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Check {
    #[default]
    Idle,
    Monitoring,
    Failed,
    HeadphonesUnavailable,
}

struct Stream(IAudioClient);
impl Drop for Stream {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.Stop();
        }
    }
}

impl Stream {
    fn open(device: &IMMDevice, channels: u16) -> Result<Self> {
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: channels,
            nSamplesPerSec: RATE as u32,
            nAvgBytesPerSec: RATE as u32 * u32::from(channels) * 2,
            nBlockAlign: channels * 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                600_000,
                0,
                &format,
                None,
            )?;
            Ok(Self(client))
        }
    }
}

// Never use the Windows default output, even if the receiver disappears.
fn headphones() -> Result<Option<IMMDevice>> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for i in 0..devices.GetCount()? {
            let device = devices.Item(i)?;
            if audio_parent_matches(&device, crate::headset::audio::HATOR)? {
                let vol: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
                if !vol.GetMute()?.as_bool() && vol.GetMasterVolumeLevelScalar()? > 0.0 {
                    return Ok(Some(device));
                }
            }
        }
        Ok(None)
    }
}

pub(super) struct Probe {
    device: IMMDevice,
    input: IAudioCaptureClient,
    output: IAudioRenderClient,
    _capture: Stream,
    render: Stream,
    capacity: u32,
    playing: bool,
}

impl Probe {
    fn start(device: &IMMDevice, headset: &IMMDevice) -> Result<Self> {
        let render = Stream::open(headset, 2)?;
        let capture = Stream::open(device, 1)?;
        unsafe {
            let input = capture.0.GetService::<IAudioCaptureClient>()?;
            let output = render.0.GetService::<IAudioRenderClient>()?;
            let capacity = render.0.GetBufferSize()?.min(QUEUE);
            capture.0.Start()?;
            Ok(Self {
                device: device.clone(),
                input,
                output,
                _capture: capture,
                render,
                capacity,
                playing: false,
            })
        }
    }

    // Pass each packet straight to WASAPI. No clip or playback history.
    pub(super) fn pump(&mut self) -> Result<()> {
        unsafe {
            for _ in 0..16 {
                if self.input.GetNextPacketSize()? == 0 {
                    break;
                }
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                self.input
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
                let samples = if silent {
                    None
                } else {
                    // Mono PCM remains readable until ReleaseBuffer below.
                    Some(std::slice::from_raw_parts(
                        data.cast::<i16>(),
                        frames as usize,
                    ))
                };
                let sent = self.forward(frames, samples);
                self.input.ReleaseBuffer(frames)?;
                sent?;
            }
        }
        Ok(())
    }

    fn forward(&mut self, frames: u32, samples: Option<&[i16]>) -> Result<()> {
        unsafe {
            let queued = self.render.0.GetCurrentPadding()?;
            let count = frames.min(self.capacity.saturating_sub(queued));
            if count > 0 {
                let out = self.output.GetBuffer(count)?;
                let flags = if let Some(mono) = samples {
                    // The render stream expects interleaved stereo 16-bit PCM.
                    for (i, pair) in stereo_tail(mono, count as usize).enumerate() {
                        out.cast::<[i16; 2]>().add(i).write(pair);
                    }
                    0
                } else {
                    AUDCLNT_BUFFERFLAGS_SILENT.0 as u32
                };
                self.output.ReleaseBuffer(count, flags)?;
                #[cfg(test)]
                SENT.fetch_add(count as usize, std::sync::atomic::Ordering::Relaxed);
            }
            if !self.playing && queued + count >= self.capacity / 2 {
                self.render.0.Start()?;
                self.playing = true;
            }
        }
        Ok(())
    }
}

fn stereo_tail(mono: &[i16], count: usize) -> impl Iterator<Item = [i16; 2]> + '_ {
    mono[mono.len().saturating_sub(count)..]
        .iter()
        .map(|&v| [v, v])
}

pub(super) fn update(
    probe: &mut Option<Probe>,
    device: Option<&Device>,
    action: Action,
    status: &Status,
) -> Option<Check> {
    if action == Action::StopCheck {
        *probe = None;
        return Some(Check::Idle);
    }
    let active = device.filter(|_| matches!(status, Status::Active(r) if !r.muted));
    if let Some(p) = probe {
        if active.is_none_or(|d| d.device != p.device) {
            *probe = None;
            return Some(Check::Idle);
        }
        return None;
    }
    if action != Action::StartCheck {
        return None;
    }
    let device = active?;
    let Ok(Some(headset)) = headphones() else {
        return Some(Check::HeadphonesUnavailable);
    };
    *probe = Probe::start(&device.device, &headset).ok();
    Some(if probe.is_some() {
        Check::Monitoring
    } else {
        Check::Failed
    })
}

#[test]
fn live_stereo_keeps_level_and_discards_backlog() {
    let mono = [i16::MIN, -7, 0, i16::MAX];
    assert_eq!(
        stereo_tail(&mono, 4).collect::<Vec<_>>(),
        [[i16::MIN; 2], [-7; 2], [0; 2], [i16::MAX; 2]]
    );
    assert_eq!(
        stereo_tail(&mono, 2).collect::<Vec<_>>(),
        [[0; 2], [i16::MAX; 2]]
    );
    assert_eq!(stereo_tail(&mono, 0).count(), 0);
}

#[test]
#[ignore = "routes Q6T live to HATOR for seven seconds"]
fn live_check() {
    let mic = Client::start(Default::default());
    mic.tx.send(Action::StartCheck).unwrap();
    for _ in 0..35 {
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(mic.check(), Check::Monitoring);
        mic.tx.send(Action::Meter).unwrap();
    }
    mic.tx.send(Action::StopCheck).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(mic.check(), Check::Idle);
    let sent = SENT.load(std::sync::atomic::Ordering::Relaxed);
    println!("Rendered {sent} stereo frames");
    assert!(sent > RATE * 6);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(SENT.load(std::sync::atomic::Ordering::Relaxed), sent);
}
