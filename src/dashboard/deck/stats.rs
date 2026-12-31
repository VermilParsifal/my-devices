use super::*;
use std::ptr::{null, null_mut};
use windows_sys::Win32::System::{Performance::*, SystemInformation::*};
const COUNTERS: [(&str, &str); 4] = [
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
];
pub fn dynamic(a: &str) -> bool {
    matches!(a, "time" | "memory" | "mic") || COUNTERS.iter().any(|v| v.0 == a)
}
#[derive(Default)]
pub struct Stats {
    query: isize,
    counters: [isize; 4],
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
        for (i, (name, path)) in COUNTERS.into_iter().enumerate() {
            if keys.iter().any(|k| k.action == name) {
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
    pub fn sample(&self) {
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
            if i < 2 {
                let mut value = std::mem::zeroed();
                if PdhGetFormattedCounterValue(h, PDH_FMT_DOUBLE, null_mut(), &mut value) != 0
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
    pub fn value(&self, a: &str, mic: &microphone::Client) -> String {
        let value = match a {
            "time" => unsafe {
                let mut t = std::mem::zeroed();
                GetLocalTime(&mut t);
                Some(format!("{:02}:{:02}", t.wHour, t.wMinute))
            },
            "memory" => unsafe {
                let mut m: MEMORYSTATUSEX = std::mem::zeroed();
                m.dwLength = std::mem::size_of_val(&m) as _;
                (GlobalMemoryStatusEx(&mut m) != 0).then(|| format!("{}%", m.dwMemoryLoad))
            },
            "cpu" => self.read(0).map(|n| format!("{n:.0}%")),
            "Cpu_Clock" => self.read(1).map(|n| format!("{:.2}", n / 1000.)),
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
