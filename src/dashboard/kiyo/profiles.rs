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
    #[serde(default)]
    ai: ai::Ai,
    #[serde(default)]
    cover: cover::Cover,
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
            ai: if page.shared {
                page.ai.clone()
            } else {
                Default::default()
            },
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
            cover: if page.shared {
                page.cover.clone()
            } else {
                Default::default()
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
            ai: Default::default(),
            cover: Default::default(),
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
                self.output == page.output
                    && self.effects == page.effects
                    && self.ai == page.ai
                    && self.cover == page.cover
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
            self.ai.persist(true)?;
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
struct Rename {
    index: usize,
    name: String,
    focus: bool,
}
enum EditAction {
    Save,
    Cancel,
}
#[derive(Default)]
pub(super) struct Library {
    list: Vec<Profile>,
    #[cfg(test)]
    test_path: Option<PathBuf>,
    pub(super) loaded: bool,
    pending: Option<Profile>,
    selected: Option<usize>,
    initialized: bool,
    confirm_delete: Option<usize>,
    rename: Option<Rename>,
}
impl Library {
    pub(super) fn cancel(&mut self) {
        self.pending = None;
        self.initialized = false;
        self.rename = None;
        self.confirm_delete = None;
    }
    fn path(&self) -> std::io::Result<PathBuf> {
        #[cfg(test)]
        if let Some(path) = &self.test_path {
            return Ok(path.clone());
        }
        Ok(cover::directory()?.join("profiles.json"))
    }
    fn read(&mut self) -> std::io::Result<()> {
        let path = self.path()?;
        if path.ends_with("Kiyo/profiles.json") && !path.try_exists()? {
            let legacy = path.parent().unwrap().with_file_name("kiyo-profiles.json");
            if legacy.try_exists()? {
                std::fs::create_dir_all(path.parent().unwrap())?;
                std::fs::rename(legacy, &path)?;
            }
        }
        if path.try_exists()? {
            self.list = serde_json::from_slice(&std::fs::read(path)?)?;
        }
        self.loaded = true;
        Ok(())
    }
    fn write(&mut self, list: Vec<Profile>) -> std::io::Result<()> {
        let path = self.path()?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&list)?)?;
        std::fs::rename(tmp, path)?;
        let previous = std::mem::replace(&mut self.list, list);
        if let Ok(Some(current)) = cover::Cover::read(false) {
            for p in previous {
                self.release(&p.cover, &current);
                self.release(&p.ai.background, &current);
            }
        }
        Ok(())
    }
    fn unused(&self, old: &cover::Cover, current: &cover::Cover) -> bool {
        self.loaded
            && old.id != [0; 16]
            && old.id != current.id
            && !self
                .list
                .iter()
                .any(|p| p.cover.id == old.id || p.ai.background.id == old.id)
    }
    pub(super) fn release(&self, old: &cover::Cover, current: &cover::Cover) {
        #[cfg(test)]
        if self.test_path.is_some() {
            return;
        }
        if self.unused(old, current)
            && ai::Ai::read().is_ok_and(|a| a.background.id != old.id)
            && matches!(cover::Cover::read(false), Ok(Some(c)) if c.id != old.id)
        {
            let _ = old.remove();
        }
    }
    pub(super) fn replace_cover(
        &mut self,
        current: &mut cover::Cover,
        next: cover::Cover,
    ) -> Result<(), String> {
        if !self.loaded {
            let _ = next.remove();
            return Err("Не удалось прочитать профили".into());
        }
        if let Err(e) = next.persist() {
            let _ = next.remove();
            return Err(e);
        }
        if let Some(i) = self.selected.filter(|&i| {
            self.list
                .get(i)
                .is_some_and(|p| p.output.is_some() && p.cover.id == current.id)
        }) {
            let mut list = self.list.clone();
            list[i].cover = next.clone();
            if let Err(e) = self.write(list) {
                if current.persist().is_ok() {
                    let _ = next.remove();
                } else {
                    *current = next;
                }
                return Err(format!("Не удалось обновить заставку профиля · {e}"));
            }
        } else {
            self.release(current, &next);
        }
        *current = next;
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
                    if self.session.as_ref().is_none_or(|s| !s.apply(pair)) {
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
            if let Err(e) = p.cover.persist() {
                let _ = self.effects.persist(false);
                self.error = Some(e);
                return;
            }
            if let Err(e) = p.ai.persist(false) {
                let _ = self.cover.persist();
                let _ = self.effects.persist(false);
                self.error = Some(e);
                return;
            }
            if !self.set_output(ctx, output) {
                let _ = self.ai.persist(false);
                let _ = self.cover.persist();
                if let Err(e) = self.effects.persist(false) {
                    self.error = Some(e);
                }
                return;
            }
            self.effects = p.effects.clone();
            self.library.release(&self.ai.background, &p.ai.background);
            self.ai = p.ai.clone();
            self.library.release(&self.cover, &p.cover);
            self.cover = p.cover.clone();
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
                if replace.is_none() {
                    self.library.rename = Some(Rename {
                        index,
                        name: self.library.list[index].name.clone(),
                        focus: true,
                    });
                }
            }
            Err(e) => self.error = Some(format!("Не удалось сохранить пресет · {e}")),
        }
    }

    fn add_profile(&mut self) {
        let used: std::collections::HashSet<_> = self
            .library
            .list
            .iter()
            .filter(|p| p.belongs_to(self))
            .map(|p| p.name.to_lowercase())
            .collect();
        let mut number = 1;
        while used.contains(&format!("пресет {number}")) {
            number += 1;
        }
        self.save_profile(format!("Пресет {number}"), None);
    }
    fn delete_dialog(&mut self, ctx: &Context) {
        let Some(i) = self.library.confirm_delete else {
            return;
        };
        let mut accept = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("kiyo-preset-dialog"))
            .frame(panel())
            .show(ctx, |ui| {
                ui.set_width(330.);
                ui.heading("Удалить пресет?");
                ui.label(format!("«{}»", self.library.list[i].name));
                ui.small("Текущие настройки камеры останутся без изменений.");
                ui.add_space(8.);
                ui.horizontal(|ui| {
                    cancel = ui.button("Отмена").clicked();
                    accept = ui
                        .button(RichText::new("Удалить").color(Color32::from_rgb(255, 133, 128)))
                        .clicked();
                });
            });
        if cancel || modal.should_close() {
            self.library.confirm_delete = None;
        } else if accept {
            let mut list = self.library.list.clone();
            list.remove(i);
            match self.library.write(list) {
                Ok(()) => {
                    self.library.selected = self
                        .library
                        .selected
                        .filter(|&id| id != i)
                        .map(|id| if id > i { id - 1 } else { id });
                    self.library.confirm_delete = None;
                }
                Err(e) => self.error = Some(format!("Не удалось удалить пресет · {e}")),
            }
        }
    }
    fn available_name(&self, name: &str, except: Option<usize>) -> bool {
        !name.is_empty()
            && name.to_lowercase() != "стандарт"
            && !self.library.list.iter().enumerate().any(|(i, p)| {
                Some(i) != except
                    && p.belongs_to(self)
                    && p.name.to_lowercase() == name.to_lowercase()
            })
    }
    fn inline_name(&self, ui: &mut Ui, edit: &mut Rename, width: f32) -> Option<EditAction> {
        use egui::text::{CCursor, CCursorRange};
        let mut out = egui::TextEdit::singleline(&mut edit.name)
            .char_limit(40)
            .desired_width(width)
            .min_size(vec2(width, 26.))
            .frame(
                Frame::new()
                    .fill(BACKGROUND)
                    .stroke(Stroke::new(1., SUN))
                    .corner_radius(6)
                    .inner_margin(Margin::symmetric(6, 2)),
            )
            .show(ui);
        if std::mem::take(&mut edit.focus) {
            out.response.scroll_to_me(None);
            out.response.request_focus();
            out.state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(0),
                CCursor::new(edit.name.chars().count()),
            )));
            out.state.store(ui.ctx(), out.response.id);
        }
        let name = edit.name.trim();
        let valid = self.available_name(name, Some(edit.index));
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        if !valid {
            let why = if name.is_empty() {
                "Введи название"
            } else {
                "Это название уже занято"
            };
            ui.painter().rect_stroke(
                out.response.rect,
                6.,
                Stroke::new(1., Color32::from_rgb(255, 133, 128)),
                egui::StrokeKind::Inside,
            );
            out.response.response.clone().on_hover_text(why);
            if enter {
                out.response.request_focus();
            }
        }
        let save = edit_button(ui, true, valid);
        let cancel = edit_button(ui, false, true);
        if cancel {
            Some(EditAction::Cancel)
        } else if valid && (save || enter) {
            Some(EditAction::Save)
        } else {
            None
        }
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
        if !self.library.initialized {
            for cover in self
                .library
                .list
                .iter()
                .flat_map(|p| [&p.cover, &p.ai.background])
                .chain([&self.cover, &self.ai.background])
            {
                if let Err(e) = cover.migrate() {
                    self.error = Some(format!("Не удалось перенести заставку · {e}"));
                    break;
                }
            }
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
        let mut delete = None;
        let mut add = false;
        let mut update = false;
        let mut rename = self.library.rename.take();
        let mut edit_action = None;
        ui.horizontal(|ui| {
            ui.strong("Пресет");
            let width = (ui.available_width() - if changed { 98. } else { 0. }).min(258.);
            let response = ui.add_sized(
                [width, 28.],
                egui::Button::new((
                    RichText::new(title).color(TEXT),
                    egui::Atom::grow(),
                    egui::Atom::paint(vec2(16., 1.), |_, _| {}),
                ))
                .truncate()
                .fill(SURFACE)
                .stroke(Stroke::new(1., OUTLINE))
                .corner_radius(7),
            );
            let arrow = response.rect.right_center() - vec2(14., 0.);
            ui.painter().add(egui::Shape::line(
                vec![
                    arrow - vec2(4., 2.),
                    arrow + vec2(0., 2.),
                    arrow + vec2(4., -2.),
                ],
                Stroke::new(1.6, if response.hovered() { SUN } else { MUTED }),
            ));
            let popup = egui::Popup::menu(&response)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .width(width)
                .gap(4.)
                .frame(panel().inner_margin(5).corner_radius(9));
            let popup_id = popup.get_id();
            popup.show(|ui| {
                ui.set_width(width - 12.);
                ui.spacing_mut().item_spacing = vec2(2., 2.);
                ui.spacing_mut().interact_size = vec2(24., 24.);
                let full = ui.available_width();
                if ui
                    .add_enabled(
                        standard.is_some(),
                        preset_row("Стандарт", selected.is_none() && is_default, full),
                    )
                    .on_hover_text("Настройки камеры по умолчанию, без обработки")
                    .clicked()
                {
                    apply = standard.map(|p| (p, None));
                }
                egui::ScrollArea::vertical()
                    .max_height(208.)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (i, p) in self
                            .library
                            .list
                            .iter()
                            .enumerate()
                            .filter(|(_, p)| p.belongs_to(self))
                        {
                            ui.push_id(i, |ui| {
                                ui.horizontal(|ui| {
                                    let w = ui.available_width()
                                        - 2. * (24. + ui.spacing().item_spacing.x);
                                    if let Some(edit) = rename.as_mut().filter(|e| e.index == i) {
                                        edit_action = self.inline_name(ui, edit, w);
                                        return;
                                    }
                                    if ui
                                        .add(preset_row(&p.name, selected == Some(i), w))
                                        .on_hover_text(format!("{} · {}", p.name, p.mode.label()))
                                        .clicked()
                                    {
                                        apply = Some((p.clone(), Some(i)));
                                    }
                                    if pencil(ui, &p.name) {
                                        rename = Some(Rename {
                                            index: i,
                                            name: p.name.clone(),
                                            focus: true,
                                        });
                                        ui.ctx().request_repaint();
                                    }
                                    if trash(ui, &p.name) {
                                        delete = Some(i);
                                    }
                                })
                            });
                        }
                    });
                ui.separator();
                if ui
                    .add(
                        egui::Button::new((
                            RichText::new("+  Добавить").color(SUN),
                            egui::Atom::grow(),
                        ))
                        .min_size(vec2(full, 26.))
                        .frame_when_inactive(false),
                    )
                    .clicked()
                {
                    add = true;
                }
                if apply.is_some() || delete.is_some() {
                    ui.close();
                }
            });
            if !egui::Popup::is_id_open(ui.ctx(), popup_id) || apply.is_some() || delete.is_some() {
                rename = None;
            }
            if changed {
                update = ui
                    .button("Сохранить")
                    .on_hover_text("Обновить выбранный пресет")
                    .clicked();
            }
        });
        ui.add_space(6.);
        if let Some(edit) = rename {
            match edit_action {
                Some(EditAction::Cancel) => {}
                Some(EditAction::Save) => {
                    let mut list = self.library.list.clone();
                    list[edit.index].name = edit.name.trim().to_owned();
                    if let Err(e) = self.library.write(list) {
                        self.error = Some(format!("Не удалось переименовать пресет · {e}"));
                        self.library.rename = Some(edit);
                    }
                }
                None => self.library.rename = Some(edit),
            }
        }
        if let Some((p, id)) = apply {
            self.apply_profile(ui.ctx(), p, id);
            return;
        }
        if update && let Some(i) = selected {
            self.save_profile(self.library.list[i].name.clone(), Some(i));
        }
        if add {
            self.add_profile();
            ui.ctx().request_repaint();
        } else if let Some(i) = delete {
            self.library.confirm_delete = Some(i);
            ui.ctx().request_repaint();
        } else {
            self.delete_dialog(ui.ctx());
        }
    }
}

fn preset_row(name: &str, active: bool, width: f32) -> egui::Button<'_> {
    let text = RichText::new(name).color(if active { SUN } else { TEXT });
    let button = egui::Button::new((text, egui::Atom::grow()))
        .min_size(vec2(width, 26.))
        .truncate()
        .corner_radius(6);
    if active {
        button.fill(BACKGROUND).stroke(Stroke::NONE)
    } else {
        button.frame_when_inactive(false)
    }
}
fn edit_button(ui: &mut Ui, save: bool, enabled: bool) -> bool {
    let r = ui.add_enabled(
        enabled,
        egui::Button::new("").min_size(vec2(24., 24.)).frame(false),
    );
    let hint = if save {
        "Сохранить имя · Enter"
    } else {
        "Отменить · Esc"
    };
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, hint));
    let c = r.rect.center();
    let stroke = Stroke::new(
        1.6,
        if !enabled {
            OUTLINE
        } else if r.hovered() {
            SUN
        } else if save {
            READY
        } else {
            MUTED
        },
    );
    if save {
        ui.painter().add(egui::Shape::line(
            vec![c + vec2(-5., 0.), c + vec2(-1., 4.), c + vec2(6., -4.)],
            stroke,
        ));
    } else {
        for x in [-4., 4.] {
            ui.painter()
                .line_segment([c + vec2(x, -4.), c + vec2(-x, 4.)], stroke);
        }
    }
    r.on_hover_text(hint).clicked()
}
fn pencil(ui: &mut Ui, name: &str) -> bool {
    let r = ui.add_sized([24., 24.], egui::Button::new("").frame(false));
    let hint = format!("Переименовать пресет «{name}»");
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &hint));
    let c = r.rect.center();
    let stroke = Stroke::new(1.4, if r.hovered() { SUN } else { MUTED });
    let points = [
        (-6., 6.),
        (-5., 2.),
        (3., -6.),
        (6., -3.),
        (-2., 5.),
        (-6., 6.),
    ];
    ui.painter().add(egui::Shape::line(
        points.map(|(x, y)| c + vec2(x, y)).to_vec(),
        stroke,
    ));
    ui.painter()
        .line_segment([c + vec2(1., -4.), c + vec2(4., -1.)], stroke);
    r.on_hover_text(hint).clicked()
}

fn trash(ui: &mut Ui, name: &str) -> bool {
    let r = ui.add_sized([24., 24.], egui::Button::new("").frame(false));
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
    page.ai.mode = 3;
    page.ai.quality = 2;
    page.ai.background = cover::Cover {
        id: [34; 16],
        name: "Фон.jpg".into(),
    };
    page.cover = cover::Cover {
        id: [28; 16],
        name: "Заставка.png".into(),
    };
    let profile = Profile::capture(&page, "Вечер".into()).unwrap();
    let mut legacy = serde_json::to_value(&profile).unwrap();
    legacy["ai"].as_object_mut().unwrap().remove("quality");
    let old: Profile = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(old.ai.quality, 1);
    assert_eq!(old.ai.mode, 3);
    legacy.as_object_mut().unwrap().remove("ai");
    let legacy: Profile = serde_json::from_value(legacy).unwrap();
    assert!(legacy.ai == ai::Ai::default());
    let mut saved: Profile =
        serde_json::from_slice(&serde_json::to_vec(&profile).unwrap()).unwrap();
    let mut library = Library {
        loaded: true,
        list: vec![saved.clone(), saved.clone()],
        ..Default::default()
    };
    let blank = cover::Cover::default();
    library.list.pop();
    assert!(!library.unused(&saved.ai.background, &blank));
    page.ai.mode = 0;
    assert!(!saved.matches(&page));
    page.ai = saved.ai.clone();
    assert!(!library.unused(&saved.cover, &blank));
    library.list.clear();
    assert!(!library.unused(&saved.cover, &saved.cover));
    assert!(library.unused(&saved.cover, &blank));
    assert!(saved.mode.same(hd));
    assert_eq!(saved.output, Some(13));
    page.controls[7].as_mut().unwrap().value = 4400;
    assert!(saved.matches(&page));
    page.effects = Default::default();
    assert!(!saved.matches(&page));
    page.effects = saved.effects.clone();
    page.cover = Default::default();
    assert!(!saved.matches(&page));
    page.cover = saved.cover.clone();
    assert!(saved.matches(&page));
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
    assert!(!page.available_name("СТАНДАРТ", None));
    page.library
        .list
        .push(Profile::capture(&page, "Вечер".into()).unwrap());
    assert!(!page.available_name("вечер", None));
    assert!(page.available_name("Ночь", None));
    assert!(page.available_name("вечер", Some(0)));
}

#[test]
fn trash_opens_confirmation_and_escape_keeps_profile() {
    check_preset_actions("delete", 440., false);
}

#[test]
fn pencil_opens_rename_without_applying_preset() {
    check_preset_actions("rename", 940., false);
}

#[test]
fn enter_saves_only_the_new_preset_name() {
    check_preset_actions("rename", 440., true);
}

#[test]
fn add_captures_settings_and_edits_inline() {
    check_preset_actions("add", 440., true);
    check_preset_actions("add", 940., false);
}
#[cfg(test)]
fn check_preset_actions(action: &str, width: f32, save: bool) {
    let add = action == "add";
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
    let temp = std::env::temp_dir().join(format!(
        "kiyo-edit-{}-{action}-{save}.json",
        std::process::id()
    ));
    page.library.test_path = Some(temp.clone());
    let mut p = Profile::capture(&page, "Тест".into()).unwrap();
    p.mirror = true;
    page.library.list.push(p);
    let frame = |page: &mut CameraPage, events| {
        let mut out = ctx.run_ui(
            egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 480.))),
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
                if (points[1].x - points[0].x - 12.).abs() < 0.1 && points[0].x > 220. =>
            {
                Some(points[0] + vec2(6., 4.))
            }
            _ => None,
        })
        .expect("trash icon at the right of the dropdown");
    assert!(icon.x < 325., "dropdown expanded: {icon:?}");
    let text_pos = |name: &str| {
        shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == name => Some(t.pos),
                _ => None,
            })
            .unwrap()
    };
    assert!((text_pos("Стандарт").x - text_pos("Тест").x).abs() < 3.);
    assert!(text_pos("+  Добавить").y > icon.y);
    if action != "delete" {
        if add {
            click(&mut page, text_pos("+  Добавить") + vec2(10., 6.));
            assert_eq!(page.library.selected, Some(1));
            page.library.read().unwrap();
            assert_eq!(page.library.list[1].name, "Пресет 1");
            assert!(!page.library.list[1].mirror);
        } else {
            click(&mut page, icon - vec2(26., 0.));
        }
        assert!(page.library.confirm_delete.is_none());
        assert_eq!(
            page.library.rename.as_ref().unwrap().name,
            if add { "Пресет 1" } else { "Тест" }
        );
        frame(&mut page, vec![]);
        frame(&mut page, vec![Event::Text("Новое".into())]);
        assert_eq!(page.library.rename.as_ref().unwrap().name, "Новое");
    } else {
        click(&mut page, icon);
        assert_eq!(page.library.confirm_delete, Some(0));
    }
    assert!(!page.mirror);
    frame(&mut page, vec![]);
    frame(
        &mut page,
        vec![Event::Key {
            key: if save {
                egui::Key::Enter
            } else {
                egui::Key::Escape
            },
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert!(page.library.confirm_delete.is_none());
    assert!(page.library.rename.is_none());
    if add {
        page.library.read().unwrap();
        std::fs::remove_file(temp).unwrap();
        assert_eq!(page.library.list[0].name, "Тест");
        assert_eq!(
            page.library.list[1].name,
            if save { "Новое" } else { "Пресет 1" }
        );
        assert_eq!(page.library.list.len(), 2);
        return;
    }
    if save {
        page.library.read().unwrap();
        std::fs::remove_file(temp).unwrap();
        assert_eq!(page.library.list[0].name, "Новое");
        assert!(page.library.list[0].mirror && !page.mirror);
    } else {
        assert_eq!(page.library.list[0].name, "Тест");
    }
    assert_eq!(page.library.list.len(), 1);
}
