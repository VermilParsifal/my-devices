use super::*;

const RATE: usize = 48_000;
const FRAMES: usize = RATE * 5;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Check {
    #[default]
    Idle,
    Listening(f32),
    Playing(f32),
    Signal(f32),
    Quiet,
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
                2_000_000,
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

enum Phase {
    Record(IAudioCaptureClient, Stream),
    Play(IAudioRenderClient, Stream, usize),
}

pub(super) struct Probe {
    phase: Phase,
    device: IMMDevice,
    samples: Vec<i16>,
    start: Instant,
}

impl Probe {
    fn start(device: &IMMDevice) -> Result<Self> {
        let stream = Stream::open(device, 1)?;
        unsafe {
            let input = stream.0.GetService::<IAudioCaptureClient>()?;
            stream.0.Start()?;
            Ok(Self {
                phase: Phase::Record(input, stream),
                device: device.clone(),
                start: Instant::now(),
                samples: Vec::with_capacity(FRAMES),
            })
        }
    }

    fn poll(&mut self) -> Result<Check> {
        let timeout = self.start.elapsed() > Duration::from_secs(6);
        match &mut self.phase {
            Phase::Record(input, capture) => {
                if timeout {
                    return Ok(Check::Failed);
                }
                read_packets(input, &mut self.samples)?;
                if self.samples.len() < FRAMES {
                    return Ok(Check::Listening(seconds(FRAMES - self.samples.len())));
                }
                unsafe {
                    capture.0.Stop()?;
                }
                let Some(device) = headphones()? else {
                    return Ok(Check::HeadphonesUnavailable);
                };
                let stream = Stream::open(&device, 2)?;
                let output = unsafe { stream.0.GetService::<IAudioRenderClient>()? };
                let sent = fill(&stream, &output, &self.samples, 0)?;
                unsafe {
                    stream.0.Start()?;
                }
                self.phase = Phase::Play(output, stream, sent);
                self.start = Instant::now();
                Ok(Check::Playing(seconds(FRAMES)))
            }
            Phase::Play(output, stream, sent) => {
                if timeout {
                    return Ok(Check::HeadphonesUnavailable);
                }
                *sent += fill(stream, output, &self.samples[*sent..], unsafe {
                    stream.0.GetCurrentPadding()?
                })?;
                let pending = unsafe { stream.0.GetCurrentPadding()? } as usize;
                let remaining = FRAMES - *sent + pending;
                if remaining == 0 {
                    Ok(result(&self.samples))
                } else {
                    Ok(Check::Playing(seconds(remaining)))
                }
            }
        }
    }
}

fn seconds(frames: usize) -> f32 {
    frames as f32 / RATE as f32
}

fn read_packets(input: &IAudioCaptureClient, samples: &mut Vec<i16>) -> Result<()> {
    unsafe {
        for _ in 0..32 {
            if samples.len() == FRAMES || input.GetNextPacketSize()? == 0 {
                break;
            }
            let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
            input.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            let count = (frames as usize).min(FRAMES - samples.len());
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                samples.resize(samples.len() + count, 0);
            } else {
                // The negotiated capture format is mono 16-bit PCM.
                samples.extend_from_slice(std::slice::from_raw_parts(data.cast::<i16>(), count));
            }
            input.ReleaseBuffer(frames)?;
        }
    }
    Ok(())
}

fn fill(
    stream: &Stream,
    output: &IAudioRenderClient,
    samples: &[i16],
    padding: u32,
) -> Result<usize> {
    unsafe {
        let count = samples
            .len()
            .min(stream.0.GetBufferSize()?.saturating_sub(padding) as usize);
        if count > 0 {
            let data = output.GetBuffer(count as u32)?;
            // WASAPI owns the writable interleaved stereo buffer until ReleaseBuffer.
            let stereo = std::slice::from_raw_parts_mut(data.cast::<[i16; 2]>(), count);
            duplicate_channels(&samples[..count], stereo);
            output.ReleaseBuffer(count as u32, 0)?;
        }
        Ok(count)
    }
}

fn duplicate_channels(mono: &[i16], stereo: &mut [[i16; 2]]) {
    for (frame, &value) in stereo.iter_mut().zip(mono) {
        *frame = [value, value];
    }
}

fn result(samples: &[i16]) -> Check {
    match samples.iter().map(|v| v.unsigned_abs()).max() {
        Some(peak) if peak >= 33 => Check::Signal(peak as f32 / 32768.),
        Some(_) => Check::Quiet,
        None => Check::Failed,
    }
}

pub(super) fn update(
    probe: &mut Option<Probe>,
    device: Option<&Device>,
    action: Action,
    visible: bool,
    status: &Status,
) -> Option<Check> {
    if action == Action::StopCheck {
        *probe = None;
        return Some(Check::Idle);
    }
    let starting = action == Action::StartCheck;
    if !starting && probe.is_none() {
        return None;
    }
    let state = match (device, status) {
        (Some(d), Status::Active(r)) if visible && !r.muted => {
            if starting {
                *probe = None;
                if !matches!(headphones(), Ok(Some(_))) {
                    return Some(Check::HeadphonesUnavailable);
                }
                *probe = Probe::start(&d.device).ok();
            }
            match probe {
                Some(p) if p.device == d.device => p.poll().unwrap_or(Check::Failed),
                _ => Check::Failed,
            }
        }
        _ => Check::Idle,
    };
    if !matches!(state, Check::Listening(_) | Check::Playing(_)) {
        *probe = None;
    }
    Some(state)
}

#[test]
fn playback_preserves_both_channels_and_level() {
    let mut stereo = [[0; 2]; 4];
    duplicate_channels(&[i16::MIN, -7, 0, i16::MAX], &mut stereo);
    assert_eq!(stereo, [[i16::MIN; 2], [-7; 2], [0; 2], [i16::MAX; 2]]);
}

#[test]
fn distinguish_silence_from_capture_failure() {
    assert_eq!(result(&[]), Check::Failed);
    assert_eq!(result(&[0, -32, 12]), Check::Quiet);
    assert_eq!(result(&[0, i16::MIN]), Check::Signal(1.));
    assert_eq!(seconds(FRAMES), 5.);
}

#[test]
#[ignore = "records five seconds from Q6T and plays once through HATOR"]
fn live_check() {
    let mic = Client::start(Default::default());
    mic.tx.send(Action::StartCheck).unwrap();
    let mut played = false;
    for _ in 0..65 {
        std::thread::sleep(Duration::from_millis(200));
        let state = mic.check();
        match state {
            Check::Playing(_) => played = true,
            Check::Listening(_) => assert!(!played),
            Check::Signal(_) | Check::Quiet => {
                assert!(played);
                return;
            }
            _ => panic!("{state:?}"),
        }
        mic.tx.send(Action::Meter).unwrap();
    }
    panic!("check did not finish");
}
