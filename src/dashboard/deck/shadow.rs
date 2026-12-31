use super::*;
pub const IDS: &[&str] = &[
    "settings",
    "record",
    "save",
    "replay",
    "screenshot",
    "fps",
    "nvmic",
    "ptt",
    "gamefilter",
    "gamefilteredit",
    "gamefilternext",
    "broadcast",
    "pausebroadcast",
    "camera",
    "overlay",
    "overlay1",
    "overlay2",
    "overlay3",
    "fbcomments",
];
pub fn config() -> serde_json::Value {
    let Some(base) = std::env::var_os("LOCALAPPDATA") else {
        return Default::default();
    };
    let path = PathBuf::from(base).join("NVIDIA Corporation/NVIDIA Overlay/ShareSettings.json");
    let mut cfg = fs::read(path)
        .ok()
        .and_then(|v| serde_json::from_slice::<serde_json::Value>(&v).ok())
        .and_then(|v| v.pointer("/settings/shortcuts").cloned())
        .unwrap_or_default();
    if !cfg.is_object() {
        cfg = serde_json::json!({});
    }
    // Older GeForce Experience writes shortcuts as a count and VK DWORDs.
    // A present but empty shortcuts array explicitly disables the binding.
    for &a in IDS {
        let (name, prefix) = names(a).unwrap();
        if cfg.get(name).is_some() {
            continue;
        }
        if let Some(v) = legacy(prefix) {
            cfg[name] = serde_json::json!(v);
        }
    }
    cfg
}
fn legacy(prefix: &str) -> Option<Vec<u32>> {
    use windows_sys::Win32::System::Registry::*;
    let read = |suffix: &str| {
        let path =
            windows_sys::core::w!("Software\\NVIDIA Corporation\\Global\\ShadowPlay\\NVSPCAPS");
        let name: Vec<_> = format!("{prefix}{suffix}")
            .encode_utf16()
            .chain([0])
            .collect();
        let mut n = 0u32;
        let mut size = 4;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                path,
                name.as_ptr(),
                RRF_RT_REG_BINARY | RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut n as *mut u32).cast(),
                &mut size,
            )
        };
        (status == 0 && size == 4).then_some(n)
    };
    let count = read("Count").filter(|n| (1..=6).contains(n))?;
    (0..count).map(|i| read(&i.to_string())).collect()
}

pub fn keys(k: &Key, c: &serde_json::Value) -> Result<Vec<u16>, String> {
    if !k.value.trim().is_empty() {
        let mut seq = actions::sequence(&k.value)?;
        if seq.len() != 1 {
            return Err("Укажи одно сочетание".into());
        }
        return Ok(seq.remove(0));
    }
    let (name, _) = names(&k.action).ok_or("Нет такого действия")?;
    let keys = c
        .get(name)
        .and_then(|v| v.as_array())
        .filter(|a| (1..=6).contains(&a.len()))
        .and_then(|a| {
            a.iter()
                .map(|v| {
                    v.as_u64()
                        .filter(|i| (8..255).contains(i))
                        .map(|i| i as u16)
                })
                .collect::<Option<Vec<_>>>()
        });
    keys.ok_or_else(|| "В NVIDIA App нет привязки. Укажи сочетание вручную".into())
}
pub fn label(keys: &[u16]) -> String {
    keys.iter()
        .map(|&k| match k {
            16 => "Shift".into(),
            17 => "Ctrl".into(),
            18 => "Alt".into(),
            91 => "Win".into(),
            112..=135 => format!("F{}", k - 111),
            48..=57 | 65..=90 => (k as u8 as char).to_string(),
            _ => format!("VK{k}"),
        })
        .collect::<Vec<_>>()
        .join("+")
}
fn names(a: &str) -> Option<(&'static str, &'static str)> {
    Some(match a {
        "settings" => ("OpenIGO", "GFEOverlayHKeyV2"),
        "record" => ("RecordToggle", "ManualHKey"),
        "save" => ("DVRSave", "DVRHKey"),
        "replay" => ("DVRToggle", "IRToggleHKey"),
        "screenshot" => ("Screenshot", "ScreenshotHKey"),
        "fps" => ("PMOCOverlay", "PMOCOverlayHKey"),
        "nvmic" => ("MicToggle", "MicToggleHKey"),
        "ptt" => ("PTT", "MicPTTHKey"),
        "gamefilter" => ("FreestyleToggle", "FSToggleHKey"),
        "gamefilteredit" => ("OpenFreestyle", "FSUIHKeyV1"),
        "gamefilternext" => ("FreestylePresentCycle", "FSPresetHKey"),
        "broadcast" => ("BroadcastToggle", "GameCastHKey"),
        "pausebroadcast" => ("BroadcastPause", "PauseResumeHKey"),
        "camera" => ("CameraToggle", "CameraHKey"),
        "overlay" => ("CustomOverlayToggle", "CustomOverlayHKey"),
        "overlay1" => ("CustomOverlay1", "CustomOverlayAHKey"),
        "overlay2" => ("CustomOverlay2", "CustomOverlayBHKey"),
        "overlay3" => ("CustomOverlay3", "CustomOverlayCHKey"),
        "fbcomments" => ("FBChatToggle", "FBChatToggleHKey"),
        _ => return None,
    })
}
