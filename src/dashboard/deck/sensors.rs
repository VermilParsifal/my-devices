use std::ffi::c_void;
use windows_sys::Win32::System::LibraryLoader::*;
type Device = *mut c_void;
#[repr(C)]
#[derive(Default)]
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}
type Basic = unsafe extern "C" fn() -> i32;
type Handle = unsafe extern "C" fn(u32, *mut Device) -> i32;
type Read = unsafe extern "C" fn(Device, u32, *mut u32) -> i32;
type ReadMem = unsafe extern "C" fn(Device, *mut Memory) -> i32;
type ReadUsage = unsafe extern "C" fn(Device, *mut [u32; 2]) -> i32;
pub struct Gpu {
    lib: *mut c_void,
    device: Device,
    shutdown: Basic,
    clock: Read,
    temp: Read,
    memory: ReadMem,
    usage: ReadUsage,
}
impl Gpu {
    pub fn new() -> Option<Self> {
        // Only bind the NVIDIA driver from System32.
        unsafe {
            let lib = LoadLibraryExW(
                windows_sys::core::w!("nvml.dll"),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            if lib.is_null() {
                return None;
            }
            macro_rules! symbol {
                ($n:literal,$t:ty) => {
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, $t>(GetProcAddress(
                        lib,
                        concat!($n, "\0").as_ptr(),
                    )?)
                };
            }
            let gpu = (|| {
                let init = symbol!("nvmlInit_v2", Basic);
                let open = symbol!("nvmlDeviceGetHandleByIndex_v2", Handle);
                let shutdown = symbol!("nvmlShutdown", Basic);
                let clock = symbol!("nvmlDeviceGetClockInfo", Read);
                let temp = symbol!("nvmlDeviceGetTemperature", Read);
                let memory = symbol!("nvmlDeviceGetMemoryInfo", ReadMem);
                let usage = symbol!("nvmlDeviceGetUtilizationRates", ReadUsage);
                if init() != 0 {
                    return None;
                }
                let mut device = std::ptr::null_mut();
                if open(0, &mut device) != 0 {
                    shutdown();
                    return None;
                }
                Some(Self {
                    lib,
                    device,
                    shutdown,
                    clock,
                    temp,
                    memory,
                    usage,
                })
            })();
            if gpu.is_none() {
                windows_sys::Win32::Foundation::FreeLibrary(lib);
            }
            gpu
        }
    }
    pub fn value(&self, a: &str) -> Option<String> {
        let mut v = 0;
        unsafe {
            match a {
                "Gpu_Core_Utility" => {
                    let mut u = [0; 2];
                    ((self.usage)(self.device, &mut u) == 0).then(|| format!("{}%", u[0]))
                }
                "Gpu_Temperature" => {
                    ((self.temp)(self.device, 0, &mut v) == 0).then(|| format!("{v}°"))
                }
                "Gpu_Core_Clock" | "Gpu_Memory_Clock" => ((self.clock)(
                    self.device,
                    if a == "Gpu_Core_Clock" { 0 } else { 2 },
                    &mut v,
                ) == 0)
                    .then(|| v.to_string()),
                "Gpu_Memory_Utility" => {
                    let mut m = Memory::default();
                    ((self.memory)(self.device, &mut m) == 0 && m.total > 0)
                        .then(|| format!("{:.0}%", m.used as f64 * 100. / m.total as f64))
                }
                _ => None,
            }
        }
    }
}
impl Drop for Gpu {
    fn drop(&mut self) {
        unsafe {
            (self.shutdown)();
            windows_sys::Win32::Foundation::FreeLibrary(self.lib);
        }
    }
}

pub fn disk(s: &str, interval: u32) -> String {
    let drives = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
    let options: Vec<_> = ('A'..='Z')
        .filter(|&c| drives & (1 << (c as u8 - b'A')) != 0)
        .filter(|c| {
            let path: Vec<_> = format!("{c}:\\").encode_utf16().chain([0]).collect();
            unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(path.as_ptr()) == 3 }
        })
        .collect();
    let letter = if s == "*" {
        options
            .get(now_seconds() as usize / interval.max(1) as usize % options.len().max(1))
            .copied()
    } else {
        Some(s.chars().next().unwrap_or('C').to_ascii_uppercase())
    };
    let Some(c) = letter.filter(|v| options.contains(v)) else {
        return "—".into();
    };
    let path: Vec<_> = format!("{c}:\\").encode_utf16().chain([0]).collect();
    let (mut total, mut free) = (0, 0);
    if unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            path.as_ptr(),
            std::ptr::null_mut(),
            &mut total,
            &mut free,
        )
    } == 0
        || total == 0
    {
        return "—".into();
    }
    format!(
        "{c} {:.0}%",
        total.saturating_sub(free) as f64 * 100. / total as f64
    )
}
fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// HWiNFO shared memory v2, read-only. Copy only bounded sections of the mapping.
#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenFileMappingW(access: u32, inherit: i32, name: *const u16) -> *mut c_void;
    fn MapViewOfFile(h: *mut c_void, access: u32, hi: u32, lo: u32, size: usize) -> *const u8;
    fn UnmapViewOfFile(p: *const u8) -> i32;
}
fn mapping(h: *mut c_void, n: usize) -> Option<Vec<u8>> {
    unsafe {
        let p = MapViewOfFile(h, 4, 0, 0, n);
        if p.is_null() {
            return None;
        }
        let mut data = vec![0; n];
        std::ptr::copy_nonoverlapping(p, data.as_mut_ptr(), n);
        UnmapViewOfFile(p);
        Some(data)
    }
}
fn layout(b: &[u8]) -> Option<(usize, usize, usize)> {
    let word = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as usize;
    if b.len() < 44 || &b[..4] != b"SiWH" {
        return None;
    }
    let (offset, size, count) = (word(32), word(36), word(40));
    if offset < 44 || offset > 8_388_608 || !(316..=4096).contains(&size) || count > 8192 {
        return None;
    }
    Some((offset, size, count))
}
fn cpu_data() -> Option<Vec<u8>> {
    unsafe {
        let h = OpenFileMappingW(4, 0, windows_sys::core::w!("Global\\HWiNFO_SENS_SM2"));
        if h.is_null() {
            return None;
        }
        let result = mapping(h, 44)
            .and_then(|b| layout(&b))
            .and_then(|(o, s, n)| mapping(h, o + s * n));
        windows_sys::Win32::Foundation::CloseHandle(h);
        result
    }
}
pub fn cpu() -> [Option<f64>; 2] {
    cpu_data().and_then(|b| parse(&b)).unwrap_or_default()
}
fn parse(b: &[u8]) -> Option<[Option<f64>; 2]> {
    let (o, s, n) = layout(b)?;
    let time = u64::from_le_bytes(b[12..20].try_into().ok()?);
    if now_seconds().abs_diff(time) > 30 {
        return None;
    }
    let mut out = [None; 2];
    for row in b.get(o..o + s * n)?.chunks_exact(s) {
        let label = String::from_utf8_lossy(&row[12..140]);
        let name = label.split('\0').next()?;
        let v = f64::from_le_bytes(row[284..292].try_into().ok()?);
        if !v.is_finite() {
            continue;
        }
        match (row[0], name) {
            (1, "CPU (Tctl/Tdie)" | "CPU Package" | "CPU Die (average)") => {
                if out[0].is_none() || name == "CPU (Tctl/Tdie)" {
                    out[0] = Some(v)
                }
            }
            (5, n) if n.starts_with("CPU Package Power") => out[1] = Some(v),
            _ => {}
        }
    }
    Some(out)
}

#[test]
fn hwinfo_bounds_and_labels() {
    let mut bytes = vec![0; 44 + 2 * 316];
    bytes[..4].copy_from_slice(b"SiWH");
    bytes[12..20].copy_from_slice(&now_seconds().to_le_bytes());
    for (i, n) in [(32, 44u32), (36, 316), (40, 2)] {
        bytes[i..i + 4].copy_from_slice(&n.to_le_bytes());
    }
    for (i, kind, label, value) in [
        (44, 1, "CPU (Tctl/Tdie)", 54.5f64),
        (360, 5, "CPU Package Power", 62.),
    ] {
        bytes[i] = kind;
        bytes[i + 12..i + 12 + label.len()].copy_from_slice(label.as_bytes());
        bytes[i + 284..i + 292].copy_from_slice(&value.to_le_bytes());
    }
    assert_eq!(parse(&bytes), Some([Some(54.5), Some(62.)]));
    assert!(parse(&bytes[..88]).is_none());
    bytes[39] = 255;
    assert!(parse(&bytes).is_none());
}
