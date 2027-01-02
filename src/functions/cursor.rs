//! Desktop cursor actions. The guard lives only while the pad is connected.
use crate::monitors::cursor_layout;
use std::{
    cell::RefCell,
    ptr::{null, null_mut},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{LPARAM, LRESULT, POINT, WPARAM},
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::WindowsAndMessaging::*,
};

type Area = [i32; 4];
type Screen = (Area, bool, bool);
type Result<T> = std::result::Result<T, &'static str>;

fn contains([l, t, r, b]: Area, (x, y): (i32, i32)) -> bool {
    (l..r).contains(&x) && (t..b).contains(&y)
}
#[derive(Debug, PartialEq, Clone)]
struct Barrier {
    tv: Area,
    work: Vec<Area>,
}
impl Barrier {
    fn new(displays: &[Screen]) -> Result<Self> {
        let mut tvs = displays.iter().filter(|s| s.2);
        let tv = tvs.next().ok_or("Haier TV не подключён")?.0;
        let work: Vec<_> = displays.iter().filter(|s| !s.2).map(|s| s.0).collect();
        if tvs.next().is_some()
            || work.is_empty()
            || work
                .iter()
                .any(|a| tv[0] < a[2] && a[0] < tv[2] && tv[1] < a[3] && a[1] < tv[3])
        {
            return Err("Не удалось отделить Haier TV от рабочих экранов");
        }
        Ok(Self { tv, work })
    }
    fn redirect(&self, (x, y): (i32, i32)) -> Option<(i32, i32)> {
        if !contains(self.tv, (x, y)) {
            return None;
        }
        self.work
            .iter()
            .map(|&[l, t, r, b]| (x.clamp(l, r - 1), y.clamp(t, b - 1)))
            .min_by_key(|&(a, b)| x.abs_diff(a) as u64 + y.abs_diff(b) as u64)
    }
}
fn center_of(displays: &[Screen]) -> Result<(i32, i32)> {
    let [l, t, r, b] = displays
        .iter()
        .find(|s| s.1)
        .ok_or("Основной монитор недоступен")?
        .0;
    Ok((l + (r - l) / 2, t + (b - t) / 2))
}
fn position() -> Result<(i32, i32)> {
    let mut pos = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut pos) } == 0 {
        return Err("Нет доступа к курсору");
    }
    Ok((pos.x, pos.y))
}
fn move_to((x, y): (i32, i32)) -> Result<()> {
    if unsafe { SetCursorPos(x, y) } == 0 {
        return Err("Windows не переместила курсор");
    }
    Ok(())
}
pub fn center() -> Result<()> {
    move_to(center_of(&cursor_layout())?)
}

// Keep the callback independent of pad I/O and rendering. No input history.
thread_local! {static ACTIVE:RefCell<Option<Barrier>>=const{RefCell::new(None)};}
unsafe extern "system" fn mouse_proc(code: i32, msg: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && msg == WM_MOUSEMOVE as usize {
        let pt = unsafe { (*(data as *const MSLLHOOKSTRUCT)).pt };
        let target = ACTIVE.with(|a| a.borrow().as_ref()?.redirect((pt.x, pt.y)));
        if let Some(point) = target {
            if position() != Ok(point) {
                let _ = move_to(point);
            }
            return 1;
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, msg, data) }
}
struct Hook {
    id: u32,
    thread: thread::JoinHandle<()>,
    barrier: Barrier,
}
impl Hook {
    fn start(barrier: Barrier) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let local = barrier.clone();
        let thread = thread::Builder::new()
            .name("tv-barrier".into())
            .spawn(move || unsafe {
                ACTIVE.with(|a| *a.borrow_mut() = Some(local));
                let mut msg = std::mem::zeroed();
                PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
                let hook =
                    SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), GetModuleHandleW(null()), 0);
                if hook.is_null() {
                    return;
                }
                if tx.send(GetCurrentThreadId()).is_ok() {
                    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                        DispatchMessageW(&msg);
                    }
                }
                UnhookWindowsHookEx(hook);
            })
            .map_err(|_| "Не запустился поток блокировки")?;
        let id = rx
            .recv()
            .map_err(|_| "Windows не включила барьер курсора")?;
        Ok(Self {
            id,
            thread,
            barrier,
        })
    }
}
impl Drop for Hook {
    fn drop(&mut self) {
        unsafe {
            PostThreadMessageW(self.id, WM_QUIT, 0, 0);
        }
    }
}

#[derive(Default)]
pub struct TvLock {
    // A manual unlock lasts for this application run, even across pad reconnects.
    manually_unlocked: bool,
    available: bool,
    owned: Option<Hook>,
    flash: Option<(&'static str, Instant)>,
}
impl TvLock {
    pub fn suspend(&mut self) {
        self.owned = None;
        self.flash = None;
        self.available = false;
    }
    pub fn set_available(&mut self, available: bool) {
        if available {
            self.available = true;
        } else {
            self.suspend();
        }
    }
    fn wanted(&self) -> bool {
        self.available && !self.manually_unlocked
    }
    pub fn toggle(&mut self) -> Result<()> {
        if !self.available {
            return Err("Блокировка ТВ недоступна");
        }
        let state = if self.owned.take().is_some() {
            self.manually_unlocked = true;
            "free"
        } else {
            self.enable()?;
            self.manually_unlocked = false;
            "locked"
        };
        self.flash = Some((state, Instant::now() + Duration::from_secs(1)));
        Ok(())
    }
    fn enable(&mut self) -> Result<()> {
        let screens = cursor_layout();
        let barrier = Barrier::new(&screens)?;
        if let Some(edge) = barrier.redirect(position()?) {
            let primary = center_of(&screens)?;
            move_to(if contains(barrier.tv, primary) {
                edge
            } else {
                primary
            })?;
        }
        self.owned = Some(Hook::start(barrier)?);
        Ok(())
    }
    pub fn expire(&mut self, now: Instant) -> bool {
        self.flash.take_if(|v| now >= v.1).is_some()
    }
    pub fn feedback(&self) -> &'static str {
        self.flash.map_or("", |v| v.0)
    }
    pub fn check_layout(&mut self) {
        if !self.wanted() {
            return;
        }
        if let Some(hook) = &self.owned {
            if hook.thread.is_finished()
                || Barrier::new(&cursor_layout()).as_ref() != Ok(&hook.barrier)
            {
                self.owned = None;
                self.flash = None;
            }
        }
        // The TV may enumerate later than the USB pad during Windows startup.
        if self.owned.is_none() && self.enable().is_ok() {
            self.flash = Some(("locked", Instant::now() + Duration::from_secs(1)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn auto_lock_is_per_app_run() {
        let mut lock = TvLock::default();
        assert!(!lock.wanted());
        lock.set_available(true);
        assert!(lock.wanted());
        lock.suspend();
        assert!(!lock.wanted());
        lock.set_available(true);
        assert!(lock.wanted());
        lock.manually_unlocked = true;
        lock.suspend();
        lock.set_available(true);
        assert!(!lock.wanted());
        let mut next_run = TvLock::default();
        next_run.set_available(true);
        assert!(next_run.wanted());
    }
    #[test]
    fn haier_only() {
        let mut d = [
            ([0, 0, 2560, 1080], true, false),
            ([2560, 431, 4480, 1511], false, false),
            ([2560, -649, 4480, 431], false, false),
            ([-1280, -2160, 2560, 0], false, true),
        ];
        assert_eq!(center_of(&d), Ok((1280, 540)));
        let b = Barrier::new(&d).unwrap();
        assert_eq!(b.redirect((600, -1)), Some((600, 0)));
        assert_eq!(b.redirect((2559, -310)), Some((2560, -310)));
        for pt in [(2560, -649), (2559, 0), (3000, 440), (2560, 430)] {
            assert_eq!(b.redirect(pt), None);
        }
        assert!(Barrier::new(&d[..3]).is_err());
        d[3].0[3] = 10;
        assert!(Barrier::new(&d).is_err());
    }
}
