//! Use temporary single-display paths, preserving Windows' extended desktop.
use std::{
    mem::zeroed,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::Devices::Display::*;
type Path = DISPLAYCONFIG_PATH_INFO;
type Mode = DISPLAYCONFIG_MODE_INFO;
type Result<T> = std::result::Result<T, String>;
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Preset {
    All,
    Tv,
    Dell,
}
use Preset::*;
const DEVICES: [(&str, &str); 4] = [
    ("DEL40F3", "UID4353"),
    ("DEL40F3", "UID4355"),
    ("LHCFFFF", "UID4357"),
    ("HRE0030", "UID4352"),
];
const VIRTUAL: u32 = 8;
fn identify(path: &str) -> Result<usize> {
    let path = path.to_ascii_uppercase();
    let mut parts = path.split('#').skip(1);
    let model = parts.next().unwrap_or_default();
    let uid = parts
        .next()
        .unwrap_or_default()
        .rsplit('&')
        .next()
        .unwrap_or_default();
    DEVICES
        .iter()
        .position(|v| *v == (model, uid))
        .ok_or_else(|| format!("Неизвестный экран {model} · {uid}"))
}
fn device(path: &Path) -> Result<usize> {
    let mut name: DISPLAYCONFIG_TARGET_DEVICE_NAME = unsafe { zeroed() };
    name.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
        size: size_of_val(&name) as _,
        adapterId: path.targetInfo.adapterId,
        id: path.targetInfo.id,
    };
    let code = unsafe { DisplayConfigGetDeviceInfo(&mut name.header) };
    if code != 0 {
        return Err(format!("Не удалось определить монитор (Windows {code})"));
    }
    identify(&crate::devices::from_wide(&name.monitorDevicePath))
}
fn source(p: &Path) -> usize {
    let i = unsafe { p.sourceInfo.Anonymous.modeInfoIdx };
    (if p.flags & VIRTUAL != 0 { i >> 16 } else { i }) as usize
}

#[derive(Clone)]
pub struct Layout {
    paths: Vec<Path>,
    modes: Vec<Mode>,
    ids: Vec<usize>,
}
impl Layout {
    pub fn current() -> Result<Self> {
        Self::query(QDC_ONLY_ACTIVE_PATHS)
    }
    fn query(which: u32) -> Result<Self> {
        let flags = which | QDC_VIRTUAL_MODE_AWARE | QDC_VIRTUAL_REFRESH_RATE_AWARE;
        for _ in 0..4 {
            let (mut n, mut m, mut topology) = (0, 0, 0);
            let code = unsafe { GetDisplayConfigBufferSizes(flags, &mut n, &mut m) };
            if code != 0 {
                return Err(format!("Не удалось прочитать экраны (Windows {code})"));
            }
            let mut paths = vec![unsafe { zeroed() }; n as usize];
            let mut modes: Vec<Mode> = vec![unsafe { zeroed() }; m as usize];
            let code = unsafe {
                QueryDisplayConfig(
                    flags,
                    &mut n,
                    paths.as_mut_ptr(),
                    &mut m,
                    modes.as_mut_ptr(),
                    if which == QDC_DATABASE_CURRENT {
                        &mut topology
                    } else {
                        std::ptr::null_mut()
                    },
                )
            };
            if code == 122 {
                continue;
            }
            if code != 0 || n == 0 {
                return Err(format!("Схема экранов недоступна (Windows {code})"));
            }
            paths.truncate(n as usize);
            modes.truncate(m as usize);
            let ids = paths.iter().map(device).collect::<Result<Vec<_>>>()?;
            for p in &paths {
                if modes
                    .get(source(p))
                    .is_none_or(|m| m.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
                {
                    return Err("Нет параметров экрана".into());
                }
            }
            return Ok(Self { paths, modes, ids });
        }
        Err("Windows меняет конфигурацию экранов. Повторите позже".into())
    }
    fn geometry(&self) -> Vec<(usize, i32, i32, u32, u32)> {
        let mut v = self
            .paths
            .iter()
            .zip(&self.ids)
            .map(|(p, &id)| {
                let s = unsafe { self.modes[source(p)].Anonymous.sourceMode };
                (id, s.position.x, s.position.y, s.width, s.height)
            })
            .collect::<Vec<_>>();
        v.sort_unstable();
        v
    }
    fn full(&self) -> bool {
        let g = self.geometry();
        g.len() == 4
            && g.iter()
                .enumerate()
                .all(|(i, v)| v.0 == i && !g[..i].iter().any(|w| (w.1, w.2) == (v.1, v.2)))
    }
    pub fn tv(&self) -> bool {
        self.ids == [3]
    }
    fn primary(mut self) -> Result<Self> {
        if !self.full() {
            return Err("Сначала включите все четыре экрана в режиме расширения Windows".into());
        }
        let (_, x, y, _, _) = self.geometry()[2];
        for path in &self.paths {
            let pos = unsafe { &mut self.modes[source(path)].Anonymous.sourceMode.position };
            pos.x -= x;
            pos.y -= y;
        }
        Ok(self)
    }
    pub fn extended(&self, saved: Option<&Self>) -> Result<Self> {
        let full = if self.full() {
            self.clone()
        } else if let Some(s) = saved {
            s.clone()
        } else {
            Self::query(QDC_DATABASE_CURRENT)?
        };
        let full = full.primary()?;
        full.validate()?;
        Ok(full)
    }
    pub fn target(&self, preset: Preset) -> Result<Self> {
        let (id, width, height) = match preset {
            All => return Ok(self.clone()),
            Tv => (3, 3840, 2160),
            Dell => (0, 1920, 1080),
        };
        let index = self
            .ids
            .iter()
            .position(|&n| n == id)
            .ok_or("Экран не найден")?;
        let mut path = self.paths[index];
        let mut src = self.modes[source(&path)];
        let s = unsafe { &mut src.Anonymous.sourceMode };
        if (s.width, s.height) != (width, height) {
            return Err(format!(
                "Для выбранного экрана требуется режим {width}×{height}"
            ));
        }
        s.position.x = 0;
        s.position.y = 0;
        let mut modes = vec![src];
        let mut copy = |index: u32| {
            if let Some(m) = self.modes.get(index as usize) {
                modes.push(*m);
                (modes.len() - 1) as u32
            } else {
                0xffff
            }
        };
        let t = unsafe { path.targetInfo.Anonymous.modeInfoIdx };
        if path.flags & VIRTUAL != 0 {
            path.sourceInfo.Anonymous.modeInfoIdx = 0xffff;
            path.targetInfo.Anonymous.modeInfoIdx = (copy(t >> 16) << 16) | copy(t & 0xffff);
        } else {
            path.sourceInfo.Anonymous.modeInfoIdx = 0;
            path.targetInfo.Anonymous.modeInfoIdx = if t == u32::MAX { t } else { copy(t) };
        }
        Ok(Self {
            paths: vec![path],
            modes,
            ids: vec![id],
        })
    }
    fn set(&self, op: u32) -> Result<()> {
        if !crate::session::local_console() {
            return Err("Переключение доступно только за ПК".into());
        }
        for (p, &id) in self.paths.iter().zip(&self.ids) {
            if device(p)? != id {
                return Err("Изменилось подключение мониторов".into());
            }
        }
        let flags = op
            | SDC_USE_SUPPLIED_DISPLAY_CONFIG
            | SDC_VIRTUAL_MODE_AWARE
            | SDC_VIRTUAL_REFRESH_RATE_AWARE;
        let code = unsafe {
            SetDisplayConfig(
                self.paths.len() as _,
                self.paths.as_ptr(),
                self.modes.len() as _,
                self.modes.as_ptr(),
                flags,
            )
        };
        if code != 0 {
            return Err(format!("Windows отклонила схему экранов (код {code})"));
        }
        Ok(())
    }
    pub fn validate(&self) -> Result<()> {
        self.set(SDC_VALIDATE)
    }
    pub fn apply(&self, persist: bool) -> Result<()> {
        self.set(SDC_APPLY | if persist { SDC_SAVE_TO_DATABASE } else { 0 })?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if Self::current().is_ok_and(|c| self.same(&c)) {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(200));
        }
        Err("Windows не подтвердила расположение экранов".into())
    }
    pub fn same(&self, other: &Self) -> bool {
        self.geometry() == other.geometry()
    }
}

#[test]
fn dell_ports_are_distinct() {
    assert_eq!(
        identify(r"\\?\DISPLAY#DEL40F3#5&184c48ee&0&UID4353#{foo}"),
        Ok(0)
    );
    assert_eq!(
        identify(r"\\?\DISPLAY#DEL40F3#5&184c48ee&0&UID4355#{foo}"),
        Ok(1)
    );
    assert!(identify(r"\\?\DISPLAY#DEL40F3#5&184c48ee&0&UID43530#{foo}").is_err());
}
#[test]
#[ignore = "read and validate only on local four-screen desktop"]
fn live_presets_validate_only() {
    let start = Layout::current().unwrap();
    let db = Layout::query(QDC_DATABASE_CURRENT)
        .unwrap()
        .primary()
        .unwrap();
    println!("database {:?}", db.geometry());
    let full = start.extended(None).unwrap();
    for mode in [All, Tv, Dell] {
        let want = full.target(mode).unwrap();
        println!("{mode:?} {:?}", want.geometry());
        want.validate().unwrap();
        if mode != All {
            assert!(want.extended(None).unwrap().same(&full));
        }
    }
    assert!(start.same(&Layout::current().unwrap()));
}
