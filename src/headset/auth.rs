//! Run the bundled MIT JieLi client in the Windows Edge-mode JSRT runtime.
//! Only the local library and numeric bytes from a fixed-size challenge run here.
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
};

type Handle = *mut c_void;
#[link(name = "Chakrart")]
unsafe extern "system" {
    fn JsCreateRuntime(flags: u32, service: Handle, out: *mut Handle) -> u32;
    fn JsCreateContext(runtime: Handle, out: *mut Handle) -> u32;
    fn JsSetCurrentContext(ctx: Handle) -> u32;
    fn JsRunScript(script: *const u16, id: usize, url: *const u16, out: *mut Handle) -> u32;
    fn JsStringToPointer(value: Handle, data: *mut *const u16, len: *mut usize) -> u32;
    fn JsDisposeRuntime(runtime: Handle) -> u32;
}
fn check(code: u32) -> Result<(), String> {
    if code == 0 {
        Ok(())
    } else {
        Err(format!("Ошибка JSRT при подключении HATOR ({code:#x})"))
    }
}
struct Runtime(Handle);
impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe {
            JsSetCurrentContext(null_mut());
            JsDisposeRuntime(self.0);
        }
    }
}
pub(super) fn response(packet: &[u8]) -> Result<Vec<u8>, String> {
    if packet.len() != 17 || packet[0] != 0 {
        return Err("Некорректный запрос HATOR".into());
    }
    let script = format!(
        "{}\nArray.from(getEncryptedAuthData(new Uint8Array({packet:?}))).join(',')",
        include_str!("vendor/jl-auth.js")
    );
    let text: Vec<u16> = script.encode_utf16().chain([0]).collect();
    unsafe {
        let mut handle = null_mut();
        check(JsCreateRuntime(0, null_mut(), &mut handle))?;
        let runtime = Runtime(handle);
        let mut ctx = null_mut();
        check(JsCreateContext(runtime.0, &mut ctx))?;
        check(JsSetCurrentContext(ctx))?;
        let mut result = null_mut();
        check(JsRunScript(
            text.as_ptr(),
            0,
            windows::core::w!("jl-auth.js").as_ptr(),
            &mut result,
        ))?;
        let mut ptr = null();
        let mut len = 0;
        check(JsStringToPointer(result, &mut ptr, &mut len))?;
        let bytes = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
            .split(',')
            .map(str::parse::<u8>)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        if bytes.len() != 17 || bytes[0] != 1 {
            return Err("Ошибка ответа JLAuth".into());
        }
        Ok(bytes)
    }
}
