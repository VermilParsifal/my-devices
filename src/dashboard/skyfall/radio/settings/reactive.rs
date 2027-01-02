use super::*;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use windows::Win32::{
    Media::Audio::{Endpoints::IAudioMeterInformation, *},
    System::Com::*,
};
use windows_sys::Win32::{
    Graphics::Gdi::{GetDC, GetPixel, ReleaseDC},
    UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN},
};

struct Com;
impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
fn endpoint(microphone: bool) -> windows::core::Result<IAudioMeterInformation> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        en.GetDefaultAudioEndpoint(if microphone { eCapture } else { eRender }, eMultimedia)?
            .Activate(CLSCTX_ALL, None)
    }
}
fn screen() -> Res<[u8; 3]> {
    // Sample only a sparse grid on the primary monitor. No frames are retained.
    unsafe {
        let dc = GetDC(ptr::null_mut());
        if dc.is_null() {
            return Err("Экран недоступен.");
        }
        let (w, h) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let mut sum = [0u32; 3];
        let mut count = 0;
        for y in 0..4 {
            for x in 0..6 {
                let rgb = GetPixel(dc, w * (2 * x + 1) / 12, h * (2 * y + 1) / 8);
                if rgb != u32::MAX {
                    for (dst, c) in sum.iter_mut().zip(rgb.to_le_bytes()) {
                        *dst += c as u32;
                    }
                    count += 1;
                }
            }
        }
        ReleaseDC(ptr::null_mut(), dc);
        if count == 0 {
            return Err("Не удалось получить цвет экрана.");
        }
        Ok(sum.map(|v| (v / count) as u8))
    }
}
fn rhythm(history: &mut [u8; 22], peak: f32) -> Packet {
    history.rotate_right(1);
    history[0] = (peak.clamp(0., 1.).sqrt() * 6.).round() as u8;
    let mut frame = [0; 64];
    frame[0] = 13;
    // This report uses all eleven bytes, including offset 7, for level pairs.
    for (dst, pair) in frame[1..].iter_mut().zip(history.chunks_exact(2)) {
        *dst = pair[0] | (pair[1] << 4);
    }
    frame
}
pub(super) fn play(l: &Link, mode: u8, microphone: bool, stop: Receiver<()>) -> Res<()> {
    let _com = if mode == 22 {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|_| "Аудиосистема Windows недоступна.")?;
        Some(Com)
    } else {
        None
    };
    let mut meter = None;
    let mut history = [0; 22];
    let mut ticks = 0u32;
    let mut misses = 0;
    #[cfg(test)]
    let mut stats = (0u32, u8::MAX, 0u8);
    while matches!(
        stop.recv_timeout(Duration::from_millis(62)),
        Err(RecvTimeoutError::Timeout)
    ) {
        let epoch = crate::session::lighting_epoch();
        if crate::session::locked(epoch) {
            continue;
        }
        let frame = if mode == 21 {
            let [r, g, b] = screen()?;
            packet(&[14, r, g, b], &[])
        } else {
            if ticks % 40 == 0 || meter.is_none() {
                meter = endpoint(microphone).ok();
            }
            let peak = meter
                .as_ref()
                .and_then(|m| unsafe { m.GetPeakValue().ok() })
                .ok_or("Источник звука недоступен. Проверь устройство по умолчанию в Windows.")?;
            rhythm(&mut history, peak)
        };
        ticks = ticks.wrapping_add(1);
        let Ok(_guard) = BUS.try_lock() else { continue };
        if !l.wired && {
            let status = l.status()?;
            status[0] != 0 || status[5] != 1
        } {
            misses += 1;
            if misses >= 15 {
                return Err("Приёмник занят. Трансляция остановлена.");
            }
            continue;
        }
        misses = 0;
        if crate::session::lighting_epoch() == epoch {
            request(&l.file, &frame, false).ok_or(ERR)?;
            #[cfg(test)]
            {
                let level = if mode == 21 {
                    (frame[1] as u16 + frame[2] as u16 + frame[3] as u16).div_ceil(3) as u8
                } else {
                    history[0]
                };
                stats = (stats.0 + 1, stats.1.min(level), stats.2.max(level));
                if stats.0 % 20 == 0 {
                    println!("sent {} range {}..{}", stats.0, stats.1, stats.2);
                }
            }
        }
    }
    #[cfg(test)]
    println!("sent {} range {}..{}", stats.0, stats.1, stats.2);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn level_order_and_limits() {
        let mut levels = [0; 22];
        for _ in 0..22 {
            rhythm(&mut levels, 1.);
        }
        let p = rhythm(&mut levels, 0.);
        assert_eq!(&p[..2], &[13, 0x60]);
        assert_eq!(&p[2..12], &[0x66; 10]);
        assert_eq!(&p[12..], &[0; 52]);
    }
}
