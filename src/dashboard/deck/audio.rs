use windows::{
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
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
pub fn outputs() -> Result<Vec<(String, String)>> {
    with_audio(|en| unsafe {
        let devices = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let mut list = vec![];
        for i in 0..devices.GetCount()? {
            let d = devices.Item(i)?;
            let id = owned(d.GetId()?);
            let mut value = d
                .OpenPropertyStore(STGM_READ)?
                .GetValue(&PKEY_Device_FriendlyName)?;
            let text = PropVariantToStringAlloc(&value);
            let _ = PropVariantClear(&mut value);
            list.push((id, owned(text?)));
        }
        Ok(list)
    })
}
pub fn toggle(pair: &str) -> std::result::Result<(), String> {
    let (a, b) = pair.split_once('|').ok_or("Выбери два аудиовыхода")?;
    let list = outputs().map_err(super::err)?;
    if a.eq_ignore_ascii_case(b)
        || ![a, b]
            .iter()
            .all(|x| list.iter().any(|v| v.0.eq_ignore_ascii_case(x)))
    {
        return Err("Выбери два разных подключённых аудиовыхода".into());
    }
    with_audio(|en| unsafe {
        let now = owned(en.GetDefaultAudioEndpoint(eRender, eMultimedia)?.GetId()?);
        let target = if now.eq_ignore_ascii_case(a) { b } else { a };
        let id: Vec<u16> = target.encode_utf16().chain([0]).collect();
        let policy: Policy = CoCreateInstance(&POLICY, None, CLSCTX_ALL)?;
        for role in [eConsole, eMultimedia] {
            (policy.vtable().set_default)(policy.as_raw(), PCWSTR(id.as_ptr()), role).ok()?;
        }
        Ok(())
    })
    .map_err(super::err)
}
