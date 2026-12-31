use super::*;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::SYSTEMTIME;
pub fn now() -> SYSTEMTIME {
    unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    }
}
use windows_sys::Win32::System::{Performance::*, SystemInformation::*};
const PDH_FMT_NOCAP100: u32 = 0x8000; // pdh.h
const COUNTERS: [(&str, &str); 7] = [
    ("cpu", r"\Processor(_Total)\% Processor Time"),
    (
        "Cpu_Clock",
        r"\Processor Information(_Total)\Processor Frequency",
    ),
    ("NetWork", r"\Network Interface(*)\Bytes Total/sec"),
    (
        "Gpu_Core_Utility",
        r"\GPU Engine(*engtype_3D)\Utilization Percentage",
    ),
    ("rx", r"\Network Interface(*)\Bytes Received/sec"),
    ("tx", r"\Network Interface(*)\Bytes Sent/sec"),
    (
        "Cpu_Clock",
        r"\Processor Information(_Total)\% Processor Performance",
    ),
];
pub fn dynamic(a: &str) -> bool {
    matches!(
        a,
        "temperature"
            | "Cpu_Package_Power"
            | "PhysicalDisk"
            | "Gpu_Temperature"
            | "Gpu_Core_Clock"
            | "Gpu_Memory_Clock"
            | "Gpu_Memory_Utility"
            | "clock_h"
            | "clock_m"
            | "uptime"
            | "date"
            | "free_ram"
            | "time"
            | "memory"
            | "mic"
    ) || COUNTERS.iter().any(|v| v.0 == a)
}
#[derive(Default)]
pub struct Stats {
    gpu: Option<sensors::Gpu>,
    cpu: Option<[Option<f64>; 2]>,
    feed: Option<argus::Feed>,
    query: isize,
    counters: [isize; COUNTERS.len()],
}
impl Drop for Stats {
    fn drop(&mut self) {
        if self.query != 0 {
            unsafe {
                PdhCloseQuery(self.query);
            }
        }
    }
}
impl Stats {
    pub fn new(keys: &[Key; 18]) -> Self {
        let mut s = Self::default();
        if keys.iter().any(|k| k.action.starts_with("Gpu_")) {
            s.gpu = sensors::Gpu::new()
        }
        if keys
            .iter()
            .any(|k| matches!(k.action.as_str(), "temperature" | "Cpu_Package_Power"))
        {
            s.feed = Some(argus::Feed::new());
            s.cpu = Some(Default::default())
        }
        for (i, (name, path)) in COUNTERS.into_iter().enumerate() {
            if !(i == 3 && s.gpu.is_some()) && keys.iter().any(|k| k.action == name) {
                let w: Vec<_> = path.encode_utf16().chain([0]).collect();
                unsafe {
                    if s.query == 0 && PdhOpenQueryW(null(), 0, &mut s.query) != 0 {
                        break;
                    }
                    PdhAddEnglishCounterW(s.query, w.as_ptr(), 0, &mut s.counters[i]);
                }
            }
        }
        s
    }
    pub fn sample(&mut self) {
        if let Some(feed) = &self.feed {
            self.cpu = Some(feed.read());
        }
        if self.query != 0 {
            unsafe {
                PdhCollectQueryData(self.query);
            }
        }
    }
    fn read(&self, i: usize) -> Option<f64> {
        let h = self.counters[i];
        if h == 0 {
            return None;
        }
        unsafe {
            if i < 2 || i == 6 {
                let mut value = std::mem::zeroed();
                if PdhGetFormattedCounterValue(
                    h,
                    PDH_FMT_DOUBLE | if i == 6 { PDH_FMT_NOCAP100 } else { 0 },
                    null_mut(),
                    &mut value,
                ) != 0
                    || value.CStatus > 1
                {
                    return None;
                }
                return Some(value.Anonymous.doubleValue);
            }
            let (mut bytes, mut count) = (0, 0);
            if PdhGetFormattedCounterArrayW(h, PDH_FMT_DOUBLE, &mut bytes, &mut count, null_mut())
                != PDH_MORE_DATA
                || bytes > 8388608
            {
                return None;
            }
            let mut buf = vec![0u64; (bytes as usize).div_ceil(8)];
            let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            if PdhGetFormattedCounterArrayW(h, PDH_FMT_DOUBLE, &mut bytes, &mut count, items) != 0 {
                return None;
            }
            let mut values = std::slice::from_raw_parts(items, count as usize)
                .iter()
                .filter(|v| v.FmtValue.CStatus <= 1)
                .map(|v| v.FmtValue.Anonymous.doubleValue)
                .peekable();
            values.peek()?;
            Some(values.sum())
        }
    }
    fn clock_mhz(&self) -> Option<f64> {
        // Processor Frequency alone stays at nominal speed on Ryzen.
        // The performance ratio includes boost and may exceed 100%.
        scaled_mhz(self.read(1)?, self.read(6)?)
    }
    pub fn value(&self, a: &str, mic: &microphone::Client, t: &SYSTEMTIME) -> String {
        if a.starts_with("Gpu_")
            && let Some(v) = self.gpu.as_ref().and_then(|gpu| gpu.value(a))
        {
            return v;
        }
        let value = match a {
            "temperature" => self.cpu.and_then(|v| v[0]).map(|v| format!("{v:.0}°")),
            "Cpu_Package_Power" => self.cpu.and_then(|v| v[1]).map(|v| format!("{v:.0} W")),
            "Gpu_Temperature" | "Gpu_Core_Clock" | "Gpu_Memory_Clock" | "Gpu_Memory_Utility" => {
                None
            }
            "time" => Some(format!("{:02}:{:02}", t.wHour, t.wMinute)),
            "clock_h" => Some(format!("{:02}", t.wHour)),
            "clock_m" => Some(format!("{:02}", t.wMinute)),
            "date" => Some(format!("{:02}.{:02}", t.wDay, t.wMonth)),
            "uptime" => {
                let minutes = unsafe { GetTickCount64() } / 60000;
                Some(format!("{}:{:02}", minutes / 60, minutes % 60))
            }
            "rx" => self.read(4).map(|n| format!("{:.1}", n / 1e6)),
            "tx" => self.read(5).map(|n| format!("{:.1}", n / 1e6)),
            "memory" | "free_ram" => unsafe {
                let mut m: MEMORYSTATUSEX = std::mem::zeroed();
                m.dwLength = std::mem::size_of_val(&m) as _;
                (GlobalMemoryStatusEx(&mut m) != 0).then(|| {
                    if a == "free_ram" {
                        format!("{:.1}", m.ullAvailPhys as f64 / 1073741824.)
                    } else {
                        format!("{}%", m.dwMemoryLoad)
                    }
                })
            },
            "cpu" => self.read(0).map(|n| format!("{n:.0}%")),
            "Cpu_Clock" => self.clock_mhz().map(|n| format!("{:.3}", n / 1000.)),
            "NetWork" => self.read(2).map(|n| format!("{:.1}", n / 1e6)),
            "Gpu_Core_Utility" => self.read(3).map(|n| format!("{:.0}%", n.min(100.))),
            "mic" => match mic.status() {
                microphone::Status::Active(v) => Some(if v.muted { "ВЫКЛ" } else { "ВКЛ" }.into()),
                _ => None,
            },
            _ => return String::new(),
        };
        value.unwrap_or_else(|| "—".into())
    }
}

fn scaled_mhz(nominal: f64, performance: f64) -> Option<f64> {
    let mhz = nominal * performance / 100.;
    (mhz.is_finite() && mhz > 0.).then_some(mhz)
}

#[test]
fn clock_includes_boost_and_idle() {
    assert_eq!(scaled_mhz(3800., 130.), Some(4940.));
    assert_eq!(scaled_mhz(3800., 75.), Some(2850.));
    assert_eq!(scaled_mhz(3800., 0.), None);
    assert_eq!(scaled_mhz(3800., f64::NAN), None);
}
