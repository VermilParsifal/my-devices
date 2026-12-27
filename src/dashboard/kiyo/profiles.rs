use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
struct Profile {
    name: String,
    device: String,
    mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output: Option<u32>,
    #[serde(default)]
    effects: effects::Effects,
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
            mode: if page.shared {
                page.output_mode(page.output?)?
            } else {
                page.mode?
            },
            output: if page.shared {
                Some(page.output?)
            } else {
                None
            },
            effects: if page.shared {
                page.effects.clone()
            } else {
                Default::default()
            },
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
    fn belongs_to(&self, page: &CameraPage) -> bool {
        page.device.as_ref() == Some(&self.device) && self.output.is_some() == page.shared
    }

    fn matches(&self, page: &CameraPage) -> bool {
        self.belongs_to(page)
            && self.mirror == page.mirror
            && (if page.shared {
                self.output == page.output && self.effects == page.effects
            } else {
                page.mode.is_some_and(|m| m.same(self.mode))
            })
            && self
                .values
                .iter()
                .zip(page.controls)
                .all(|(setting, current)| match setting {
                    None => true,
                    Some(Setting::Auto) => current.is_some_and(|c| c.flags == 1),
                    Some(Setting::Manual(value)) => {
                        current.is_some_and(|c| c.flags == 2 && c.value == *value)
                    }
                })
    }

    fn validate(&self, page: &CameraPage) -> Result<Vec<(usize, Control)>, String> {
        if !self.belongs_to(page)
            || !page.modes.iter().any(|m| m.same(self.mode))
            || self
                .output
                .is_some_and(|v| page.output_mode(v).is_none_or(|m| !m.same(self.mode)))
        {
            return Err("Камера или режим не совпадают с профилем".into());
        }
        if page.shared {
            self.effects.persist(true)?;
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
    pub(super) loaded: bool,
    pending: Option<Profile>,
    manage: bool,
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
            let any = self.library.list.iter().any(|p| p.belongs_to(self));
            ui.horizontal_wrapped(|ui| {
                ui.heading(if self.shared {
                    "Пресеты Virtual Kiyo"
                } else {
                    "Профили Kiyo"
                });
                if any {
                    ui.toggle_value(&mut self.library.manage, "Управление");
                }
            });
            if !self.shared {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(MUTED, "MJPEG");
                    for (i, (h, f)) in OUTPUT_MODES.into_iter().enumerate() {
                        if let Some(m) = self.output_mode(i as u32)
                            && ui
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
            }
            let mut delete = None;
            let mut apply = None;
            if any {
                ui.add_space(4.);
                ui.horizontal_wrapped(|ui| {
                    for (i, p) in self
                        .library
                        .list
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| p.belongs_to(self))
                    {
                        ui.push_id(i, |ui| {
                            if ui
                                .selectable_label(p.matches(self), &p.name)
                                .on_hover_text(p.mode.label())
                                .clicked()
                            {
                                apply = Some(p.clone());
                            }
                            if self.library.manage && ui.small_button("Удалить").clicked() {
                                delete = Some(i);
                            }
                        });
                    }
                });
                ui.add_space(4.);
            }
            if let Some(p) = apply {
                if let Err(e) = p.validate(self) {
                    self.error = Some(e);
                    return;
                }
                self.error = None;
                if let Some(output) = p.output {
                    if let Err(e) = p.effects.persist(false) {
                        self.error = Some(e);
                        return;
                    }
                    if !self.set_output(ui.ctx(), output) {
                        if let Err(e) = self.effects.persist(false) {
                            self.error = Some(e);
                        }
                        return;
                    }
                    self.effects = p.effects.clone();
                } else {
                    let changed = self.mode.is_none_or(|m| !m.same(p.mode));
                    self.mode = self.modes.iter().copied().find(|m| m.same(p.mode));
                    if changed && self.preview {
                        self.open(ui.ctx(), true);
                    }
                }
                self.library.name.clone_from(&p.name);
                self.library.pending = Some(p);
                if self.ready {
                    self.apply_pending();
                }
                return;
            }
            let mut save = None;
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.library.name)
                        .hint_text("Название пресета")
                        .desired_width(180.)
                        .char_limit(40),
                );
                let name = self.library.name.trim();
                let existing = self
                    .library
                    .list
                    .iter()
                    .position(|p| p.belongs_to(self) && p.name == name);
                let supported = if self.shared {
                    self.output.and_then(|v| self.output_mode(v)).is_some()
                } else {
                    self.mode.is_some()
                };
                if ui
                    .add_enabled(
                        !name.is_empty() && supported,
                        egui::Button::new(if existing.is_some() {
                            "Перезаписать"
                        } else {
                            "Сохранить"
                        }),
                    )
                    .clicked()
                {
                    save = Profile::capture(self, name.to_owned()).map(|p| (existing, p));
                }
                if !name.is_empty() && ui.small_button("Новый").clicked() {
                    self.library.name.clear();
                }
            });
            if delete.is_some() || save.is_some() {
                let mut list = self.library.list.clone();
                if let Some(i) = delete {
                    list.remove(i);
                } else if let Some((existing, p)) = save {
                    if let Some(i) = existing {
                        list[i] = p;
                    } else {
                        list.push(p);
                    }
                }
                match self.library.write(list) {
                    Ok(()) => self.library.name.clear(),
                    Err(e) => self.error = Some(format!("Ошибка сохранения · {e}")),
                }
            }
            ui.small(if self.shared {
                "Нажми на пресет, чтобы применить режим, фильтры и настройки камеры."
            } else {
                "Профили привязаны к USB-пути камеры. Для применения нажми на название."
            });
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
    assert!(!saved.contains("output"));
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

#[test]
fn virtual_preset_restores_output_filters_and_auto_controls() {
    let hd = Mode {
        width: 1280,
        height: 720,
        interval: 166666,
        format: driver::MJPG,
        index: 1,
    };
    let full = Mode {
        width: 1920,
        height: 1080,
        interval: 333333,
        ..hd
    };
    let mut page = CameraPage {
        device: Some("kiyo".into()),
        shared: true,
        output: Some(1 | 4 | 8),
        mode: Some(full),
        modes: vec![full, hd],
        mirror: true,
        ..Default::default()
    };
    page.controls[7] = Some(Control {
        flags: 1,
        caps: 3,
        value: 4200,
        ..Default::default()
    });
    page.effects = effects::Effects::sample();
    let profile = Profile::capture(&page, "Вечер".into()).unwrap();
    let mut saved: Profile =
        serde_json::from_slice(&serde_json::to_vec(&profile).unwrap()).unwrap();
    assert!(saved.mode.same(hd));
    assert_eq!(saved.output, Some(13));
    page.controls[7].as_mut().unwrap().value = 4400;
    assert!(saved.matches(&page));
    page.effects = Default::default();
    assert!(!saved.matches(&page));
    page.effects = saved.effects.clone();
    page.output = Some(0);
    assert!(!saved.matches(&page));
    assert!(saved.validate(&page).unwrap().is_empty());
    page.shared = false;
    assert!(saved.validate(&page).is_err());
    page.shared = true;
    for invalid in [0, 3, 17] {
        saved.output = Some(invalid);
        assert!(saved.validate(&page).is_err());
    }
    saved.output = Some(13);
    page.modes.pop();
    assert!(saved.validate(&page).is_err());
}

#[test]
fn virtual_preset_switch_sends_only_changed_controls() {
    let m = Mode {
        width: 1920,
        height: 1080,
        interval: 333333,
        format: driver::MJPG,
        index: 0,
    };
    let mut page = CameraPage {
        device: Some("kiyo".into()),
        shared: true,
        output: Some(0),
        mode: Some(m),
        modes: vec![m],
        ..Default::default()
    };
    page.controls[0] = Some(Control {
        value: 90,
        flags: 2,
        caps: 2,
        min: 0,
        max: 255,
        step: 1,
        ..Default::default()
    });
    let night = Profile::capture(&page, "Ночь".into()).unwrap();
    page.controls[0].as_mut().unwrap().value = 140;
    let day = Profile::capture(&page, "День".into()).unwrap();
    for profile in [night, day] {
        let changes = profile.validate(&page).unwrap();
        assert_eq!(changes.len(), 1);
        for (i, setting) in changes {
            page.controls[i] = Some(setting);
        }
        assert!(profile.matches(&page));
    }
}
