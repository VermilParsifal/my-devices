use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
struct Profile {
    name: String,
    device: String,
    mode: Mode,
    values: [Option<Setting>; 19],
    mirror: bool,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
enum Setting {
    Auto,
    Manual(i32),
}

impl Profile {
    fn capture(page: &CameraPage, name: String) -> Option<Self> {
        Some(Self {
            name,
            device: page.device.clone()?,
            mode: page.mode?,
            mirror: page.mirror,
            values: page.controls.map(|p| {
                p.map(|p| {
                    if p.flags == 1 {
                        Setting::Auto
                    } else {
                        Setting::Manual(p.value)
                    }
                })
            }),
        })
    }
    fn validate(&self, page: &CameraPage) -> Result<Vec<(usize, Control)>, String> {
        if page.device.as_ref() != Some(&self.device)
            || !page.modes.iter().any(|m| m.same(self.mode))
        {
            return Err("Камера или режим не совпадают с профилем".into());
        }
        let mut changes = vec![];
        // Zoom before horizontal and vertical crop.
        for i in [
            13, 10, 11, 12, 15, 16, 14, 7, 0, 1, 2, 3, 4, 5, 6, 8, 9, 17, 18,
        ] {
            let Some(target) = self.values[i] else {
                continue;
            };
            let invalid = || format!("Профиль несовместим · {}", LABELS[i]);
            let mut p = page.controls[i].ok_or_else(invalid)?;
            let old = p;
            match target {
                Setting::Auto if p.caps & 1 != 0 => p.flags = 1,
                Setting::Manual(v)
                    if p.caps & 2 != 0
                        && (p.min..=p.max).contains(&v)
                        && (i64::from(v) - i64::from(p.min)) % i64::from(p.step.max(1)) == 0 =>
                {
                    p.flags = 2;
                    p.value = v;
                }
                _ => return Err(invalid()),
            }
            if old != p {
                changes.push((i, p));
            }
        }
        Ok(changes)
    }
}
#[derive(Default)]
pub(super) struct Library {
    list: Vec<Profile>,
    name: String,
    loaded: bool,
    pending: Option<Profile>,
}
impl Library {
    pub(super) fn cancel(&mut self) {
        self.pending = None;
    }
    fn path() -> std::io::Result<PathBuf> {
        Ok(preference_path()
            .ok_or_else(|| std::io::Error::other("Нет LOCALAPPDATA"))?
            .with_file_name("kiyo-profiles.json"))
    }
    fn read(&mut self) -> std::io::Result<()> {
        let path = Self::path()?;
        if path.try_exists()? {
            self.list = serde_json::from_slice(&std::fs::read(path)?)?;
        }
        self.loaded = true;
        Ok(())
    }
    fn write(&mut self, list: Vec<Profile>) -> std::io::Result<()> {
        let path = Self::path()?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&list)?)?;
        std::fs::rename(tmp, path)?;
        self.list = list;
        Ok(())
    }
}
impl CameraPage {
    pub(super) fn apply_pending(&mut self) {
        let Some(p) = self.library.pending.take() else {
            return;
        };
        match p.validate(self) {
            Ok(changes) => {
                self.mirror = p.mirror;
                for pair in changes {
                    if self
                        .session
                        .as_ref()
                        .is_none_or(|s| s.set.send(pair).is_err())
                    {
                        self.error = Some("Камера недоступна. Проверь настройки.".into());
                        break;
                    }
                }
            }
            Err(e) => self.error = Some(e),
        }
    }
    pub(super) fn profiles(&mut self, ui: &mut Ui) {
        if !self.ready || self.device.is_none() {
            return;
        }
        if !self.library.loaded
            && let Err(e) = self.library.read()
        {
            ui.colored_label(SUN, format!("Не удалось прочитать профили · {e}"));
            return;
        }
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Профили Kiyo");
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(MUTED, "MJPEG");
                for (h, f) in [(1080, 30), (720, 60), (720, 30)] {
                    if let Some(m) = self.modes.iter().copied().find(|m| {
                        m.format == driver::MJPG
                            && m.height == h
                            && m.width == h * 16 / 9
                            && (m.fps() - f as f64).abs() < 0.01
                    }) && ui
                        .selectable_label(self.mode == Some(m), format!("{h}p{f}"))
                        .clicked()
                        && self.mode != Some(m)
                    {
                        self.mode = Some(m);
                        if self.preview {
                            self.open(ui.ctx(), true);
                            return;
                        }
                    }
                }
            });
            let mut delete = None;
            let mut apply = None;
            for (i, p) in self.library.list.iter().enumerate() {
                if self.device.as_ref() != Some(&p.device) {
                    continue;
                }
                ui.push_id(i, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(&p.name).on_hover_text(p.mode.label());
                        if ui.button("Применить").clicked() {
                            apply = Some(p.clone());
                        }
                        if ui.button("Удалить").clicked() {
                            delete = Some(i);
                        }
                    })
                });
            }
            if let Some(p) = apply {
                if let Err(e) = p.validate(self) {
                    self.error = Some(e);
                    return;
                }
                let changed = self.mode != Some(p.mode);
                self.mode = Some(p.mode);
                self.error = None;
                if changed && self.preview {
                    self.open(ui.ctx(), true);
                }
                self.library.pending = Some(p);
                if self.ready {
                    self.apply_pending();
                }
                return;
            }
            let mut list = self.library.list.clone();
            if let Some(i) = delete {
                list.remove(i);
            }
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.library.name)
                        .hint_text("Название профиля")
                        .desired_width(160.)
                        .char_limit(40),
                );
                let name = self.library.name.trim().to_owned();
                let existing = list
                    .iter()
                    .position(|p| self.device.as_ref() == Some(&p.device) && p.name == name);
                if ui
                    .add_enabled(
                        !name.is_empty() && self.mode.is_some(),
                        egui::Button::new(if existing.is_some() {
                            "Перезаписать"
                        } else {
                            "Сохранить"
                        }),
                    )
                    .clicked()
                    && let Some(p) = Profile::capture(self, name)
                {
                    if let Some(i) = existing {
                        list[i] = p;
                    } else {
                        list.push(p);
                    }
                    self.library.name.clear();
                } else if delete.is_none() {
                    return;
                }
                if let Err(e) = self.library.write(list) {
                    self.error = Some(format!("Ошибка сохранения · {e}"));
                }
            });
            ui.small("Профили привязаны к USB-пути камеры. Применяются вручную.");
        });
        ui.add_space(GUTTER);
    }
}
#[test]
fn profile_ignores_live_auto_values_and_checks_identity() {
    let m = Mode {
        width: 1280,
        height: 720,
        format: driver::MJPG,
        interval: 333333,
        index: 2,
    };
    let mut page = CameraPage {
        device: Some("first".into()),
        mode: Some(m),
        modes: vec![m],
        ..Default::default()
    };
    page.controls[7] = Some(Control {
        value: 4300,
        flags: 1,
        caps: 3,
        min: 2000,
        max: 7500,
        step: 10,
        initial: 4000,
    });
    let saved = serde_json::to_string(&Profile::capture(&page, "A".into()).unwrap()).unwrap();
    assert!(!saved.contains("4300"));
    let mut p: Profile = serde_json::from_str(&saved).unwrap();
    page.controls[7].as_mut().unwrap().flags = 2;
    assert_eq!(p.validate(&page).unwrap()[0].1.flags, 1);
    p.values[7] = Some(Setting::Manual(4301));
    assert!(p.validate(&page).is_err());
    p.values[7] = Some(Setting::Manual(4300));
    assert!(p.validate(&page).is_ok());
    page.device = Some("second".into());
    assert!(p.validate(&page).is_err());
}
