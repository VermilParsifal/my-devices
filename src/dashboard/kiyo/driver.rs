#[path = "focus.rs"]
mod focus;
use eframe::egui::{Color32, Context};
use std::{
    ffi::c_void,
    ptr::null_mut,
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

// Indices match VideoProcAmpProperty, CameraControlProperty and the two KS extensions.
pub const LABELS: [&str; 19] = [
    "Яркость",
    "Контраст",
    "Оттенок",
    "Насыщенность",
    "Резкость",
    "Гамма",
    "Цвет",
    "Баланс белого",
    "Контровой свет",
    "Усиление",
    "По горизонтали",
    "По вертикали",
    "Поворот",
    "Масштаб",
    "Экспозиция",
    "Диафрагма",
    "Фокус",
    "Мерцание",
    "Слабое освещение",
];
#[repr(C)]
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Control {
    pub min: i32,
    pub max: i32,
    pub step: i32,
    pub initial: i32,
    pub caps: i32,
    pub value: i32,
    pub flags: i32,
}
#[repr(C)]
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub struct Mode {
    #[serde(skip)]
    pub index: i32,
    pub width: i32,
    pub height: i32,
    pub format: u32,
    pub interval: i64,
}
pub const MJPG: u32 = u32::from_le_bytes(*b"MJPG");
impl Mode {
    pub fn fps(self) -> f64 {
        10_000_000. / self.interval as f64
    }
    pub fn rate(self) -> String {
        let fps = self.fps();
        if (fps - fps.round()).abs() < 0.01 {
            format!("{fps:.0}")
        } else {
            format!("{fps:.3}")
        }
    }
    pub fn codec(self) -> String {
        match self.format {
            MJPG => "MJPEG".into(),
            v if v == u32::from_le_bytes(*b"H264") => "H.264".into(),
            v if v.to_le_bytes().iter().all(u8::is_ascii_graphic) => {
                String::from_utf8_lossy(&v.to_le_bytes()).into_owned()
            }
            v => format!("{v:08X}"),
        }
    }
    pub fn resolution(self) -> String {
        format!("{} × {}", self.width, self.height)
    }
    pub fn label(self) -> String {
        format!(
            "{} · {} · {} к/с",
            self.codec(),
            self.resolution(),
            self.rate()
        )
    }
    fn key(self) -> (u32, i32, i32, i64) {
        (self.format, self.width, self.height, self.interval)
    }
    pub fn same(self, other: Self) -> bool {
        self.key() == other.key()
    }
}
fn normalize(modes: &mut Vec<Mode>) {
    use std::cmp::Reverse;
    modes.retain(|m| m.width > 0 && m.height > 0 && m.interval > 0);
    modes.sort_by_key(|m| {
        (
            m.format != MJPG,
            m.format,
            Reverse((m.width, m.height)),
            m.interval,
        )
    });
    modes.dedup_by_key(|m| m.key());
}
#[test]
fn distinct_capture_modes() {
    let m = Mode {
        index: 1,
        width: 1280,
        height: 720,
        interval: 333333,
        format: MJPG,
    };
    let mut modes = vec![
        m,
        Mode { index: 4, ..m },
        Mode {
            format: u32::from_le_bytes(*b"H264"),
            ..m
        },
        Mode {
            interval: 166666,
            ..m
        },
        Mode { interval: 0, ..m },
    ];
    normalize(&mut modes);
    assert_eq!(modes.len(), 3);
    assert_eq!(modes[0].rate(), "60");
    assert_eq!(modes[1], m);
    assert_eq!(modes[2].codec(), "H.264");
}
unsafe extern "C" {
    pub fn kiyo_output() -> u32;
    pub fn kiyo_set_output(value: u32) -> i32;
    fn kiyo_open(out: *mut *mut c_void) -> i32;
    fn kiyo_close(c: *mut c_void);
    fn kiyo_modes(c: *mut c_void, modes: *mut Mode, capacity: i32) -> i32;
    fn kiyo_control(c: *mut c_void, id: i32, p: *mut Control, set: i32) -> i32;
    fn kiyo_status(c: *mut c_void) -> u32;
    fn kiyo_device(c: *mut c_void) -> *const u16;
    fn kiyo_focusing() -> bool;
    fn kiyo_unlocked() -> bool;
    fn kiyo_shared(c: *mut c_void) -> i32;
    fn kiyo_count(c: *mut c_void, count: *mut u64, age: *mut u64, mode: *mut Mode) -> i32;
    fn kiyo_start(
        c: *mut c_void,
        requested: *const Mode,
        actual: *mut Mode,
        w: *mut i32,
        h: *mut i32,
    ) -> i32;
    fn kiyo_frame(c: *mut c_void, dst: *mut u8, w: i32, h: i32) -> i32;
}
struct Camera(*mut c_void);
impl Drop for Camera {
    fn drop(&mut self) {
        unsafe { kiyo_close(self.0) }
    }
}
struct Failure {
    message: String,
    retry: bool,
}
impl Failure {
    fn final_error(text: &str) -> Self {
        Self {
            message: text.into(),
            retry: false,
        }
    }
}
impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            message,
            retry: true,
        }
    }
}
impl From<&str> for Failure {
    fn from(text: &str) -> Self {
        Self::final_error(text)
    }
}
fn check(hr: i32) -> Result<(), Failure> {
    if hr >= 0 {
        return Ok(());
    }
    let message: String = match hr as u32 {
        0xC00D7167 => "Windows требует перезагрузки для запуска Kiyo.".into(),
        0xC00D3EA3 => "Другое приложение перехватило камеру".into(),
        0x80070490 => "Kiyo не найдена. Проверь подключение USB.".into(),
        0x800705AA | 0x80070020 | 0x800700AA => {
            "Камера занята или не хватает пропускной способности USB.".into()
        }
        0x80070005 => {
            "Нет доступа. Разреши классическим приложениям использовать камеру в Windows.".into()
        }
        _ => {
            format!("Нет ответа Kiyo ({hr:08X}). Проверь USB и закрой другие приложения с камерой.")
        }
    };
    Err(Failure {
        message,
        retry: !matches!(hr as u32, 0x80070005 | 0xc00d7167),
    })
}
impl Camera {
    fn open() -> Result<Self, Failure> {
        let mut p = null_mut();
        check(unsafe { kiyo_open(&mut p) })?;
        Ok(Self(p))
    }
    fn modes(&self) -> Vec<Mode> {
        let mut modes = vec![Mode::default(); 128];
        let n = unsafe { kiyo_modes(self.0, modes.as_mut_ptr(), modes.len() as i32) };
        modes.truncate(n as usize);
        normalize(&mut modes);
        modes
    }
    fn read(&self, id: usize) -> Option<Control> {
        let mut p = Control::default();
        let hr = unsafe { kiyo_control(self.0, id as i32, &mut p, 0) };
        (hr >= 0 && p.min <= p.max && p.value >= p.min && p.value <= p.max).then_some(p)
    }
    fn start(&self, mode: Mode) -> Result<([usize; 2], Mode), Failure> {
        let (mut w, mut h) = (0, 0);
        let mut actual = Mode::default();
        check(unsafe { kiyo_start(self.0, &mode, &mut actual, &mut w, &mut h) })?;
        let width = w.min(800);
        Ok(([width as usize, (h * width / w).max(1) as usize], actual))
    }
    fn frame(&self, [w, h]: [usize; 2]) -> Result<Option<Vec<Color32>>, Failure> {
        // All native paths write opaque RGBA, the in-memory layout of egui Color32.
        const {
            assert!(size_of::<Color32>() == 4);
        }
        let mut pixels = vec![Color32::TRANSPARENT; w * h];
        let hr = unsafe { kiyo_frame(self.0, pixels.as_mut_ptr().cast(), w as i32, h as i32) };
        check(hr)?;
        Ok((hr == 0).then_some(pixels))
    }
}
pub enum Event {
    Device(String, u32),
    Ready(Vec<Mode>, [Option<Control>; 19]),
    Stream(Mode),
    Rate(f64),
    AutoValue(usize, i32),
    Updated(usize, Option<Control>, bool),
    Focusing,
    Refocused(Option<Control>, bool),
    Error(String, bool),
}
enum Command {
    Set(usize, Control),
    Refocus,
}

impl Control {
    pub fn can_refocus(self) -> bool {
        self.flags == 1 && self.caps & 3 == 3
    }
}

pub struct Session {
    _lifetime: std::sync::Arc<()>,
    set: Sender<Command>,
    pub events: Receiver<Event>,
    pub frames: Receiver<(Instant, [usize; 2], Vec<Color32>)>,
}
impl Session {
    pub fn apply(&self, (id, control): (usize, Control)) -> bool {
        self.set.send(Command::Set(id, control)).is_ok()
    }
    pub fn refocus(&self) -> bool {
        self.set.send(Command::Refocus).is_ok()
    }
    #[cfg(test)]
    pub fn new(ctx: Context, preview: Option<Mode>) -> Self {
        Self::bound(ctx, preview, None, false)
    }
    pub fn bound(
        ctx: Context,
        preview: Option<Mode>,
        expected: Option<String>,
        shared: bool,
    ) -> Self {
        let (set, commands) = mpsc::channel::<Command>();
        let (tx, events) = mpsc::channel();
        let (video, frames) = mpsc::sync_channel(1);
        let lifetime = std::sync::Arc::new(());
        let active = std::sync::Arc::downgrade(&lifetime);
        std::thread::spawn(move || {
            // A format change must wait for the previous graph to release the USB pin.
            static CAMERA: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _lock = CAMERA.lock().unwrap_or_else(|e| e.into_inner());
            if active.strong_count() == 0 {
                return;
            }
            let notify = |e| {
                let _ = tx.send(e);
                ctx.request_repaint();
            };
            let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if init.is_err() {
                notify(Event::Error(
                    "Не удалось запустить видеодрайвер".into(),
                    false,
                ));
                return;
            }
            let result = (|| -> Result<(), Failure> {
                if preview.is_some() && !unsafe { kiyo_unlocked() } {
                    return Err("Доступ к рабочему столу закрыт".into());
                }
                let c = Camera::open()?;
                let path = unsafe { windows::core::PCWSTR(kiyo_device(c.0)).to_string() }
                    .map_err(|_| "Не удалось определить камеру")?
                    .to_lowercase();
                if expected.as_ref().is_some_and(|id| id != &path) {
                    return Err(
                        "Изменился порт или камера. Останови просмотр и обнови данные.".into(),
                    );
                }
                notify(Event::Device(path, unsafe { kiyo_status(c.0) }));
                let modes = c.modes();
                let mut shared_mode = Mode::default();
                let size = if shared {
                    if active.strong_count() == 0 {
                        return Ok(());
                    }
                    check(unsafe { kiyo_shared(c.0) }).map_err(|mut e| {
                        e.message = format!("Virtual Kiyo · {}", e.message);
                        e
                    })?;
                    Some([800, 450])
                } else if let Some(m) = preview {
                    if active.strong_count() == 0 {
                        return Ok(());
                    }
                    let Some(mode) = modes.iter().find(|item| item.same(m)) else {
                        return Err("Формат больше недоступен. Обнови список.".into());
                    };
                    let (size, actual) = c.start(*mode)?;
                    notify(Event::Stream(actual));
                    Some(size)
                } else {
                    None
                };
                let mut controls = std::array::from_fn(|i| c.read(i));
                let mut busy = unsafe { kiyo_focusing() };
                if busy && let Some(p) = &mut controls[16] {
                    // Do not save the temporary manual sweep as a manual preset.
                    p.flags = 1;
                }
                notify(Event::Ready(modes, controls));
                if busy {
                    notify(Event::Focusing);
                }
                let mut last = Instant::now();
                let mut seen = 0;
                let mut measure = None;

                // Count conversion time towards the frame interval instead of adding it on top.
                let period = match preview {
                    Some(m) => Duration::from_secs_f64(
                        1.0 / if shared { 30.0 } else { m.fps().clamp(1., 30.) },
                    ),
                    None => Duration::from_secs(3600),
                };
                let mut scan = None;
                let mut startup = preview.is_some() && !shared;
                let mut first_frame = None;
                let mut poll_focus = Instant::now();
                let mut next_frame = Instant::now() + period;
                loop {
                    if (preview.is_none() || shared) && Instant::now() >= poll_focus {
                        poll_focus = Instant::now() + Duration::from_millis(150);
                        let running = unsafe { kiyo_focusing() };
                        if running != busy {
                            busy = running;
                            if busy {
                                notify(Event::Focusing);
                            } else {
                                notify(Event::Refocused(c.read(16), true));
                            }
                        }
                    }
                    let wait = if preview.is_none() {
                        Duration::from_millis(300)
                    } else {
                        next_frame.saturating_duration_since(Instant::now())
                    };
                    if preview.is_some() && !unsafe { kiyo_unlocked() } {
                        return Err("Рабочий стол заблокирован".into());
                    }
                    match commands.recv_timeout(wait) {
                        Ok(Command::Refocus) => {
                            startup = false;
                            if busy {
                                continue;
                            }
                            if shared && unsafe { kiyo_focusing() } {
                                busy = true;
                                notify(Event::Focusing);
                                continue;
                            }
                            if scan.is_none() {
                                scan = size.and_then(|_| focus::Scan::new(&c));
                                if scan.is_none() {
                                    notify(Event::Refocused(c.read(16), false));
                                }
                            }
                        }
                        Ok(Command::Set(i, mut p)) => {
                            if scan.take().is_some() {
                                notify(Event::Refocused(c.read(16), true));
                            }
                            let ok = unsafe { kiyo_control(c.0, i as i32, &mut p, 1) } >= 0;
                            let read = c.read(i);
                            let matches = read.is_some_and(|v| {
                                v.flags == p.flags && (v.flags == 1 || v.value == p.value)
                            });
                            notify(Event::Updated(i, read, ok && matches));
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if size.is_none() {
                                continue;
                            }
                            next_frame += period;
                            if next_frame <= Instant::now() {
                                next_frame = Instant::now() + period;
                            }
                            if let Some(size) = size {
                                let mut count = 0;
                                let mut age = 0;
                                let old = shared_mode;
                                let hr = unsafe {
                                    kiyo_count(c.0, &mut count, &mut age, &mut shared_mode)
                                };
                                if shared {
                                    check(hr)?;
                                    if old != shared_mode {
                                        notify(Event::Stream(shared_mode));
                                        measure = None;
                                    }
                                }
                                if hr < 0 {
                                    return Err(format!(
                                        "Ошибка декодирования H.264 ({hr:08X}). Выбери другой формат и обнови данные."
                                    ).into());
                                }
                                if count != seen {
                                    seen = count;
                                    last = Instant::now() - Duration::from_millis(age);
                                    let (start, base) = *measure.get_or_insert((last, count));
                                    let elapsed = last.duration_since(start).as_secs_f64();
                                    if elapsed >= 1.0 {
                                        notify(Event::Rate((count - base) as f64 / elapsed));
                                        measure = Some((last, count));
                                        for i in [7, 14, 16] {
                                            if let Some(p) = c.read(i).filter(|p| p.flags == 1) {
                                                notify(Event::AutoValue(i, p.value));
                                            }
                                        }
                                    }
                                    let Some(frame) = c.frame(size)? else {
                                        continue;
                                    };
                                    if startup
                                        && first_frame.get_or_insert_with(Instant::now).elapsed()
                                            >= Duration::from_millis(600)
                                    {
                                        startup = false;
                                        scan = focus::Scan::new(&c);
                                        if scan.is_some() {
                                            notify(Event::Focusing);
                                        }
                                    }
                                    if let Some(ok) =
                                        scan.as_mut().and_then(|s| s.advance(&frame, size, last))
                                    {
                                        scan = None;
                                        notify(Event::Refocused(c.read(16), ok));
                                    }
                                    if video.try_send((last, size, frame)).is_ok() {
                                        // Zero delay schedules two egui passes. Video only needs one.
                                        ctx.request_repaint_after(Duration::from_millis(1));
                                    }
                                } else if last.elapsed() > Duration::from_secs(5) {
                                    return Err(Failure {
                                        message: "Нет кадров. Проверь, свободна ли камера.".into(),
                                        retry: true,
                                    });
                                }
                            }
                        }
                    }
                }
                Ok(())
            })();
            unsafe { CoUninitialize() };
            if let Err(e) = result {
                notify(Event::Error(e.message, e.retry))
            }
        });
        Self {
            _lifetime: lifetime,
            set,
            events,
            frames,
        }
    }
}

#[test]
#[ignore = "requires a connected Kiyo and permission to start video"]
fn live_preview() {
    let session = Session::new(Context::default(), None);
    let Ok(Event::Device(identity, _)) = session.events.recv_timeout(Duration::from_secs(6)) else {
        panic!("no device")
    };
    let Event::Ready(modes, controls) =
        session.events.recv_timeout(Duration::from_secs(6)).unwrap()
    else {
        panic!("camera unavailable")
    };
    assert!(controls.iter().flatten().next().is_some());
    drop(session);
    for format in [
        MJPG,
        u32::from_le_bytes(*b"YUY2"),
        u32::from_le_bytes(*b"H264"),
    ] {
        let Some(&m) = modes
            .iter()
            .find(|m| m.width == 1280 && m.height == 720 && m.format == format)
        else {
            assert_ne!(format, MJPG);
            continue;
        };
        let preview = Session::bound(Context::default(), Some(m), Some(identity.clone()), false);
        assert!(matches!(
            preview.events.recv_timeout(Duration::from_secs(6)),
            Ok(Event::Device(id,_)) if id==identity
        ));
        assert!(matches!(
            preview.events.recv_timeout(Duration::from_secs(6)),
            Ok(Event::Stream(actual)) if actual.same(m)
        ));
        let (_, size, data) = preview.frames.recv_timeout(Duration::from_secs(6)).unwrap();
        assert_eq!(size, [800, 450]);
        assert_eq!(data.len(), 800 * 450);
        assert!(data.iter().all(|p| p.a() == 255));
        assert!(matches!(
            preview.events.recv_timeout(Duration::from_secs(5)),
            Ok(Event::Ready(..))
        ));
        let rate = loop {
            match preview.events.recv_timeout(Duration::from_secs(5)).unwrap() {
                Event::Focusing => continue,
                Event::Rate(rate) => break rate,
                _ => panic!("missing FPS"),
            }
        };
        println!("{} measured {rate:.1}", m.label());
        assert!(rate > 0.);
        let Session { set, events, .. } = preview;
        drop(set);
        loop {
            match events.recv_timeout(Duration::from_secs(5)) {
                Ok(Event::AutoValue(..) | Event::Focusing | Event::Refocused(..)) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                _ => panic!("stream did not close cleanly"),
            }
        }
    }
}

#[test]
#[ignore = "requires the installed virtual camera and permission to start video"]
fn shared_preview() {
    let m = Mode {
        width: 1920,
        height: 1080,
        format: MJPG,
        interval: 333333,
        index: 0,
    };
    let s = Session::bound(Context::default(), Some(m), None, true);
    let frame = s.frames.recv_timeout(Duration::from_secs(8));
    let mut actual = None;
    for e in s.events.try_iter() {
        match e {
            Event::Stream(m) => actual = Some(m),
            Event::Error(e, _) => panic!("{e}"),
            _ => (),
        }
    }
    assert_eq!(frame.unwrap().1, [800, 450]);
    println!("shared {:?}", actual);
    assert_eq!(actual.unwrap().codec(), "NV12");
}

#[test]
fn refocus_requires_auto_and_manual_support() {
    for caps in 0..=3 {
        for flags in [1, 2] {
            let focus = Control {
                caps,
                flags,
                ..Default::default()
            };
            assert_eq!(focus.can_refocus(), caps == 3 && flags == 1);
        }
    }
}

#[test]
#[ignore = "requires permission to start Kiyo and restart active autofocus"]
fn restart_active_autofocus() {
    let m = Mode {
        width: 1920,
        height: 1080,
        format: MJPG,
        interval: 333333,
        index: 0,
    };
    let session = Session::bound(Context::default(), Some(m), None, true);
    let wait = Duration::from_secs(12);
    session.frames.recv_timeout(wait).expect("no preview");
    let initial = session
        .events
        .try_iter()
        .find_map(|e| match e {
            Event::Ready(_, p) => p[16],
            _ => None,
        })
        .expect("focus unavailable");
    println!("initial {initial:?}");
    assert!(initial.can_refocus());
    wait_for_startup_focus(&session);
    assert!(session.refocus());
    let start = Instant::now();
    loop {
        assert!(start.elapsed() < wait);
        if let Event::Refocused(p, ok) = session.events.recv_timeout(wait).unwrap() {
            println!("restored {p:?}");
            assert!(ok && p.unwrap().flags == 1);
            break;
        }
    }
    for _ in 0..2 {
        let start = Instant::now();
        loop {
            assert!(start.elapsed() < wait);
            if let Event::AutoValue(16, value) = session.events.recv_timeout(wait).unwrap() {
                println!("auto lens {value}");
                break;
            }
        }
    }
}

#[cfg(test)]
fn wait_for_startup_focus(session: &Session) {
    let start = Instant::now();
    let mut started = false;
    loop {
        assert!(start.elapsed() < Duration::from_secs(15));
        match session.events.recv_timeout(Duration::from_secs(6)).unwrap() {
            Event::Focusing => {
                assert!(!started);
                started = true;
            }
            Event::Refocused(p, ok) => {
                println!("startup {:?} auto {:?}, verified {ok}", start.elapsed(), p);
                assert!(started && ok && p.is_some_and(|p| p.flags == 1));
                break;
            }
            Event::Error(e, _) => panic!("{e}"),
            _ => (),
        }
    }
}

#[test]
#[ignore = "requires Kiyo in auto mode, installed Virtual Kiyo and permission for two streams in sequence"]
fn kiyo_startup_focus() {
    for shared in [false, true] {
        let mode = Mode {
            width: 1920,
            height: 1080,
            format: MJPG,
            interval: 333333,
            index: 0,
        };
        println!("shared {shared}");
        let session = Session::bound(Context::default(), Some(mode), None, shared);
        wait_for_startup_focus(&session);
        drop(session);
    }
}
