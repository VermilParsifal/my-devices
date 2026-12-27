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
    fn standard(page: &CameraPage) -> Option<Self> {
        let preferred =
            (0..OUTPUT_MODES.len() as u32).find_map(|i| page.output_mode(i).map(|m| (i, m)));
        let (output, mode) = if page.shared {
            let (i, m) = preferred?;
            (Some(i), m)
        } else {
            (None, preferred.map(|(_, m)| m).or(page.mode)?)
        };
        Some(Self {
            name: "Стандарт".into(),
            device: page.device.clone()?,
            mode,
            output,
            effects: Default::default(),
            mirror: false,
            values: page.controls.map(|ctrl| {
                let c = ctrl?;
                if c.caps & 1 != 0 {
                    Some(Setting::Auto)
                } else if c.caps & 2 != 0 {
                    Some(Setting::Manual(c.initial))
                } else {
                    None
                }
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
#[derive(Clone, Copy)]
enum Dialog {
    Add,
    Delete(usize),
}
#[derive(Default)]
pub(super) struct Library {
    list: Vec<Profile>,
    name: String,
    pub(super) loaded: bool,
    pending: Option<Profile>,
    selected: Option<usize>,
    initialized: bool,
    dialog: Option<Dialog>,
    focus_name: bool,
}
impl Library {
    pub(super) fn cancel(&mut self) {
        self.pending = None;
        self.initialized = false;
        self.dialog = None;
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
    fn apply_profile(&mut self, ctx: &Context, p: Profile, selected: Option<usize>) {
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
            if !self.set_output(ctx, output) {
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
                self.open(ctx, true);
            }
        }
        self.library.selected = selected;
        self.library.initialized = true;
        self.library.pending = Some(p);
        if self.ready {
            self.apply_pending();
        }
    }

    fn save_profile(&mut self, name: String, replace: Option<usize>) {
        let Some(p) = Profile::capture(self, name) else {
            self.error = Some("Сначала выбери доступный режим камеры".into());
            return;
        };
        let mut list = self.library.list.clone();
        let index = replace.unwrap_or(list.len());
        if let Some(i) = replace {
            list[i] = p;
        } else {
            list.push(p);
        }
        match self.library.write(list) {
            Ok(()) => {
                self.library.selected = Some(index);
                self.library.dialog = None;
            }
            Err(e) => self.error = Some(format!("Не удалось сохранить пресет · {e}")),
        }
    }

    fn preset_dialog(&mut self, ctx: &Context) {
        let Some(dialog) = self.library.dialog else {
            return;
        };
        let mut accept = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("kiyo-preset-dialog")).show(ctx, |ui| {
            ui.set_width(330.);
            match dialog {
                Dialog::Add => {
                    ui.heading("Новый пресет");
                    ui.label("Сохранить текущие настройки камеры и изображения");
                    let entry = ui.add(
                        egui::TextEdit::singleline(&mut self.library.name)
                            .hint_text("Название пресета")
                            .char_limit(40)
                            .desired_width(ui.available_width()),
                    );
                    if std::mem::take(&mut self.library.focus_name) {
                        entry.request_focus();
                    }
                    let name = self.library.name.trim();
                    let valid = self.available_name(name);
                    if !valid && !name.is_empty() {
                        ui.colored_label(SUN, "Это название уже занято");
                    }
                    ui.add_space(8.);
                    ui.horizontal(|ui| {
                        accept = ui
                            .add_enabled(valid, egui::Button::new("Создать"))
                            .clicked()
                            || (valid
                                && entry.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                        cancel = ui.button("Отмена").clicked();
                    });
                }
                Dialog::Delete(i) => {
                    ui.heading("Удалить пресет?");
                    ui.label(format!("«{}»", self.library.list[i].name));
                    ui.small("Текущие настройки камеры останутся без изменений.");
                    ui.add_space(8.);
                    ui.horizontal(|ui| {
                        cancel = ui.button("Отмена").clicked();
                        accept = ui
                            .button(
                                RichText::new("Удалить").color(Color32::from_rgb(255, 133, 128)),
                            )
                            .clicked();
                    });
                }
            }
        });
        if cancel || modal.should_close() {
            self.library.dialog = None;
        } else if accept {
            match dialog {
                Dialog::Add => self.save_profile(self.library.name.trim().to_owned(), None),
                Dialog::Delete(i) => {
                    let mut list = self.library.list.clone();
                    list.remove(i);
                    match self.library.write(list) {
                        Ok(()) => {
                            self.library.selected = self
                                .library
                                .selected
                                .filter(|&id| id != i)
                                .map(|id| if id > i { id - 1 } else { id });
                            self.library.dialog = None;
                        }
                        Err(e) => self.error = Some(format!("Не удалось удалить пресет · {e}")),
                    }
                }
            }
        }
    }
    fn available_name(&self, name: &str) -> bool {
        !name.is_empty()
            && name.to_lowercase() != "стандарт"
            && !self
                .library
                .list
                .iter()
                .any(|p| p.belongs_to(self) && p.name.to_lowercase() == name.to_lowercase())
    }
    pub(super) fn profiles(&mut self, ui: &mut Ui) {
        if self.device.is_none() {
            return;
        }
        if !self.library.loaded
            && let Err(e) = self.library.read()
        {
            ui.colored_label(SUN, format!("Не удалось прочитать профили · {e}"));
            return;
        }
        let standard = Profile::standard(self);
        let is_default = standard.as_ref().is_some_and(|p| p.matches(self));
        if !self.library.initialized {
            self.library.selected = if is_default {
                None
            } else {
                self.library.list.iter().position(|p| p.matches(self))
            };
            self.library.initialized = true;
        }
        let selected = self
            .library
            .selected
            .filter(|&i| self.library.list.get(i).is_some_and(|p| p.belongs_to(self)));
        let changed = selected.is_some_and(|i| !self.library.list[i].matches(self));
        let title = match selected {
            Some(i) => self.library.list[i].name.as_str(),
            None if is_default => "Стандарт",
            None => "Текущие настройки",
        };
        let mut apply = None;
        let mut dialog = None;
        let mut update = false;
        ui.horizontal(|ui| {
            ui.strong("Пресет");
            let width = ui.available_width() - if changed { 98. } else { 0. };
            egui::ComboBox::from_id_salt(("kiyo-presets", self.shared))
                .width(width)
                .height(320.)
                .truncate()
                .selected_text(title)
                .show_ui(ui, |ui| {
                    if ui
                        .add_enabled(
                            standard.is_some(),
                            egui::Button::selectable(selected.is_none() && is_default, "Стандарт")
                                .min_size(vec2(ui.available_width(), 28.)),
                        )
                        .on_hover_text("Настройки камеры по умолчанию, без обработки")
                        .clicked()
                    {
                        apply = standard.map(|p| (p, None));
                    }
                    ui.separator();
                    for (i, p) in self
                        .library
                        .list
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| p.belongs_to(self))
                    {
                        ui.push_id(i, |ui| {
                            ui.horizontal(|ui| {
                                let width =
                                    (ui.available_width() - 28. - ui.spacing().item_spacing.x)
                                        .max(40.);
                                let button = egui::Button::selectable(selected == Some(i), &p.name)
                                    .truncate();
                                if ui
                                    .add_sized([width, 28.], button)
                                    .on_hover_text(format!("{} · {}", p.name, p.mode.label()))
                                    .clicked()
                                {
                                    apply = Some((p.clone(), Some(i)));
                                }
                                if trash(ui, &p.name) {
                                    dialog = Some(Dialog::Delete(i));
                                }
                            })
                        });
                    }
                    ui.separator();
                    if ui.button(RichText::new("+  Добавить").color(SUN)).clicked() {
                        dialog = Some(Dialog::Add);
                    }
                });
            if changed {
                update = ui
                    .button("Сохранить")
                    .on_hover_text("Обновить выбранный пресет")
                    .clicked();
            }
        });
        ui.add_space(6.);
        if let Some((p, id)) = apply {
            self.apply_profile(ui.ctx(), p, id);
            return;
        }
        if update && let Some(i) = selected {
            self.save_profile(self.library.list[i].name.clone(), Some(i));
        }
        if let Some(d) = dialog {
            self.library.dialog = Some(d);
            self.library.name.clear();
            self.library.focus_name = true;
            ui.ctx().request_repaint();
        } else {
            self.preset_dialog(ui.ctx());
        }
    }
}

fn trash(ui: &mut Ui, name: &str) -> bool {
    let r = ui.add_sized([28., 28.], egui::Button::new("").frame(false));
    let hint = format!("Удалить пресет «{name}»");
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &hint));
    let c = r.rect.center();
    let stroke = Stroke::new(
        1.5,
        if r.hovered() {
            Color32::from_rgb(255, 133, 128)
        } else {
            MUTED
        },
    );
    let painter = ui.painter();
    painter.rect_stroke(
        Rect::from_center_size(c + vec2(0., 1.5), vec2(10., 11.)),
        2.,
        stroke,
        egui::StrokeKind::Inside,
    );
    for (x, y, a, b) in [
        (-6., -4., 6., -4.),
        (-2., -6.5, 2., -6.5),
        (-1.5, -1., -1.5, 3.5),
        (1.5, -1., 1.5, 3.5),
    ] {
        painter.line_segment([c + vec2(x, y), c + vec2(a, b)], stroke);
    }
    r.on_hover_text(hint).clicked()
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

#[test]
fn standard_uses_supported_defaults_and_reserves_its_name() {
    let m = Mode {
        index: 0,
        width: 1280,
        height: 720,
        format: driver::MJPG,
        interval: 166667,
    };
    let mut page = CameraPage {
        device: Some("test".into()),
        modes: vec![m],
        mode: Some(m),
        shared: true,
        output: Some(13),
        mirror: true,
        effects: effects::Effects::sample(),
        ..Default::default()
    };
    page.controls[0] = Some(Control {
        caps: 2,
        flags: 2,
        min: 0,
        max: 255,
        initial: 128,
        value: 140,
        step: 1,
    });
    page.controls[7] = Some(Control {
        caps: 3,
        flags: 2,
        min: 0,
        max: 6500,
        initial: 4200,
        value: 5000,
        step: 10,
    });
    let p = Profile::standard(&page).unwrap();
    assert_eq!(p.output, Some(1));
    assert!(p.effects == Default::default() && !p.mirror);
    let changes = p.validate(&page).unwrap();
    assert!(changes.iter().any(|(id, v)| *id == 0 && v.value == 128));
    assert!(changes.iter().any(|(id, v)| *id == 7 && v.flags == 1));
    assert!(!page.available_name("СТАНДАРТ"));
    page.library
        .list
        .push(Profile::capture(&page, "Вечер".into()).unwrap());
    assert!(!page.available_name("вечер"));
    assert!(page.available_name("Ночь"));
}

#[test]
fn trash_opens_confirmation_and_escape_keeps_profile() {
    use egui::{Event, Modifiers, PointerButton};
    let ctx = Context::default();
    let m = Mode {
        index: 0,
        width: 1920,
        height: 1080,
        format: driver::MJPG,
        interval: 333333,
    };
    let mut page = CameraPage {
        device: Some("mock".into()),
        modes: vec![m],
        mode: Some(m),
        ready: true,
        ..Default::default()
    };
    page.library.loaded = true;
    let mut p = Profile::capture(&page, "Тест".into()).unwrap();
    p.mirror = true;
    page.library.list.push(p);
    let frame = |page: &mut CameraPage, events| {
        let mut out = ctx.run_ui(
            egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(440., 480.))),
                ..Default::default()
            },
            |ui| page.profiles(ui),
        );
        out.textures_delta.clear();
        out.shapes
    };
    let click = |page: &mut CameraPage, pos| {
        for pressed in [true, false] {
            frame(
                page,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
    };
    frame(&mut page, vec![]);
    click(&mut page, egui::pos2(160., 10.));
    frame(&mut page, vec![]);
    let shapes = frame(&mut page, vec![]);
    let icon = shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::LineSegment { points, .. }
                if (points[1].x - points[0].x - 12.).abs() < 0.1 && points[0].x > 340. =>
            {
                Some(points[0] + vec2(6., 4.))
            }
            _ => None,
        })
        .expect("trash icon at the right of the dropdown");
    click(&mut page, icon);
    assert!(matches!(page.library.dialog, Some(Dialog::Delete(0))));
    assert!(!page.mirror);
    frame(&mut page, vec![]);
    frame(
        &mut page,
        vec![Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert!(page.library.dialog.is_none());
    assert_eq!(page.library.list.len(), 1);
}
