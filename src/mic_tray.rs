use std::ffi::c_void;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::Context;
use windows_sys::Win32::Foundation::{
    CloseHandle, FreeLibrary, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE,
    INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, OPEN_EXISTING, ReadFile, WriteFile};
use windows_sys::Win32::System::LibraryLoader::{
    DONT_RESOLVE_DLL_REFERENCES, GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
    LoadLibraryW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowThreadProcessId, HOOKPROC, RegisterWindowMessageW, SMTO_ABORTIFHUNG,
    SendMessageTimeoutW, SetWindowsHookExW, UnhookWindowsHookEx, WH_CALLWNDPROC,
};
use windows_sys::core::w;

const HELPER_DLL: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/target/mic-tray/MicTrayHelper.dll"
));
const HELPER_VERSION: &str = env!("MIC_TRAY_VERSION");
const PIPE_READMODE_MESSAGE: u32 = 0x2;
const SYMOPT_EXACT_SYMBOLS: u32 = 0x0000_0400;
const SYMOPT_FAIL_CRITICAL_ERRORS: u32 = 0x0000_0200;

const TARGET_SYMBOLS: [&str; 6] = [
    "??_7CTaskBand@@6BITaskListWndSite@@@",
    "??_7CSecondaryTaskBand@@6BITaskListWndSite@@@",
    "?GetTaskbarHost@CTaskBand@@UEBA?AV?$shared_ptr@VTaskbarHost@@@std@@XZ",
    "?FrameHeight@TaskbarHost@@QEBAHXZ",
    "?GetTaskbarHost@CSecondaryTaskBand@@UEBA?AV?$shared_ptr@VTaskbarHost@@@std@@XZ",
    "?_Decref@_Ref_count_base@std@@QEAAXXZ",
];

unsafe extern "system" {
    fn WaitNamedPipeW(lp_named_pipe_name: *const u16, n_time_out: u32) -> i32;
    fn SetNamedPipeHandleState(
        h_named_pipe: HANDLE,
        lp_mode: *const u32,
        lp_max_collection_count: *const u32,
        lp_collect_data_timeout: *const u32,
    ) -> i32;
    fn ProcessIdToSessionId(dw_process_id: u32, p_session_id: *mut u32) -> i32;
    fn GetCurrentProcessId() -> u32;
    fn GetCurrentProcess() -> HANDLE;
}

#[repr(C)]
struct SymbolInfoW {
    size_of_struct: u32,
    type_index: u32,
    reserved: [u64; 2],
    index: u32,
    size: u32,
    mod_base: u64,
    flags: u32,
    _pad0: u32,
    value: u64,
    address: u64,
    register: u32,
    scope: u32,
    tag: u32,
    name_len: u32,
    max_name_len: u32,
    name: [u16; 1],
}

type SymSetOptionsFn = unsafe extern "system" fn(u32) -> u32;
type SymInitializeWFn = unsafe extern "system" fn(HANDLE, *const u16, i32) -> i32;
type SymLoadModuleExWFn =
    unsafe extern "system" fn(HANDLE, HANDLE, *const u16, *const u16, u64, u32, *const c_void, u32) -> u64;
type SymEnumCallbackFn = unsafe extern "system" fn(*const SymbolInfoW, u32, *mut c_void) -> i32;
type SymEnumSymbolsWFn =
    unsafe extern "system" fn(HANDLE, u64, *const u16, SymEnumCallbackFn, *mut c_void) -> i32;
type SymCleanupFn = unsafe extern "system" fn(HANDLE) -> i32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MicTrayStatus {
    Visible,
    Applying,
    Hidden { mic_icons: u32, hidden_icons: u32 },
    Error(String),
}

struct Shared {
    visible: bool,
    status: MicTrayStatus,
    save_error: bool,
}

enum Cmd {
    SetVisible(bool),
    TaskbarRecreated,
    Shutdown(Sender<()>),
}

pub struct MicTray {
    shared: Arc<Mutex<Shared>>,
    tx: Sender<Cmd>,
}

impl MicTray {
    pub fn start(ctx: Context) -> Self {
        let visible = load_preference();
        let status = if visible {
            MicTrayStatus::Visible
        } else {
            MicTrayStatus::Applying
        };
        let shared = Arc::new(Mutex::new(Shared {
            visible,
            status,
            save_error: false,
        }));
        let (tx, rx) = mpsc::channel();
        if !visible {
            let _ = tx.send(Cmd::SetVisible(false));
        }
        let shared_bg = shared.clone();
        let _ = thread::Builder::new()
            .name("mic-tray-icon".into())
            .spawn(move || run_worker(rx, shared_bg, ctx));
        Self { shared, tx }
    }

    pub fn is_visible(&self) -> bool {
        self.shared.lock().unwrap().visible
    }

    pub fn status(&self) -> MicTrayStatus {
        self.shared.lock().unwrap().status.clone()
    }

    pub fn save_error(&self) -> bool {
        self.shared.lock().unwrap().save_error
    }

    pub fn set_visible(&self, visible: bool) {
        let save_err = save_preference(visible).is_err();
        {
            let mut s = self.shared.lock().unwrap();
            s.visible = visible;
            s.save_error = save_err;
            s.status = MicTrayStatus::Applying;
        }
        let _ = self.tx.send(Cmd::SetVisible(visible));
    }

    pub fn taskbar_recreated(&self) {
        let visible = self.shared.lock().unwrap().visible;
        if !visible {
            let _ = self.tx.send(Cmd::TaskbarRecreated);
        }
    }
}

impl Drop for MicTray {
    fn drop(&mut self) {
        // Skip queued work during teardown without changing the saved preference.
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).visible = true;
        request_shutdown(&self.tx, Duration::from_millis(400));
    }
}

fn request_shutdown(tx: &Sender<Cmd>, budget: Duration) {
    // A blocked network or Explorer call must not hold up the UI indefinitely.
    let (done, ack) = mpsc::channel();
    if tx.send(Cmd::Shutdown(done)).is_ok() {
        let _ = ack.recv_timeout(budget);
    }
}

fn run_worker(rx: Receiver<Cmd>, shared: Arc<Mutex<Shared>>, ctx: Context) {
    let mut touched = false;
    let set_status = |status: MicTrayStatus| {
        shared.lock().unwrap().status = status;
        ctx.request_repaint();
    };

    while let Ok(cmd) = rx.recv() {
        match cmd {
            Cmd::SetVisible(true) => {
                if touched {
                    unload_helper();
                    touched = false;
                }
                set_status(MicTrayStatus::Visible);
            }
            Cmd::SetVisible(false) | Cmd::TaskbarRecreated => {
                // Only apply the latest desired state if the user toggled rapidly.
                if !shared.lock().unwrap().visible {
                    set_status(MicTrayStatus::Applying);
                    touched = true; // Also clean up after a partially completed request.
                    match ensure_hidden() {
                        Ok((mic_icons, hidden_icons)) => {
                            if !shared.lock().unwrap().visible {
                                set_status(MicTrayStatus::Hidden {
                                    mic_icons,
                                    hidden_icons,
                                });
                            }
                        }
                        Err(msg) => {
                            if !shared.lock().unwrap().visible {
                                set_status(MicTrayStatus::Error(msg));
                            }
                        }
                    }
                }
            }
            Cmd::Shutdown(done) => {
                if touched {
                    // No replacement is being loaded. The unload reply is enough.
                    let _ = send_pipe(&pipe_name(), "unload", 300);
                }
                let _ = done.send(());
                break;
            }
        }
    }
}

fn pref_path() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("my-devices")
            .join("mic-tray-icon"),
    )
}

fn parse_preference(raw: &str) -> bool {
    !matches!(raw.trim(), "hide" | "hidden" | "0" | "false")
}

fn encode_preference(visible: bool) -> &'static str {
    if visible { "show" } else { "hide" }
}

fn load_preference() -> bool {
    pref_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|s| parse_preference(&s))
        .unwrap_or(true)
}

fn save_preference(visible: bool) -> std::io::Result<()> {
    let path = pref_path().ok_or_else(|| std::io::Error::other("LOCALAPPDATA not available"))?;
    std::fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, encode_preference(visible))?;
    std::fs::rename(tmp, path)
}

fn cache_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("MicTrayToggle");
    let _ = std::fs::create_dir_all(&dir);
    Some(dir)
}

fn extract_dir() -> Result<PathBuf, String> {
    let local = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| "Не найдена папка LOCALAPPDATA".to_owned())?;
    let dir = PathBuf::from(local).join("my-devices").join("mic-tray");
    std::fs::create_dir_all(&dir).map_err(|_| "Не удалось создать папку для модуля".to_owned())?;
    Ok(dir)
}

fn extract_helper_dll() -> Result<PathBuf, String> {
    let dir = extract_dir()?;
    let target = dir.join(format!("MicTrayHelper-{HELPER_VERSION}.dll"));
    let expected_hash = sha256_hex(HELPER_DLL);
    let already_valid = std::fs::read(&target)
        .map(|bytes| bytes.len() == HELPER_DLL.len() && sha256_hex(&bytes) == expected_hash)
        .unwrap_or(false);
    if !already_valid {
        let tmp = target.with_extension("tmp");
        std::fs::write(&tmp, HELPER_DLL)
            .map_err(|_| "Не удалось распаковать MicTrayHelper.dll".to_owned())?;
        if let Err(_) = std::fs::rename(&tmp, &target) {
            let _ = std::fs::remove_file(&tmp);
            // Retry check in case another instance wrote the identical file first.
            let ok = std::fs::read(&target)
                .map(|b| sha256_hex(&b) == expected_hash)
                .unwrap_or(false);
            if !ok {
                return Err("Не удалось обновить MicTrayHelper.dll".to_owned());
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path != target
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("MicTrayHelper-") && n.ends_with(".dll"))
            {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    Ok(target)
}

fn pipe_name() -> String {
    let mut session = 0_u32;
    unsafe {
        let pid = GetCurrentProcessId();
        ProcessIdToSessionId(pid, &mut session);
    }
    format!(r"\\.\pipe\MicTrayToggle_{session}")
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn send_pipe(pipe: &str, cmd: &str, wait_ms: u32) -> Option<String> {
    let wide = to_wide(pipe);
    unsafe {
        if WaitNamedPipeW(wide.as_ptr(), wait_ms) == 0 {
            return None;
        }
        let handle = CreateFileW(
            wide.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            null(),
            OPEN_EXISTING,
            0,
            null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let mode = PIPE_READMODE_MESSAGE;
        SetNamedPipeHandleState(handle, &mode, null(), null());

        let mut written = 0_u32;
        let ok_write = WriteFile(
            handle,
            cmd.as_ptr(),
            cmd.len() as u32,
            &mut written,
            null_mut(),
        );
        if ok_write == 0 {
            CloseHandle(handle);
            return None;
        }

        let mut buf = vec![0_u8; 32768];
        let mut read = 0_u32;
        let ok_read = ReadFile(
            handle,
            buf.as_mut_ptr(),
            (buf.len() - 1) as u32,
            &mut read,
            null_mut(),
        );
        CloseHandle(handle);
        if ok_read == 0 || read == 0 {
            return None;
        }
        Some(String::from_utf8_lossy(&buf[..read as usize]).into_owned())
    }
}

fn unload_helper() {
    let pipe = pipe_name();
    if send_pipe(&pipe, "unload", 300).is_some() {
        let deadline = Instant::now() + Duration::from_millis(1200);
        while Instant::now() < deadline {
            if send_pipe(&pipe, "status", 50).is_none() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}

fn parse_status_counts(resp: &str) -> Option<(u32, u32)> {
    if !resp.starts_with("OK") {
        return None;
    }
    let mut mic = 0_u32;
    let mut hidden = 0_u32;
    for part in resp.split_whitespace() {
        if let Some(v) = part.strip_prefix("mic_icons=") {
            mic = v.parse().ok()?;
        } else if let Some(v) = part.strip_prefix("hidden_icons=") {
            hidden = v.parse().ok()?;
        }
    }
    Some((mic, hidden))
}

fn ensure_hidden() -> Result<(u32, u32), String> {
    let pipe = pipe_name();
    let expected_ver = format!("OK version={HELPER_VERSION}");
    if let Some(ver) = send_pipe(&pipe, "version", 200) {
        if ver.trim() == expected_ver {
            let resp = send_pipe(&pipe, "hide", 1500)
                .ok_or_else(|| "Нет ответа от модуля панели задач".to_owned())?;
            return parse_status_counts(&resp).ok_or_else(|| format!("Ошибка модуля: {resp}"));
        }
        // Older/different helper build is loaded in Explorer: unload cleanly before injecting ours.
        unload_helper();
        thread::sleep(Duration::from_millis(200));
    }

    let rvas = resolve_taskbar_rvas()?;
    let dll = extract_helper_dll()?;
    inject_helper(&pipe, &dll, &rvas)?;

    let resp = send_pipe(&pipe, "hide", 1500)
        .ok_or_else(|| "Модуль не ответил на команду скрытия".to_owned())?;
    parse_status_counts(&resp).ok_or_else(|| format!("Ошибка модуля: {resp}"))
}

fn pe_signature(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut hdr = [0_u8; 4096];
    let n = file.read(&mut hdr).ok()?;
    if n < 64 || &hdr[0..2] != b"MZ" {
        return None;
    }
    let e_lfanew = u32::from_le_bytes(hdr[0x3C..0x40].try_into().ok()?) as usize;
    if e_lfanew + 0x58 > n || &hdr[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
        return None;
    }
    let timestamp = u32::from_le_bytes(hdr[e_lfanew + 8..e_lfanew + 12].try_into().ok()?);
    let size_of_image = u32::from_le_bytes(hdr[e_lfanew + 0x50..e_lfanew + 0x54].try_into().ok()?);
    Some(format!("{timestamp:08X}_{size_of_image:08X}"))
}

fn parse_cached_rvas(content: &str, sig: &str) -> Option<[u64; 6]> {
    let mut lines = content.lines();
    if lines.next()?.trim() != sig {
        return None;
    }
    let mut out = [0_u64; 6];
    for slot in &mut out {
        let val = u64::from_str_radix(lines.next()?.trim(), 16).ok()?;
        if val == 0 {
            return None;
        }
        *slot = val;
    }
    Some(out)
}

fn format_cached_rvas(sig: &str, rvas: &[u64; 6]) -> String {
    let mut out = format!("{sig}\n");
    for v in rvas {
        out.push_str(&format!("{v:X}\n"));
    }
    out
}

fn load_dbghelp() -> Option<*mut c_void> {
    let candidates = [
        r"C:\Program Files (x86)\Windows Kits\10\Debuggers\x64\dbghelp.dll",
        r"C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\dbghelp.dll",
        "dbghelp.dll",
    ];
    for cand in candidates {
        let wide = to_wide(cand);
        let h = unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
        if !h.is_null() {
            if let Some(pos) = cand.rfind('\\') {
                let symsrv = format!("{}\\symsrv.dll", &cand[..pos]);
                let sw = to_wide(&symsrv);
                unsafe {
                    LoadLibraryExW(sw.as_ptr(), null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH);
                }
            }
            return Some(h);
        }
    }
    None
}

struct EnumCtx {
    base: u64,
    rvas: [u64; 6],
}

unsafe extern "system" fn enum_sym_cb(info: *const SymbolInfoW, _sz: u32, user: *mut c_void) -> i32 {
    if info.is_null() || user.is_null() {
        return 1;
    }
    let info_ref = unsafe { &*info };
    let ctx = unsafe { &mut *(user as *mut EnumCtx) };
    let len = info_ref.name_len as usize;
    if len == 0 || len > 512 {
        return 1;
    }
    let name_slice = unsafe { std::slice::from_raw_parts(info_ref.name.as_ptr(), len) };
    let name = String::from_utf16_lossy(name_slice);
    for (i, target) in TARGET_SYMBOLS.iter().enumerate() {
        if ctx.rvas[i] == 0 && name == *target {
            ctx.rvas[i] = info_ref.address.saturating_sub(ctx.base);
        }
    }
    1
}

fn resolve_taskbar_rvas() -> Result<[u64; 6], String> {
    let taskbar_path = Path::new(r"C:\Windows\System32\Taskbar.dll");
    let sig = pe_signature(taskbar_path);
    let cache_root = cache_dir();
    let cache_file = cache_root.as_ref().map(|d| d.join("symbols_cache.txt"));

    if let (Some(cf), Some(s)) = (&cache_file, &sig)
        && let Ok(text) = std::fs::read_to_string(cf)
        && let Some(rvas) = parse_cached_rvas(&text, s)
    {
        return Ok(rvas);
    }

    let h_dbg =
        load_dbghelp().ok_or_else(|| "Не найден dbghelp.dll для символов Taskbar.dll".to_owned())?;
    unsafe {
        let p_set_opt: Option<SymSetOptionsFn> =
            GetProcAddress(h_dbg, c"SymSetOptions".as_ptr().cast())
                .map(|f| std::mem::transmute(f));
        let p_init: Option<SymInitializeWFn> =
            GetProcAddress(h_dbg, c"SymInitializeW".as_ptr().cast())
                .map(|f| std::mem::transmute(f));
        let p_load: Option<SymLoadModuleExWFn> =
            GetProcAddress(h_dbg, c"SymLoadModuleExW".as_ptr().cast())
                .map(|f| std::mem::transmute(f));
        let p_enum: Option<SymEnumSymbolsWFn> =
            GetProcAddress(h_dbg, c"SymEnumSymbolsW".as_ptr().cast())
                .map(|f| std::mem::transmute(f));
        let p_clean: Option<SymCleanupFn> = GetProcAddress(h_dbg, c"SymCleanup".as_ptr().cast())
            .map(|f| std::mem::transmute(f));

        let (Some(set_opt), Some(sym_init), Some(sym_load), Some(sym_enum), Some(sym_clean)) =
            (p_set_opt, p_init, p_load, p_enum, p_clean)
        else {
            return Err("Неполный экспорт dbghelp.dll".to_owned());
        };

        let sym_dir = cache_root
            .as_ref()
            .ok_or_else(|| "Не найдена папка LOCALAPPDATA".to_owned())?
            .join("syms");
        let _ = std::fs::create_dir_all(&sym_dir);
        let sym_path = format!(
            "srv*{}*https://msdl.microsoft.com/download/symbols",
            sym_dir.display()
        );
        let sym_path_w = to_wide(&sym_path);
        let proc = GetCurrentProcess();
        set_opt(SYMOPT_EXACT_SYMBOLS | SYMOPT_FAIL_CRITICAL_ERRORS);
        if sym_init(proc, sym_path_w.as_ptr(), 0) == 0 {
            return Err("Не удалось инициализировать загрузку символов".to_owned());
        }

        let target_w = to_wide(r"C:\Windows\System32\Taskbar.dll");
        let mapped = LoadLibraryExW(target_w.as_ptr(), null_mut(), DONT_RESOLVE_DLL_REFERENCES);
        if mapped.is_null() {
            sym_clean(proc);
            return Err("Не удалось открыть Taskbar.dll".to_owned());
        }

        let base = sym_load(
            proc,
            null_mut(),
            target_w.as_ptr(),
            null(),
            mapped as u64,
            0,
            null(),
            0,
        );
        if base == 0 {
            FreeLibrary(mapped);
            sym_clean(proc);
            return Err(
                "Не удалось получить PDB Taskbar.dll (проверь интернет для первого запуска)"
                    .to_owned(),
            );
        }

        let mut ctx = EnumCtx { base, rvas: [0; 6] };
        let star = to_wide("*");
        sym_enum(proc, base, star.as_ptr(), enum_sym_cb, (&mut ctx as *mut EnumCtx).cast());
        sym_clean(proc);
        FreeLibrary(mapped);

        if ctx.rvas.iter().any(|&v| v == 0) {
            return Err("В PDB Taskbar.dll не найдены нужные символы".to_owned());
        }
        if let (Some(cf), Some(s)) = (&cache_file, &sig) {
            let _ = std::fs::write(cf, format_cached_rvas(s, &ctx.rvas));
        }
        Ok(ctx.rvas)
    }
}

fn inject_helper(pipe: &str, dll: &Path, rvas: &[u64; 6]) -> Result<(), String> {
    let tray_wnd = unsafe { FindWindowW(w!("Shell_TrayWnd"), null()) };
    if tray_wnd.is_null() {
        return Err("Не найдена панель задач Windows".to_owned());
    }
    let mut pid = 0_u32;
    let tid = unsafe { GetWindowThreadProcessId(tray_wnd, &mut pid) };
    if tid == 0 {
        return Err("Не найден поток панели задач".to_owned());
    }

    let dll_w = to_wide(&dll.to_string_lossy());
    let h_dll = unsafe { LoadLibraryW(dll_w.as_ptr()) };
    if h_dll.is_null() {
        return Err("Не удалось загрузить MicTrayHelper.dll".to_owned());
    }
    let Some(proc_addr) = (unsafe { GetProcAddress(h_dll, c"MicTrayCallWndProc".as_ptr().cast()) })
    else {
        unsafe { FreeLibrary(h_dll) };
        return Err("В MicTrayHelper.dll не найден MicTrayCallWndProc".to_owned());
    };
    let hook_proc: HOOKPROC = Some(unsafe { std::mem::transmute(proc_addr) });
    let hook = unsafe { SetWindowsHookExW(WH_CALLWNDPROC, hook_proc, h_dll, tid) };
    if hook.is_null() {
        let err = unsafe { GetLastError() };
        unsafe { FreeLibrary(h_dll) };
        return Err(format!("Не удалось установить хук (код {err})"));
    }

    let init_msg = unsafe { RegisterWindowMessageW(w!("MicTrayHelper_Init_v1")) };
    let mut result = 0_usize;
    unsafe {
        SendMessageTimeoutW(tray_wnd, init_msg, 0, 0, SMTO_ABORTIFHUNG, 5000, &mut result);
    }

    let init_cmd = format!(
        "init {:x} {:x} {:x} {:x} {:x} {:x}",
        rvas[0], rvas[1], rvas[2], rvas[3], rvas[4], rvas[5]
    );
    let mut init_resp = None;
    for _ in 0..30 {
        if let Some(resp) = send_pipe(pipe, &init_cmd, 300) {
            init_resp = Some(resp);
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }

    unsafe {
        UnhookWindowsHookEx(hook);
        FreeLibrary(h_dll);
    }

    let Some(resp) = init_resp else {
        return Err("Тайм-аут ожидания модуля в Explorer".to_owned());
    };
    if !resp.starts_with("OK") {
        let _ = send_pipe(pipe, "unload", 500);
        return Err(if resp.contains("unexpected_frameheight_prologue") {
            "Несовместимая версия Taskbar.dll (обновление Windows?)".to_owned()
        } else {
            format!("Ошибка инициализации модуля: {resp}")
        });
    }
    Ok(())
}

// Minimal SHA-256 (FIPS 180-4) to avoid extra Cargo dependencies.
pub(crate) fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut buf = data.to_vec();
    buf.push(0x80);
    while (buf.len() % 64) != 56 {
        buf.push(0);
    }
    buf.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in buf.chunks_exact(64) {
        let mut w = [0_u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    let mut out = String::with_capacity(64);
    for word in h {
        out.push_str(&format!("{word:08x}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutdown_has_a_deadline_even_if_worker_is_stuck() {
        let (tx, rx) = mpsc::channel();
        let (finished, result) = mpsc::channel();
        let worker = thread::spawn(move || {
            request_shutdown(&tx, Duration::from_millis(15));
            finished.send(()).unwrap();
        });
        let Cmd::Shutdown(_hold_ack) = rx.recv_timeout(Duration::from_secs(2)).unwrap() else {
            panic!("expected shutdown");
        };
        result.recv_timeout(Duration::from_secs(1)).unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn preference_roundtrip_and_default() {
        assert!(parse_preference(""));
        assert!(parse_preference("show"));
        assert!(parse_preference("garbage"));
        assert!(!parse_preference("hide"));
        assert!(!parse_preference("hide\n"));
        assert!(parse_preference(encode_preference(true)));
        assert!(!parse_preference(encode_preference(false)));
    }

    #[test]
    fn rva_cache_parsing_and_formatting() {
        let sample = [0x11_u64, 0x22, 0x33, 0x44, 0x55, 0x66];
        let text = format_cached_rvas("ABCD1234_00321000", &sample);
        assert_eq!(parse_cached_rvas(&text, "ABCD1234_00321000"), Some(sample));
        assert_eq!(parse_cached_rvas(&text, "OTHER"), None);
        assert_eq!(parse_cached_rvas("ABCD1234_00321000\n1\n0\n3\n4\n5\n6\n", "ABCD1234_00321000"), None);
    }

    #[test]
    fn status_counts_parse() {
        assert_eq!(
            parse_status_counts("OK state=hidden mic_icons=1 hidden_icons=1"),
            Some((1, 1))
        );
        assert_eq!(parse_status_counts("OK state=hidden mic_icons=0 hidden_icons=0"), Some((0, 0)));
        assert_eq!(parse_status_counts("ERR not_initialized"), None);
    }

    #[test]
    fn sha256_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn taskbar_pe_signature_reads() {
        let sig = pe_signature(Path::new(r"C:\Windows\System32\Taskbar.dll"));
        assert!(sig.as_deref().is_some_and(|s| s.len() == 17 && s.as_bytes()[8] == b'_'));
    }
}
