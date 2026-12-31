//! Argus Task Manager v0.10.1, local read-only Automation v3 overview.
//! No access to Argus.Privileged, no startup or configuration changes.
use super::*;
use std::{
    io::{Read, Write},
    os::windows::fs::OpenOptionsExt,
    sync::{Mutex, OnceLock, mpsc},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree},
    Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser},
    System::{
        RemoteDesktop::ProcessIdToSessionId,
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

#[link(name = "advapi32")]
unsafe extern "system" {
    fn ConvertSidToStringSidW(sid: *mut std::ffi::c_void, result: *mut *mut u16) -> i32;
}

fn pipe_name() -> Option<String> {
    unsafe {
        let mut session = 0;
        let mut token = std::ptr::null_mut();
        if ProcessIdToSessionId(std::process::id(), &mut session) == 0
            || OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0
        {
            return None;
        }
        let mut buf = [0usize; 128];
        let mut size = 0;
        let ok = GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr().cast(),
            std::mem::size_of_val(&buf) as u32,
            &mut size,
        );
        CloseHandle(token);
        if ok == 0 {
            return None;
        }
        let mut text = std::ptr::null_mut();
        if ConvertSidToStringSidW((*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut text) == 0 {
            return None;
        }
        let mut n = 0;
        while *text.add(n) != 0 {
            n += 1
        }
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, n));
        LocalFree(text.cast());
        Some(format!(
            r"\\.\pipe\Argus.Automation.dev.argus.taskmanager.{session}.{sid}"
        ))
    }
}
type Values = [Option<f64>; 2];
fn decode(bytes: &[u8]) -> Option<Values> {
    let reply: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let answer = reply.get("answer")?;
    if !(0.0..=32.0).contains(&answer.get("sampleAgeSeconds")?.as_f64()?) {
        return None;
    }
    let cpu = answer.get("cpu")?;
    let get = |key: &str| cpu.get(key)?.as_f64();
    Some([
        get("packageCelsius").filter(|n| (-40.0..=150.0).contains(n)),
        get("packageWatts").filter(|n| (0.0..=2000.0).contains(n)),
    ])
}

fn query(name: &str) -> Option<Values> {
    // The pipe ACL permits read/write DATA, not GENERIC_WRITE.
    let mut pipe = fs::OpenOptions::new()
        .access_mode(0x100083)
        .security_qos_flags(0x10000)
        .open(name)
        .ok()?;
    let q = br#"{"protocol":3,"query":{"kind":"overview"}}"#;
    let mut frame = (q.len() as u32).to_le_bytes().to_vec();
    frame.extend(q);
    pipe.write_all(&frame).ok()?;
    let mut size = [0; 4];
    pipe.read_exact(&mut size).ok()?;
    let n = u32::from_le_bytes(size) as usize;
    if !(2..=1048576).contains(&n) {
        return None;
    }
    let mut bytes = vec![0; n];
    pipe.read_exact(&mut bytes).ok()?;
    decode(&bytes)
}

// Coalesce requests, even during rapid page changes. A delayed pipe reply
// cannot stall key dispatch or cause a new thread to be created each tick.
struct Reader {
    tx: mpsc::SyncSender<()>,
    last: Arc<Mutex<Option<(Instant, Values)>>>,
}
pub struct Feed(&'static Reader);
impl Feed {
    pub fn new() -> Self {
        static READER: OnceLock<Reader> = OnceLock::new();
        Self(READER.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel(1);
            let last = Arc::new(Mutex::new(None));
            let shared = last.clone();
            std::thread::spawn(move || {
                let path = pipe_name();
                while rx.recv().is_ok() {
                    let start = Instant::now();
                    let mut values = path.as_deref().and_then(query).unwrap_or_default();
                    if values.contains(&None) {
                        let fallback = sensors::cpu();
                        for i in 0..2 {
                            values[i] = values[i].or(fallback[i]);
                        }
                    }
                    *shared.lock().unwrap() = Some((start, values));
                }
            });
            Reader { tx, last }
        }))
    }
    pub fn read(&self) -> Values {
        let _ = self.0.tx.try_send(());
        self.0
            .last
            .lock()
            .unwrap()
            .filter(|(t, _)| t.elapsed() < Duration::from_secs(3))
            .map(|(_, v)| v)
            .unwrap_or_default()
    }
}
#[test]
fn overview_requires_fresh_package_data() {
    let mut v = serde_json::json!({"answer":{"sampleAgeSeconds":0.4,"cpu":{"packageCelsius":52.0,"packageWatts":42.5}}});
    assert_eq!(
        decode(&serde_json::to_vec(&v).unwrap()),
        Some([Some(52.), Some(42.5)])
    );
    v["answer"]["sampleAgeSeconds"] = 33.into();
    assert_eq!(decode(&serde_json::to_vec(&v).unwrap()), None);
    assert_eq!(decode(br#"{"refused":{"reason":"protocol"}}"#), None);
}
