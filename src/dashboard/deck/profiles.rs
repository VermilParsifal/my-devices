use super::*;

use std::collections::BTreeMap;

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Book {
    pub profiles: Vec<Profile>,
    pub pages: BTreeMap<String, [Key; 18]>,
    pub images: BTreeMap<String, Vec<u8>>,
    #[serde(skip)]
    pub movies: BTreeMap<String, Arc<media::Movie>>,
    #[serde(skip)]
    pub masks: BTreeMap<String, Arc<Vec<u8>>>,
    pub brightness: u8,
    #[serde(default)]
    pub groups: BTreeMap<String, String>,
    #[serde(default)]
    pub backgrounds: BTreeMap<String, Backdrop>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lock_image: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lock_buttons: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lock_side: String,
}
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Backdrop {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock_color: Option<[u8; 3]>,
    pub color: [u8; 3],
    pub image: String,
    pub strip: String,
    #[serde(default)]
    pub side: String,
    #[serde(default)]
    pub original: bool,
    #[serde(default)]
    pub buttons_only: bool,
    #[serde(default)]
    pub hide_cells: bool,
    #[serde(default)]
    pub cells: BTreeMap<usize, String>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub pages: Vec<String>,
}
#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub action: String,
    #[serde(default)]
    pub options: Options,
    #[serde(default)]
    pub outputs: [audio::Identity; 2],
    #[serde(default)]
    pub alternate: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_color: Option<[u8; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alternate_color: Option<[u8; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widget_color: Option<[u8; 3]>,
    #[serde(skip)]
    pub underlay: String,
    #[serde(skip)]
    pub layer: Option<(String, usize, usize)>,
    pub title: String,
    pub image: String,
    pub value: String,
    pub destination: usize,
    pub page: usize,
}
#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub input: bool,
    pub communications: bool,
    pub exact: bool,
    pub hold: bool,
    pub show_name: bool,
    pub sound_title: String,
    pub gauge: Option<monitor::Gauge>,
}
pub const ACTIONS: &[(&str, &str)] = &[
    ("", "Пусто"),
    ("hotkey", "Сочетание клавиш"),
    ("mic", "Микрофон Fifine"),
    ("mute", "Звук Windows"),
    ("brightness", "Яркость"),
    ("cursor_center", "Курсор в центр основного экрана"),
    ("display_toggle", "ТВ ↔ Все мониторы"),
    ("cursor_tv", "Блокировка курсора на ТВ"),
    ("toggle", "Переключить аудиовыход"),
    ("output_prev", "Предыдущий выход"),
    ("output_apply", "Применить аудиовыход"),
    ("output_next", "Следующий выход"),
    ("replay", "ShadowPlay · повтор"),
    ("settings", "Оверлей NVIDIA"),
    ("website", "Сайт"),
    ("open", "Программа"),
    ("soundpadplay", "Проиграть звук"),
    ("soundpadplayrand", "Случайный звук"),
    ("soundpadpause", "Пауза / продолжить"),
    ("soundpadremove", "Удалить из списка"),
    ("soundpadstop", "Остановить звук"),
    ("soundpadrecordptt", "Записать звук"),
    ("soundpadloadsoundlist", "Загрузить список"),
    ("set", "Выбрать аудиоустройство"),
    ("broadcast", "Начать / завершить эфир"),
    ("pausebroadcast", "Пауза эфира"),
    ("camera", "Камера в оверлее"),
    ("overlay", "Показать оверлей"),
    ("overlay1", "Оверлей 1"),
    ("overlay2", "Оверлей 2"),
    ("overlay3", "Оверлей 3"),
    ("gamefilter", "Вкл. / выкл. фильтры"),
    ("gamefilteredit", "Настроить фильтры"),
    ("gamefilternext", "Следующий фильтр"),
    ("fps", "Счётчик FPS"),
    ("fbcomments", "Комментарии Facebook"),
    ("ptt", "Говорить в микрофон"),
    ("nvmic", "Микрофон NVIDIA"),
    ("screenshot", "Снимок экрана"),
    ("temperature", "Температура CPU"),
    ("Cpu_Package_Power", "Мощность CPU"),
    ("PhysicalDisk", "Место на диске"),
    ("Gpu_Temperature", "Температура GPU"),
    ("Gpu_Core_Clock", "Частота GPU"),
    ("Gpu_Memory_Clock", "Частота видеопамяти"),
    ("Gpu_Memory_Utility", "Загрузка видеопамяти"),
    ("save", "ShadowPlay · сохранить"),
    ("record", "ShadowPlay · запись"),
    ("rotate", "Открыть профиль"),
    ("next", "Следующая страница"),
    ("previous", "Предыдущая страница"),
    ("cpu", "CPU"),
    ("memory", "RAM"),
    ("Cpu_Clock", "Частота CPU"),
    ("Gpu_Core_Utility", "GPU"),
    ("NetWork", "Сеть"),
    ("time", "Часы"),
    ("date", "Дата"),
    ("uptime", "Время работы ПК"),
    ("free_ram", "Свободная RAM"),
    ("rx", "Приём"),
    ("tx", "Отдача"),
    ("play", "Пуск / пауза"),
    ("prev", "Предыдущий трек"),
    ("skip", "Следующий трек"),
    ("up", "Громче"),
    ("down", "Тише"),
];
impl Key {
    pub fn label(&self) -> &str {
        ACTIONS
            .iter()
            .find(|v| v.0 == self.action)
            .map_or("Не поддерживается", |v| v.1)
    }
    pub fn text(&self) -> String {
        if !self.title.is_empty() {
            return self.title.clone();
        }
        match self.action.as_str() {
            "" => String::new(),
            "hotkey" | "soundpadplay" => self.value.clone(),
            "previous" => "◀".into(),
            "next" => "▶".into(),
            "toggle" => "Аудио".into(),
            "save" => "Повтор".into(),
            "record" => "Запись".into(),
            "mic" => "Fifine".into(),
            _ => self.label().into(),
        }
    }
}
pub fn dir() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").expect("LOCALAPPDATA")).join("my-devices/Ajazz")
}
pub fn write(path: &str, data: &[u8]) -> Result<(), String> {
    let dir = dir();
    fs::create_dir_all(&dir).map_err(err)?;
    let tmp = dir.join(format!("{path}.tmp"));
    fs::write(&tmp, data)
        .and_then(|_| fs::rename(tmp, dir.join(path)))
        .map_err(err)
}
impl Book {
    pub fn validate(&self) -> Result<(), String> {
        if self.profiles.is_empty()
            || !(1..=100).contains(&self.brightness)
            || self.profiles.iter().any(|p| {
                p.pages.is_empty() || p.pages.iter().any(|id| !self.pages.contains_key(id))
            })
        {
            return Err("Некорректный набор страниц".into());
        }
        Ok(())
    }
    pub fn load(on_bindings: impl FnOnce(&Book)) -> Result<Self, String> {
        let mut b: Self =
            serde_json::from_slice(&fs::read(dir().join("profiles.json")).map_err(err)?)
                .map_err(err)?;
        b.validate()?;
        b.merge_import();
        on_bindings(&b);
        b.prepare_media()?;
        audio::remember(&mut b);

        Ok(b)
    }
    // Only the six groups produced by the original Stream Dock importer.
    pub fn merge_import(&mut self) {
        let expected = ["backup", "sound", "stream", "web", "софт", "спотифай"];
        if self.profiles.len() < 6
            || expected.iter().enumerate().any(|(i, name)| {
                let pr = &self.profiles[i];
                pr.name != *name
                    || pr.pages.len() != 6
                    || pr
                        .pages
                        .iter()
                        .enumerate()
                        .any(|(j, id)| *id != format!("b{}", i * 6 + j))
            })
        {
            return;
        }
        let mut all = vec![];
        for (i, pr) in self.profiles.drain(..6).enumerate() {
            for id in pr.pages {
                self.groups.insert(
                    id.clone(),
                    if i == 0 {
                        "Главная".into()
                    } else {
                        pr.name.clone()
                    },
                );
                all.push(id);
            }
        }
        self.profiles.insert(
            0,
            Profile {
                name: "backup".into(),
                pages: all,
            },
        );
        for k in self
            .pages
            .values_mut()
            .flatten()
            .filter(|k| k.action == "rotate")
        {
            if k.destination < 6 {
                k.page = k.page.saturating_add(6 * k.destination);
                k.destination = 0;
            } else {
                k.destination -= 5
            }
        }
    }
    pub fn group(&self, pos: Pos) -> std::ops::Range<usize> {
        let pages = &self.profiles[pos.0].pages;
        let name = self.groups.get(&pages[pos.1]);
        let start = (0..pos.1)
            .rev()
            .find(|&i| self.groups.get(&pages[i]) != name)
            .map_or(0, |i| i + 1);
        let end = (pos.1 + 1..pages.len())
            .find(|&i| self.groups.get(&pages[i]) != name)
            .unwrap_or(pages.len());
        start..end
    }
    pub fn add_after_group(&mut self, pos: Pos) -> usize {
        let at = self.group(pos).end;
        let group = self.groups.get(&self.profiles[pos.0].pages[pos.1]).cloned();
        self.add(Some(pos.0));
        let pages = &mut self.profiles[pos.0].pages;
        let id = pages.pop().unwrap();
        if let Some(name) = group {
            self.groups.insert(id.clone(), name);
        }
        pages.insert(at, id);
        for key in self.pages.values_mut().flatten() {
            if key.action == "rotate" && key.destination == pos.0 && key.page >= at {
                key.page = key.page.saturating_add(1);
            }
        }
        at
    }
    pub fn add(&mut self, profile: Option<usize>) {
        let mut n = self.pages.len();
        while self.pages.contains_key(&n.to_string()) {
            n += 1
        }
        let id = n.to_string();
        self.pages.insert(id.clone(), Default::default());
        if let Some(i) = profile {
            self.profiles[i].pages.push(id)
        } else {
            self.profiles.push(Profile {
                name: format!("Профиль {}", self.profiles.len() + 1),
                pages: vec![id],
            })
        }
    }
    pub fn keys(&self, pos: Pos) -> &[Key; 18] {
        &self.pages[&self.profiles[pos.0].pages[pos.1]]
    }
    // A transient view for the HID worker. Share the decoded movies (and
    // their playback clocks), but never copy assignments into the lock view.
    pub(super) fn background_only(&self, pos: Pos) -> Self {
        let id = &self.profiles[pos.0].pages[pos.1];
        let mut view = Self {
            profiles: self.profiles.clone(),
            pages: BTreeMap::from([(id.clone(), Default::default())]),
            ..Default::default()
        };
        let mut bg = self.backgrounds.get(id).cloned().unwrap_or_default();
        if bg.strip == "clock" {
            bg.strip.clear();
        }
        let [buttons, side] = self.lock_sources();
        if let Some(name) = side {
            bg.side = name.clone();
            bg.strip.clear();
        }
        if let Some(name) = buttons {
            // Old page backgrounds can share a colour or sliced panorama
            // with the strip. Preserve those three tiles before replacing it.
            let mut cells = BTreeMap::new();
            if bg.side.is_empty() && bg.strip.is_empty() {
                view.backgrounds.insert(id.clone(), bg.clone());
                for i in [5, 11, 17] {
                    let image = view.visual(pos, i).image;
                    if !image.is_empty() {
                        cells.insert(i, image);
                    }
                }
            }
            bg.cells = cells;
            bg.hide_cells = false;
            bg.image = name.clone();
            bg.buttons_only = true;
        }
        for name in [&bg.image, &bg.side] {
            if let Some(movie) = self.movies.get(name) {
                view.movies.insert(name.clone(), movie.clone());
            }
        }
        view.backgrounds.insert(id.clone(), bg);
        // Include per-cell backgrounds and older sliced panoramas.
        for i in 0..18 {
            let name = view.visual(pos, i).image;
            if let Some(data) = self.images.get(&name) {
                view.images.insert(name, data.clone());
            }
        }
        view
    }
    pub fn visual(&self, pos: Pos, i: usize) -> Key {
        let mut k = self.keys(pos)[i].clone();
        let id = &self.profiles[pos.0].pages[pos.1];
        if !self.backgrounds.get(id).is_some_and(|bg| bg.original) || k.action == "soundpadplay" {
            if k.image.starts_with("vendor")
                && (monitor::supports(&k.action)
                    || stats::dynamic(&k.action)
                        && matches!(
                            k.action.as_str(),
                            "NetWork" | "clock" | "date" | "uptime" | "rx" | "tx"
                        ))
            {
                k.image.clear();
            }
            for name in [&mut k.image, &mut k.alternate] {
                if self.masks.contains_key(name) {
                    *name = format!("clear:{name}");
                }
            }
        }
        if let Some(bg) = self.backgrounds.get(id) {
            if i % 6 == 5 && !bg.strip.is_empty() {
                if bg.strip == "hidden" {
                    return Key::default();
                }
                if bg.strip == "clock" {
                    return Key {
                        action: ["clock_h", "clock_m", "date"][i / 6].into(),
                        image: format!("clock-{}", i / 6),
                        widget_color: bg.clock_color,
                        ..Default::default()
                    };
                }
                return Key {
                    image: format!("{}-{}", bg.strip, i / 6),
                    ..Default::default()
                };
            }
            if i % 6 == 5 && !bg.side.is_empty() {
                return k;
            }
            let plain = k.image.is_empty()
                && !audio_picker::handles(&k.action)
                && !matches!(k.action.as_str(),"cursor_center"|"cursor_tv"|"display_toggle")
                && !matches!(k.action.as_str(), "toggle" | "mute");
            if let Some(background) = bg.cells.get(&i).filter(|_| !bg.hide_cells) {
                if plain {
                    k.image = background.clone()
                } else {
                    k.underlay = background.clone()
                }
            } else {
                if i % 6 == 5 && bg.buttons_only {
                    return k;
                }
                let dest = if plain { &mut k.image } else { &mut k.underlay };
                if i % 6 != 5 && self.movies.contains_key(&bg.image) {
                    k.layer = Some((bg.image.clone(), i, 0));
                } else if !bg.image.is_empty() {
                    *dest = format!("{}-{i}", bg.image);
                } else if bg.color != [0; 3] {
                    *dest = format!(
                        "color{:06x}",
                        u32::from_be_bytes([0, bg.color[0], bg.color[1], bg.color[2]])
                    );
                }
            }
        }
        k
    }
    pub fn navigate(&self, pos: Pos, k: &Key) -> Option<Pos> {
        let r = self.group(pos);
        let n = r.len();
        match k.action.as_str() {
            "next" => Some((pos.0, r.start + (pos.1 - r.start + 1) % n)),
            "previous" => Some((pos.0, r.start + (pos.1 - r.start + n - 1) % n)),
            "rotate" => self
                .profiles
                .get(k.destination)
                .and_then(|p| p.pages.get(k.page))
                .map(|_| (k.destination, k.page)),
            _ => None,
        }
    }
}
