use windows::{
    Win32::{
        Devices::FunctionDiscovery::{PKEY_Device_ContainerId, PKEY_Device_FriendlyName},
        Media::Audio::*,
        System::Com::{StructuredStorage::*, *},
    },
    core::{GUID, HRESULT, IUnknown_Vtbl, Interface, PCWSTR, Result},
};

// Windows' IPolicyConfig is not part of the stable Core Audio API.
// Ask for this exact interface and only change an explicitly selected active output.
#[repr(C)]
struct PolicyVtbl {
    base: IUnknown_Vtbl,
    before_default: [usize; 10],
    set_default: unsafe extern "system" fn(*mut std::ffi::c_void, PCWSTR, ERole) -> HRESULT,
}
#[repr(transparent)]
#[derive(Clone)]
struct Policy(windows::core::IUnknown);
unsafe impl Interface for Policy {
    type Vtable = PolicyVtbl;
    const IID: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
}
const POLICY: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
fn with_audio<T>(f: impl FnOnce(IMMDeviceEnumerator) -> Result<T>) -> Result<T> {
    unsafe {
        let init = CoInitializeEx(None, COINIT_MULTITHREADED);
        if init.is_err() && init != windows::Win32::Foundation::RPC_E_CHANGED_MODE {
            init.ok()?;
        }
        let result = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).and_then(f);
        if init.is_ok() {
            CoUninitialize();
        }
        result
    }
}
fn owned(ptr: windows::core::PWSTR) -> String {
    unsafe {
        let text = ptr.to_string().unwrap_or_default();
        CoTaskMemFree(Some(ptr.0.cast()));
        text
    }
}
#[derive(Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Identity {
    pub name: String,
    pub container: String,
}
pub type Output = (String, Identity);
pub(super) fn normalized(s: &str) -> String {
    // Windows adds "(2- ...)" when reinstalling a USB audio endpoint.
    let mut s = s.to_lowercase();
    if let Some(i) = s.find('(') {
        let suffix = &s[i + 1..];
        if let Some((prefix, _)) = suffix.split_once("- ")
            && !prefix.is_empty()
            && prefix.bytes().all(|b| b.is_ascii_digit())
        {
            s.replace_range(i + 1..i + 3 + prefix.len(), "");
        }
    }
    s
}
pub fn endpoints(input: bool) -> Result<Vec<Output>> {
    with_audio(|en| unsafe {
        let devices =
            en.EnumAudioEndpoints(if input { eCapture } else { eRender }, DEVICE_STATE_ACTIVE)?;
        let mut list: Vec<Output> = vec![];
        for i in 0..devices.GetCount()? {
            let d = devices.Item(i)?;
            let id = owned(d.GetId()?);
            let Ok(store) = d.OpenPropertyStore(STGM_READ) else {
                continue;
            };
            let get = |key: &windows::Win32::Foundation::PROPERTYKEY| {
                let Ok(mut value) = store.GetValue(key) else {
                    return String::new();
                };
                let text = PropVariantToStringAlloc(&value);
                let _ = PropVariantClear(&mut value);
                text.map(owned).unwrap_or_default()
            };
            let name = get(&PKEY_Device_FriendlyName);
            let container = get(&PKEY_Device_ContainerId);
            if !name.is_empty() && !list.iter().any(|v| v.0.eq_ignore_ascii_case(&id)) {
                list.push((id, Identity { name, container }));
            }
        }
        Ok(list)
    })
}
pub fn resolve<'a>(list: &'a [Output], id: &str, hint: &Identity) -> Option<&'a Output> {
    if let Some(v) = list.iter().find(|v| v.0.eq_ignore_ascii_case(id)) {
        return Some(v);
    }
    if id.is_empty() || hint.name.is_empty() {
        return None;
    }
    let name = normalized(&hint.name);
    if !hint.container.is_empty()
        && !hint
            .container
            .to_lowercase()
            .contains("00000000-0000-0000-")
    {
        let mut same = list
            .iter()
            .filter(|v| v.1.container.eq_ignore_ascii_case(&hint.container));
        if let Some(hit) = same.next()
            && same.next().is_none()
        {
            return Some(hit);
        }
    }
    let mut candidates = list.iter().filter(|v| normalized(&v.1.name) == name);
    let first = candidates.next()?;
    if candidates.next().is_none() {
        return Some(first);
    }
    if hint.container.is_empty() {
        return None;
    }
    let mut exact = list.iter().filter(|v| {
        normalized(&v.1.name) == name && v.1.container.eq_ignore_ascii_case(&hint.container)
    });
    let hit = exact.next()?;
    exact.next().is_none().then_some(hit)
}
pub fn chosen<'a>(list: &'a [Output], id: &str, k: &super::Key, n: usize) -> Option<&'a Output> {
    if k.options.exact {
        list.iter().find(|v| v.0.eq_ignore_ascii_case(id))
    } else {
        resolve(list, id, &k.outputs[n])
    }
}
pub fn remember(b: &mut super::Book) {
    for input in [false, true] {
        let mut keys = b
            .pages
            .values_mut()
            .flatten()
            .filter(|k| matches!(k.action.as_str(), "toggle" | "set") && k.options.input == input)
            .peekable();
        if keys.peek().is_none() {
            continue;
        }
        let Ok(list) = endpoints(input) else { continue };
        for k in keys {
            for (i, id) in k.value.split('|').take(2).enumerate() {
                if let Some(v) = chosen(&list, id, k, i) {
                    k.outputs[i] = v.1.clone();
                }
            }
        }
    }
}
pub fn snapshot(input: bool, comm: bool) -> (String, Vec<Output>) {
    let current = with_audio(|en| unsafe {
        Ok(owned(
            en.GetDefaultAudioEndpoint(
                if input { eCapture } else { eRender },
                if comm { eCommunications } else { eMultimedia },
            )?
            .GetId()?,
        ))
    })
    .unwrap_or_default();
    (current, endpoints(input).unwrap_or_default())
}
pub fn state(k: &super::Key, (current, list): &(String, Vec<Output>)) -> String {
    for (i, id) in k.value.split('|').take(2).enumerate() {
        if chosen(list, id, k, i).is_some_and(|v| current.eq_ignore_ascii_case(&v.0)) {
            return if i == 0 { "A" } else { "B" }.into();
        }
    }
    "?".into()
}
pub fn toggle(k: &super::Key) -> std::result::Result<(), String> {
    let list = endpoints(k.options.input).map_err(super::err)?;
    let (first, second) = k.value.split_once('|').unwrap_or((&k.value, ""));
    let a = &chosen(&list, first, k, 0)
        .ok_or("Первое устройство недоступно")?
        .0;
    let b = if k.action == "toggle" {
        Some(
            &chosen(&list, second, k, 1)
                .filter(|v| v.0 != *a)
                .ok_or("Выбери второе доступное устройство")?
                .0,
        )
    } else {
        None
    };
    with_audio(|en| unsafe {
        let flow = if k.options.input { eCapture } else { eRender };
        let role = if k.options.communications {
            eCommunications
        } else {
            eMultimedia
        };
        let target = if let Some(b) = b
            && owned(en.GetDefaultAudioEndpoint(flow, role)?.GetId()?).eq_ignore_ascii_case(a)
        {
            b
        } else {
            a
        };
        let id: Vec<u16> = target.encode_utf16().chain([0]).collect();
        let policy: Policy = CoCreateInstance(&POLICY, None, CLSCTX_ALL)?;
        for &role in if k.options.communications {
            &[eCommunications][..]
        } else {
            &[eConsole, eMultimedia][..]
        } {
            (policy.vtable().set_default)(policy.as_raw(), PCWSTR(id.as_ptr()), role).ok()?;
        }
        Ok(())
    })
    .map_err(super::err)
}

pub fn muted() -> String {
    with_audio(|en| unsafe {
        let d = en.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
        let vol: Endpoints::IAudioEndpointVolume = d.Activate(CLSCTX_ALL, None)?;
        Ok(if vol.GetMute()?.as_bool() { "B" } else { "A" }.to_string())
    })
    .unwrap_or_else(|_| "?".into())
}

// Store each Windows role independently so a dedicated communications
// endpoint survives a temporary HDMI switch.
const ROLES: [ERole; 3] = [eConsole, eMultimedia, eCommunications];
pub type Defaults = [Option<Output>; 3];

pub fn render_defaults() -> Result<Defaults> {
    defaults(false)
}
pub fn defaults(input: bool) -> Result<Defaults> {
    let list = endpoints(input)?;
    let flow = if input { eCapture } else { eRender };
    with_audio(|en| unsafe {
        Ok(ROLES.map(|role| {
            let id = owned(en.GetDefaultAudioEndpoint(flow, role).ok()?.GetId().ok()?);
            list.iter().find(|v| v.0.eq_ignore_ascii_case(&id)).cloned()
        }))
    })
}

pub fn set_render_defaults(wanted: &Defaults) -> std::result::Result<bool, String> {
    set_defaults(false, wanted)
}
pub fn set_defaults(input: bool, wanted: &Defaults) -> std::result::Result<bool, String> {
    let flow = if input { eCapture } else { eRender };
    let list = endpoints(input).map_err(super::err)?;
    let mut complete = true;
    with_audio(|en| unsafe {
        let policy: Policy = CoCreateInstance(&POLICY, None, CLSCTX_ALL)?;
        for (role, item) in ROLES.into_iter().zip(wanted) {
            let Some((id, hint)) = item else { continue };
            let found = if input || hint.name.ends_with("(Steam Streaming Speakers)") {
                list.iter().find(|v| v.0.eq_ignore_ascii_case(id))
            } else {
                resolve(&list, id, hint)
            };
            let Some((target, _)) = found else {
                complete = false;
                continue;
            };
            let current = || -> Result<String> {
                Ok(owned(en.GetDefaultAudioEndpoint(flow, role)?.GetId()?))
            };
            if current().ok().as_ref() != Some(target) {
                let wide: Vec<_> = target.encode_utf16().chain([0]).collect();
                (policy.vtable().set_default)(policy.as_raw(), PCWSTR(wide.as_ptr()), role).ok()?;
                complete &= current()? == *target;
            }
        }
        Ok(complete)
    })
    .map_err(super::err)
}

pub fn fifine_endpoint() -> Result<Option<Output>> {
    let list = endpoints(true)?;
    with_audio(|en| unsafe {
        let mut found = None;
        for item in list {
            let id: Vec<_> = item.0.encode_utf16().chain([0]).collect();
            let device = en.GetDevice(PCWSTR(id.as_ptr()))?;
            if crate::microphone::audio_parent_matches(&device, crate::microphone::FIFINE)
                .unwrap_or(false)
            {
                if found.is_some() {
                    return Ok(None);
                }
                found = Some(item);
            }
        }
        Ok(found)
    })
}

#[test]
#[ignore = "read Windows audio defaults during Steam Remote Play"]
fn live_play_endpoints() {
    for input in [false, true] {
        let list = defaults(input).unwrap();
        println!(
            "input={input} {:?}",
            list.each_ref().map(|v| v.as_ref().map(|e| &e.1.name))
        );
    }
    assert!(fifine_endpoint().unwrap().is_some());
}
