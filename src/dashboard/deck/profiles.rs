use super::*;

use std::collections::BTreeMap;

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Book {
    pub profiles: Vec<Profile>,
    pub pages: BTreeMap<String, [Key; 18]>,
    pub images: BTreeMap<String, Vec<u8>>,
    pub brightness: u8,
    pub sleep_min: u32,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub pages: Vec<String>,
}
#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub action: String,
    pub title: String,
    pub image: String,
    pub value: String,
    pub destination: usize,
    pub page: usize,
}
pub const ACTIONS: &[(&str, &str)] = &[
    ("", "Пусто"),
    ("hotkey", "Сочетание клавиш"),
    ("mic", "Микрофон Fifine"),
    ("mute", "Звук Windows"),
    ("brightness", "Яркость"),
    ("sleep", "Погасить экран"),
    ("website", "Сайт"),
    ("open", "Программа"),
    ("soundpadplay", "Soundpad по номеру"),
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
            || self.brightness > 100
            || self.profiles.iter().any(|p| {
                p.pages.is_empty() || p.pages.iter().any(|id| !self.pages.contains_key(id))
            })
        {
            return Err("Некорректный набор страниц".into());
        }
        Ok(())
    }
    pub fn load() -> Result<Self, String> {
        let b: Self = serde_json::from_slice(&fs::read(dir().join("profiles.json")).map_err(err)?)
            .map_err(err)?;
        b.validate()?;
        Ok(b)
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
    pub fn navigate(&self, pos: Pos, k: &Key) -> Option<Pos> {
        let n = self.profiles[pos.0].pages.len();
        match k.action.as_str() {
            "next" => Some((pos.0, (pos.1 + 1) % n)),
            "previous" => Some((pos.0, (pos.1 + n - 1) % n)),
            "rotate" => self
                .profiles
                .get(k.destination)
                .and_then(|p| p.pages.get(k.page))
                .map(|_| (k.destination, k.page)),
            _ => None,
        }
    }
}
