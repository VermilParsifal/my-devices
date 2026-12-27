use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::*};

pub fn name(pid: u32) -> String {
    if pid == 0 {
        return "Системный сеанс".into();
    }
    if pid == std::process::id() {
        return "my-devices".into();
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if !handle.is_null() {
            let mut buf = [0u16; 1024];
            let mut n = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut n);
            CloseHandle(handle);
            if ok != 0 {
                let path = String::from_utf16_lossy(&buf[..n as usize]);
                if let Some(stem) = std::path::Path::new(&path).file_stem() {
                    return stem.to_string_lossy().into_owned();
                }
            }
        }
    }
    format!("Процесс {pid}")
}
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Entry {
    pid: u32,
    output: u32,
}
unsafe extern "C" {
    fn kiyo_clients(out: *mut Entry, capacity: usize) -> i32;
}
pub fn cameras() -> Option<Vec<(u32, String)>> {
    let mut entries = [Entry::default(); 128];
    let count = unsafe { kiyo_clients(entries.as_mut_ptr(), entries.len()) };
    let mut apps: Vec<_> = entries
        .get(..usize::try_from(count).ok()?)?
        .iter()
        .map(|e| (e.output, name(e.pid)))
        .collect();
    apps.sort();
    apps.dedup();
    Some(apps)
}

#[test]
#[ignore = "Reads active session names without starting capture"]
fn live_clients() {
    unsafe extern "C" {
        fn kiyo_watch(start: i32);
    }
    unsafe {
        kiyo_watch(1);
    }
    std::thread::sleep(std::time::Duration::from_millis(1200));
    let active = cameras();
    unsafe {
        kiyo_watch(0);
    }
    println!("{active:?}");
    assert!(active.is_some());
}
