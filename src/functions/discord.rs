use std::{collections::HashMap, os::windows::ffi::OsStrExt, path::Path, ptr::null};
use windows::{
    Win32::{Media::Audio::*, System::Com::*},
    core::{Interface, Result},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Cryptography::*, WinTrust::*},
    System::Threading::*,
};

fn candidate(path: &Path) -> bool {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    [
        "discord",
        "discordptb",
        "discordcanary",
        "discorddevelopment",
    ]
    .iter()
    .any(|brand| {
        name == format!("{brand}.exe")
            || (name.starts_with(&format!("{brand} helper")) && name.ends_with(".exe"))
    })
}
// Inspect the exact signer selected by Windows for the verified PE signature.
fn publisher(path: &Path) -> bool {
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        let mut file: WINTRUST_FILE_INFO = std::mem::zeroed();
        file.cbStruct = size_of::<WINTRUST_FILE_INFO>() as u32;
        file.pcwszFilePath = path.as_ptr();
        let mut data: WINTRUST_DATA = std::mem::zeroed();
        data.cbStruct = size_of::<WINTRUST_DATA>() as u32;
        data.dwUIChoice = WTD_UI_NONE;
        data.dwUnionChoice = WTD_CHOICE_FILE;
        data.Anonymous.pFile = &mut file;
        data.dwStateAction = WTD_STATEACTION_VERIFY;
        data.dwProvFlags = WTD_CACHE_ONLY_URL_RETRIEVAL;
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let ok = WinVerifyTrust(INVALID_HANDLE_VALUE, &mut action, (&raw mut data).cast()) == 0;
        let valid = ok
            && (|| {
                let state = WTHelperProvDataFromStateData(data.hWVTStateData);
                if state.is_null() {
                    return false;
                }
                let signer = WTHelperGetProvSignerFromChain(state, 0, 0, 0);
                if signer.is_null() {
                    return false;
                }
                let cert = WTHelperGetProvCertFromChain(signer, 0);
                if cert.is_null() {
                    return false;
                }
                let mut buf = [0u16; 128];
                let len = CertGetNameStringW(
                    (*cert).pCert,
                    CERT_NAME_ATTR_TYPE,
                    0,
                    szOID_ORGANIZATION_NAME.cast(),
                    buf.as_mut_ptr(),
                    128,
                );
                len > 1 && String::from_utf16_lossy(&buf[..len as usize - 1]) == "Discord Inc."
            })();
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(INVALID_HANDLE_VALUE, &mut action, (&raw mut data).cast());
        valid
    }
}
struct Process(HANDLE);
impl Process {
    fn alive(&self) -> bool {
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_TIMEOUT }
    }
    fn verify(pid: u32) -> Option<Self> {
        unsafe {
            let h = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            );
            if h.is_null() {
                return None;
            }
            let process = Self(h);
            let mut name = vec![0u16; 32768];
            let mut len = name.len() as u32;
            if QueryFullProcessImageNameW(h, 0, name.as_mut_ptr(), &mut len) == 0 {
                return None;
            }
            let name = String::from_utf16(&name[..len as usize]).ok()?;
            let path = Path::new(&name);
            (candidate(path) && publisher(path) && process.alive()).then_some(process)
        }
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}
#[derive(Default)]
pub struct Mixer {
    verified: HashMap<u32, Process>,
}
fn next(level: f32, delta: i32) -> f32 {
    (level + delta as f32 * 0.05).clamp(0., 1.)
}
impl Mixer {
    // Session and endpoint objects never survive a command. Only live process
    // handles are reused so a new process cannot inherit a cached PID verdict.
    fn sessions(&mut self) -> Result<Vec<ISimpleAudioVolume>> {
        self.verified.retain(|_, p| p.alive());
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let list = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            let mut active = vec![];
            let mut idle = vec![];
            for i in 0..list.GetCount()? {
                let Ok(manager) = list
                    .Item(i)
                    .and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None))
                else {
                    continue;
                };
                let Ok(sessions) = manager.GetSessionEnumerator() else {
                    continue;
                };
                for j in 0..sessions.GetCount()? {
                    let Ok(s) = sessions.GetSession(j) else {
                        continue;
                    };
                    let Ok(state) = s.GetState() else { continue };
                    if state == AudioSessionStateExpired {
                        continue;
                    }
                    let Ok(c) = s.cast::<IAudioSessionControl2>() else {
                        continue;
                    };
                    let mut pid = 0;
                    // AUDCLNT_S_NO_SINGLE_PROCESS also returns a PID. Skip shared sessions.
                    if (Interface::vtable(&c).GetProcessId)(Interface::as_raw(&c), &mut pid).0 != 0
                        || pid == 0
                    {
                        continue;
                    }
                    if let std::collections::hash_map::Entry::Vacant(e) = self.verified.entry(pid) {
                        let Some(p) = Process::verify(pid) else {
                            continue;
                        };
                        e.insert(p);
                    }
                    if !self.verified[&pid].alive() {
                        continue;
                    }
                    let volume = s.cast::<ISimpleAudioVolume>()?;
                    #[cfg(test)]
                    println!(
                        "Discord pid={pid} output={i} active={} level={:.0}%",
                        state == AudioSessionStateActive,
                        volume.GetMasterVolume()? * 100.
                    );
                    if state == AudioSessionStateActive {
                        active.push(volume)
                    } else {
                        idle.push(volume)
                    }
                }
            }
            Ok(if active.is_empty() { idle } else { active })
        }
    }
    fn adjust(&mut self, steps: i32) -> Result<Option<u32>> {
        let mut result = None;
        // Read all levels first. Linked sessions can share the same volume.
        let levels = self
            .sessions()?
            .into_iter()
            .map(|v| {
                let level = unsafe { v.GetMasterVolume()? };
                Ok((v, level))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut written = false;
        for (v, level) in levels {
            unsafe {
                let target = next(level, steps);
                if steps != 0 && (target - level).abs() > 0.00001 {
                    if let Err(e) = v.SetMasterVolume(target, null()) {
                        if written {
                            return Ok(result);
                        }
                        return Err(e);
                    }
                    written = true;
                }
                result = Some((target * 100.).round() as u32);
            }
        }
        Ok(result)
    }
    pub fn turn(&mut self, steps: i32) -> String {
        unsafe {
            let init = CoInitializeEx(None, COINIT_MULTITHREADED);
            if init.is_err() {
                return "Discord · ошибка COM".into();
            }
            let mut result = self.adjust(steps);
            if result.is_err() {
                self.verified.clear();
                result = self.adjust(steps);
            }
            CoUninitialize();
            match result {
                Ok(Some(n)) => format!("Discord · {n}%"),
                Ok(None) => "Discord · нет аудиосессии".into(),
                Err(_) => "Discord · ошибка микшера".into(),
            }
        }
    }
}
#[test]
fn variants_and_limits() {
    assert!(candidate(Path::new(
        r"C:\Discord\phoenix-2.0.1\Discord.exe"
    )));
    assert!(candidate(Path::new(
        r"C:\DiscordCanary\app-1\DiscordCanary.exe"
    )));
    assert!(!candidate(Path::new("MyDiscord.exe")));
    assert_eq!(next(0.98, 1), 1.);
    assert_eq!(next(0.02, -1), 0.);
}
#[test]
#[ignore = "local audio diagnostics"]
fn inspect_discord() {
    let mut mixer = Mixer::default();
    println!("{} {:?}", mixer.turn(0), mixer.verified.keys());
    if let Ok(pid) = std::env::var("CHECK_DISCORD_PID") {
        println!("signed {}", Process::verify(pid.parse().unwrap()).is_some());
    }
}
