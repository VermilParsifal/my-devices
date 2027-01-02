use super::*;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::CloseHandle,
    Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow},
    System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
};

unsafe extern "C" {
    fn taskbar_cloaked(hwnd: HWND) -> i32;
    fn taskbar_saving() -> i32;
}
#[derive(Default)]
struct Window {
    class: String,
    exe: String,
    title: String,
    focused: bool,
}
impl Window {
    fn matches(&self, kind: &str, pattern: &str) -> bool {
        !pattern.is_empty()
            && match kind {
                "window_class" => self.class == pattern,
                "process_name" => self.exe.eq_ignore_ascii_case(pattern),
                "window_title" => self.title.contains(pattern),
                _ => false,
            }
    }
    fn ignored(&self, filter: &Value) -> bool {
        filter.as_object().is_some_and(|map| {
            map.iter().any(|(k, v)| {
                v.as_array()
                    .is_some_and(|a| a.iter().any(|s| self.matches(k, s.as_str().unwrap_or(""))))
            })
        })
    }
    fn rule<'a>(&self, settings: &'a Value) -> &'a Value {
        for kind in ["window_class", "process_name", "window_title"] {
            if let Some(map) = settings["rules"][kind].as_object() {
                for (key, v) in map {
                    if self.matches(kind, key) {
                        return if !self.focused && v["inactive"].is_object() {
                            &v["inactive"]
                        } else {
                            v
                        };
                    }
                }
            }
        }
        settings
    }
}
#[derive(Default)]
struct State {
    visible: Option<Window>,
    maximized: Option<Window>,
    start: bool,
    search: bool,
    view: bool,
    saver: bool,
}
impl State {
    fn pick<'a>(&self, config: &'a Value) -> &'a Value {
        let get = |i: usize| &config[STATES[i].0];
        for (i, on) in [
            (6, self.saver),
            (5, self.view),
            (3, self.start),
            (4, self.search && !self.start),
            (2, self.maximized.is_some()),
            (1, self.visible.is_some()),
        ] {
            if on && get(i)["enabled"] == true {
                if i == 2 {
                    return self.maximized.as_ref().unwrap().rule(get(i));
                }
                if i == 1
                    && self.maximized.is_none()
                    && let Some(w) = self.visible.as_ref().filter(|w| w.focused)
                {
                    return w.rule(get(i));
                }
                return get(i);
            }
        }
        get(0)
    }
}
fn process(hwnd: HWND) -> String {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return String::new();
        }
        let mut path = [0u16; 1024];
        let mut size = path.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut size);
        CloseHandle(handle);
        if ok == 0 {
            return String::new();
        }
        String::from_utf16_lossy(&path[..size as usize])
            .rsplit('\\')
            .next()
            .unwrap_or_default()
            .to_owned()
    }
}
fn monitor(hwnd: HWND) -> usize {
    unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) as usize }
}
struct Scan<'a> {
    config: &'a Value,
    bars: Vec<(HWND, usize, State)>,
    view: bool,
}
unsafe extern "system" fn visit(h: HWND, data: isize) -> i32 {
    unsafe {
        let scan = &mut *(data as *mut Scan);
        if IsWindowVisible(h) == 0 || IsIconic(h) != 0 || taskbar_cloaked(h) != 0 {
            return 1;
        }
        let mut buf = [0u16; 256];
        let n = GetClassNameW(h, buf.as_mut_ptr(), 256).max(0) as usize;
        let class = String::from_utf16_lossy(&buf[..n]);
        if matches!(
            class.as_str(),
            "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "Progman"
                | "WorkerW"
                | "#32768"
                | "tooltips_class32"
        ) {
            return 1;
        }
        if matches!(
            class.as_str(),
            "MultitaskingViewFrame" | "TaskSwitcherWnd" | "XamlExplorerHostIslandWindow"
        ) && h == GetForegroundWindow()
        {
            scan.view = true;
            return 1;
        }
        let mon = monitor(h);
        let Some((_, _, state)) = scan.bars.iter_mut().find(|(_, m, _)| *m == mon) else {
            return 1;
        };
        let focused = h == GetForegroundWindow();
        let shell = class == "Windows.UI.Core.CoreWindow" || focused;
        let mut exe = if shell { process(h) } else { String::new() };
        if shell && state.note_host(&exe) {
            return 1;
        }
        let flags = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        if flags & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0
            || (!GetWindow(h, GW_OWNER).is_null() && flags & WS_EX_APPWINDOW == 0)
        {
            return 1;
        }
        let maximized = IsZoomed(h) != 0;
        if state.visible.is_some() && (!maximized || state.maximized.is_some()) {
            return 1;
        }
        let mut w = Window {
            class,
            focused,
            ..Default::default()
        };
        let config = scan.config;
        let custom = |k: &str| {
            config["ignored_windows"][k]
                .as_array()
                .is_some_and(|a| !a.is_empty())
                || [1, 2].iter().any(|&i| {
                    config[STATES[i].0]["rules"][k]
                        .as_object()
                        .is_some_and(|m| !m.is_empty())
                })
        };
        if custom("window_title") {
            let mut title = [0u16; 1024];
            let n = GetWindowTextW(h, title.as_mut_ptr(), 1024).max(0) as usize;
            w.title = String::from_utf16_lossy(&title[..n]);
        }
        if custom("process_name") && exe.is_empty() {
            exe = process(h)
        }
        w.exe = exe;
        if w.ignored(&config["ignored_windows"]) {
            return 1;
        }
        if maximized && state.maximized.is_none() {
            state.maximized = Some(w);
            if state.visible.is_none() {
                state.visible = Some(Window::default())
            }
        } else if state.visible.is_none() {
            state.visible = Some(w)
        }
        1
    }
}
// EnumWindows covers desktop windows only. On Windows 11 SearchHost can
// own the foreground while Start is open, so check both visible CoreWindows.
fn scan_shell(scan: &mut Scan<'_>) {
    unsafe {
        let mut h = null_mut();
        for _ in 0..128 {
            let next = FindWindowExW(null_mut(), h, w!("Windows.UI.Core.CoreWindow"), null());
            if next.is_null() || next == h {
                break;
            }
            h = next;
            if IsWindowVisible(h) == 0 || IsIconic(h) != 0 || taskbar_cloaked(h) != 0 {
                continue;
            }
            let mon = monitor(h);
            if let Some((_, _, state)) = scan.bars.iter_mut().find(|(_, m, _)| *m == mon) {
                state.note_host(&process(h));
            }
        }
    }
}
impl State {
    fn note_host(&mut self, exe: &str) -> bool {
        if exe.eq_ignore_ascii_case("StartMenuExperienceHost.exe") {
            self.start = true;
        } else if exe.eq_ignore_ascii_case("SearchHost.exe")
            || exe.eq_ignore_ascii_case("SearchApp.exe")
        {
            self.search = true;
        } else {
            return false;
        }
        true
    }
}
fn required_scans(config: &Value) -> (bool, bool) {
    let desktop = Style::read(&config[STATES[0].0]);
    let enabled = |i: usize| config[STATES[i].0]["enabled"] == true;
    let different = |i: usize| enabled(i) && Style::read(&config[STATES[i].0]) != desktop;
    let rules = [1, 2].into_iter().any(|i| {
        enabled(i)
            && config[STATES[i].0]["rules"].as_object().is_some_and(|m| {
                m.values()
                    .any(|v| v.as_object().is_some_and(|r| !r.is_empty()))
            })
    });
    let apps = rules || different(1) || different(2);
    let shell = different(3) || different(4) || (apps && (enabled(3) || enabled(4)));
    (apps || different(5) || (enabled(5) && shell), shell)
}

#[test]
fn shell_and_desktop_costs() {
    let mut config = defaults();
    assert_eq!(required_scans(&config), (false, false));
    config[STATES[4].0]["accent"] = "clear".into();
    config[STATES[5].0]["enabled"] = false.into();
    assert_eq!(required_scans(&config), (false, true));
    let mut state = State::default();
    assert!(!state.note_host("other.exe"));
    assert!(state.note_host("SEARCHHOST.exe"));
    assert_eq!(state.pick(&config)["accent"], "clear");
    assert!(state.note_host("StartMenuExperienceHost.exe"));
    assert_eq!(state.pick(&config)["accent"], "acrylic");
    config[STATES[4].0]["accent"] = "acrylic".into();
    config[STATES[1].0]["accent"] = "blur".into();
    assert_eq!(required_scans(&config), (true, true));
}

pub(super) fn bars(config: &Value) -> Vec<(HWND, Style)> {
    unsafe {
        let mut scan = Scan {
            config,
            bars: Vec::new(),
            view: false,
        };
        let main = FindWindowW(w!("Shell_TrayWnd"), null());
        if main.is_null() {
            return vec![];
        }
        let mut h = main;
        loop {
            scan.bars.push((h, monitor(h), State::default()));
            h = FindWindowExW(
                null_mut(),
                if h == main { null_mut() } else { h },
                w!("Shell_SecondaryTrayWnd"),
                null(),
            );
            if h.is_null() {
                break;
            }
        }
        let (apps, shell) = required_scans(config);
        if apps {
            EnumWindows(Some(visit), (&raw mut scan) as isize);
        }
        if shell {
            scan_shell(&mut scan);
        }
        let saver = config[STATES[6].0]["enabled"] == true && taskbar_saving() != 0;
        scan.bars
            .into_iter()
            .map(|(h, _, mut s)| {
                s.view = scan.view;
                s.saver = saver;
                (h, Style::read(s.pick(config)))
            })
            .collect()
    }
}

#[test]
fn priorities_and_matching() {
    let mut c = defaults();
    for (k, _) in STATES {
        c[k]["enabled"] = true.into()
    }
    let mut s = State {
        start: true,
        search: true,
        view: true,
        saver: true,
        ..Default::default()
    };
    for i in [6, 5, 3] {
        assert!(std::ptr::eq(s.pick(&c), &c[STATES[i].0]));
        c[STATES[i].0]["enabled"] = false.into()
    }
    s.start = false;
    assert!(std::ptr::eq(s.pick(&c), &c[STATES[4].0]));
    s.search = false;
    s.maximized = Some(Window {
        exe: "Editor.exe".into(),
        ..Default::default()
    });
    c[STATES[2].0]["rules"]["process_name"]["editor.exe"] =
        serde_json::json!({"accent":"clear","inactive":{"accent":"blur"}});
    assert_eq!(s.pick(&c)["accent"], "blur");
    s.maximized.as_mut().unwrap().focused = true;
    assert_eq!(s.pick(&c)["accent"], "clear");
}
