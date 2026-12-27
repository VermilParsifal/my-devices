use eframe::egui::Context;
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
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub struct Mode {
    pub index: i32,
    pub width: i32,
    pub height: i32,
    pub fps: i32,
    mjpeg: i32,
}
impl Mode {
    pub fn label(self) -> String {
        format!("{} × {}  ·  {} к/с", self.width, self.height, self.fps)
    }
}
unsafe extern "C" {
    fn kiyo_open(out: *mut *mut c_void) -> i32;
    fn kiyo_close(c: *mut c_void);
    fn kiyo_modes(c: *mut c_void, modes: *mut Mode, capacity: i32) -> i32;
    fn kiyo_control(c: *mut c_void, id: i32, p: *mut Control, set: i32) -> i32;
    fn kiyo_start(c: *mut c_void, index: i32, w: *mut i32, h: *mut i32) -> i32;
    fn kiyo_frame(c: *mut c_void, dst: *mut u8, w: i32, h: i32) -> i32;
}
struct Camera(*mut c_void);
impl Drop for Camera {
    fn drop(&mut self) {
        unsafe { kiyo_close(self.0) }
    }
}
fn check(hr: i32) -> Result<(), String> {
    if hr >= 0 {
        return Ok(());
    }
    Err(match hr as u32 {
        0x80070490 => "Kiyo не найдена. Проверь подключение USB.".into(),
        0x80070005 => {
            "Нет доступа. Разреши классическим приложениям использовать камеру в Windows.".into()
        }
        _ => {
            format!("Нет ответа Kiyo ({hr:08X}). Проверь USB и закрой другие приложения с камерой.")
        }
    })
}
impl Camera {
    fn open() -> Result<Self, String> {
        let mut p = null_mut();
        check(unsafe { kiyo_open(&mut p) })?;
        Ok(Self(p))
    }
    fn modes(&self) -> Vec<Mode> {
        let mut modes = vec![Mode::default(); 128];
        let n = unsafe { kiyo_modes(self.0, modes.as_mut_ptr(), modes.len() as i32) };
        modes.truncate(n as usize);
        modes.retain(|m| m.width > 0 && m.height > 0 && m.fps > 0);
        modes.sort_by_key(|m| std::cmp::Reverse((m.width, m.height, m.fps, m.mjpeg)));
        modes.dedup_by_key(|m| (m.width, m.height, m.fps));
        modes
    }
    fn read(&self, id: usize) -> Option<Control> {
        let mut p = Control::default();
        let hr = unsafe { kiyo_control(self.0, id as i32, &mut p, 0) };
        (hr >= 0 && p.min <= p.max && p.value >= p.min && p.value <= p.max).then_some(p)
    }
    fn start(&self, index: i32) -> Result<[usize; 2], String> {
        let (mut w, mut h) = (0, 0);
        check(unsafe { kiyo_start(self.0, index, &mut w, &mut h) })?;
        let width = w.min(800);
        Ok([width as usize, (h * width / w).max(1) as usize])
    }
    fn frame(&self, [w, h]: [usize; 2]) -> Result<Option<Vec<u8>>, String> {
        let mut pixels = vec![0; w * h * 4];
        let hr = unsafe { kiyo_frame(self.0, pixels.as_mut_ptr(), w as i32, h as i32) };
        check(hr)?;
        Ok((hr == 0).then_some(pixels))
    }
}
pub enum Event {
    Ready(Vec<Mode>, [Option<Control>; 19]),
    Updated(usize, Option<Control>, bool),
    Error(String),
}
pub struct Session {
    _lifetime: std::sync::Arc<()>,
    pub set: Sender<(usize, Control)>,
    pub events: Receiver<Event>,
    pub frames: Receiver<([usize; 2], Vec<u8>)>,
}
impl Session {
    pub fn new(ctx: Context, preview: Option<Mode>) -> Self {
        let (set, commands) = mpsc::channel::<(usize, Control)>();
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
                notify(Event::Error("Не удалось запустить видеодрайвер".into()));
                return;
            }
            let result = (|| -> Result<(), String> {
                let c = Camera::open()?;
                let modes = c.modes();
                let size = if let Some(m) = preview {
                    if active.strong_count() == 0 {
                        return Ok(());
                    }
                    if !modes.contains(&m) {
                        return Err("Формат больше недоступен. Обнови список.".into());
                    }
                    Some(c.start(m.index)?)
                } else {
                    None
                };
                notify(Event::Ready(modes, std::array::from_fn(|i| c.read(i))));
                let mut last = Instant::now();
                loop {
                    let wait = if let Some(m) = preview {
                        Duration::from_millis(1000 / m.fps.clamp(1, 30) as u64)
                    } else {
                        Duration::from_secs(3600)
                    };
                    match commands.recv_timeout(wait) {
                        Ok((i, mut p)) => {
                            let ok = unsafe { kiyo_control(c.0, i as i32, &mut p, 1) } >= 0;
                            let read = c.read(i);
                            let matches = read.is_some_and(|v| {
                                v.flags == p.flags && (v.flags == 1 || v.value == p.value)
                            });
                            notify(Event::Updated(i, read, ok && matches));
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if let Some(size) = size {
                                if let Some(frame) = c.frame(size)? {
                                    last = Instant::now();
                                    if video.try_send((size, frame)).is_ok() {
                                        ctx.request_repaint();
                                    }
                                } else if last.elapsed() > Duration::from_secs(5) {
                                    return Err("Нет кадров. Проверь, свободна ли камера.".into());
                                }
                            }
                        }
                    }
                }
                Ok(())
            })();
            unsafe { CoUninitialize() };
            if let Err(e) = result {
                notify(Event::Error(e))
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
    let Event::Ready(modes, controls) =
        session.events.recv_timeout(Duration::from_secs(6)).unwrap()
    else {
        panic!("camera unavailable")
    };
    assert!(controls.iter().flatten().next().is_some());
    let m = modes
        .into_iter()
        .find(|m| m.width == 1280 && m.height == 720 && m.fps == 60)
        .unwrap();
    drop(session);
    let preview = Session::new(Context::default(), Some(m));
    assert!(matches!(
        preview.events.recv_timeout(Duration::from_secs(6)),
        Ok(Event::Ready(..))
    ));
    let (size, data) = preview.frames.recv_timeout(Duration::from_secs(6)).unwrap();
    assert_eq!(size, [800, 450]);
    assert_eq!(data.len(), 800 * 450 * 4);
    let Session { set, events, .. } = preview;
    drop(set);
    assert!(matches!(
        events.recv_timeout(Duration::from_secs(5)),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
}
