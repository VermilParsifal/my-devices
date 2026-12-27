use super::*;
use crate::lighting::{self, Preset, Profile, Request, Rgb, Snapshot};

const EFFECTS: [&str; 4] = ["След", "Огонь", "24 LED", "Выкл."];
type Library = [Option<Preset>; 3];
type Active = Option<(usize, [u8; 2])>;
fn path() -> std::path::PathBuf {
    config::app_dir().join("lighting.json")
}

#[derive(Default)]
pub(super) struct Editor {
    presets: [Preset; 3],
    local: Library,
    dirty: [bool; 3],
    selected: usize,
    slot: usize,
    new_names: [String; 3],
    sources: [Option<usize>; 3],
    effect: usize,
    pixel: usize,
    loaded: bool,
    connected: bool,
    test_preset: Option<usize>,
    active: Option<Active>,
    check: Option<mpsc::Receiver<Option<Active>>>,
    next_check: Option<Instant>,
    snap: Option<Snapshot>,
    pending: Option<mpsc::Receiver<Result<Snapshot, String>>>,
    saving: Option<usize>,
    skip_rgb: bool,
    skip_motors: bool,
    message: String,
    success: String,
    error: bool,
}

impl Editor {
    fn store(&mut self, i: usize) -> std::io::Result<()> {
        let mut library = self.local;
        library[i] = Some(self.presets[i]);
        std::fs::write(path(), serde_json::to_vec_pretty(&library)?)?;
        self.local = library;
        self.dirty[i] = false;
        Ok(())
    }
    fn start(&mut self, job: Request, success: String) {
        if self.pending.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.message.clear();
        self.success = success;
        self.pending = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(lighting::run(job));
        });
    }
    fn poll(&mut self, ui: &mut egui::Ui) {
        let Some(rx) = self.pending.as_ref() else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => {
                ui.ctx().request_repaint_after(Duration::from_millis(70));
                return;
            }
            Err(_) => Err("Обмен с геймпадом прерван".to_owned()),
        };
        self.pending = None;
        let saving = self.saving.take();
        self.error = result.is_err();
        match result {
            Ok(s) => {
                if self.snap.is_none() {
                    if (2..=5).contains(&s.theme) {
                        self.effect = (s.theme - 2) as usize;
                    }
                }
                for i in 0..3 {
                    if s.enabled(i) {
                        let device = s.preset(i);
                        if !self.dirty[i] && self.local[i].is_none() {
                            self.presets[i] = device
                        } else {
                            self.presets[i].inherit_motors(&device);
                        }
                    }
                }
                self.snap = Some(s);
                self.message = std::mem::take(&mut self.success);
                if let Some(i) = saving {
                    if let Err(e) = self.store(i) {
                        self.error = true;
                        self.message =
                            format!("Геймпад обновлён. Не удалось сохранить пресет на ПК: {e}");
                    }
                }
            }
            Err(e) => {
                self.snap = None;
                self.message = e;
            }
        }
    }
    pub fn test_levels(&self) -> [u8; 2] {
        if let Some(i) = self.test_preset {
            return self.presets[i].motors.map(|v| v.unwrap_or(60));
        }
        self.active.flatten().map_or([60; 2], |(_, levels)| levels)
    }
    pub fn test_controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.test_preset, None, "Авто");
            for i in 0..3 {
                ui.selectable_value(&mut self.test_preset, Some(i), format!("Пресет {}", i + 1));
            }
        });
        let source = match (self.test_preset, self.active.flatten()) {
            (Some(i), _) => format!("Пресет {}", i + 1),
            (None, Some((i, _))) => format!("Слот {}", i + 1),
            _ => "По умолчанию".into(),
        };
        let [l, r] = self.test_levels();
        ui.small(format!(
            "{source}   ·   Левый {l}%   ·   Правый {r}%   ·   0,5 с"
        ));
    }
    pub fn update(&mut self, ui: &mut egui::Ui, xinput: bool, profiles: bool) {
        if !self.loaded {
            self.loaded = true;
            self.new_names = std::array::from_fn(|i| format!("Профиль {}", i + 1));
            if let Ok(data) = std::fs::read(path()) {
                match serde_json::from_slice::<Library>(&data) {
                    Ok(lib) => {
                        self.local = lib;
                        self.presets = lib.map(Option::unwrap_or_default)
                    }
                    Err(_) => {
                        ui.colored_label(ACCENT_AMBER, "Не удалось открыть lighting.json");
                    }
                }
            }
        }
        self.poll(ui);
        if xinput != self.connected {
            self.connected = xinput;
            self.snap = None;
            self.active = None;
            self.check = None;
            self.next_check = None;
            self.error = false;
        }
        if !xinput {
            return;
        }
        if profiles && self.snap.is_none() && !self.error && self.pending.is_none() {
            self.start(Request::Read, "Профили прочитаны".into())
        }
        if let Some(rx) = &self.check {
            if let Ok(active) = rx.try_recv() {
                self.active = active;
                self.check = None;
            }
        }
        let now = Instant::now();
        if self.check.is_none()
            && self.pending.is_none()
            && self.next_check.is_none_or(|at| at <= now)
        {
            let (tx, rx) = mpsc::channel();
            self.check = Some(rx);
            self.next_check = Some(now + Duration::from_millis(1200));
            std::thread::spawn(move || {
                let _ = tx.send(lighting::active_motors().ok());
            });
        }
    }
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let xinput = self.connected;
        let busy = self.pending.is_some();
        ui.horizontal(|ui| {
            if busy {
                ui.spinner();
                ui.label("Обмен с геймпадом…");
            } else if let Some(s) = &self.snap {
                let index = self
                    .active
                    .map_or(s.active(), |v| v.map_or(3, |(slot, _)| slot));
                let slot = if index == 3 {
                    "стандартный".into()
                } else {
                    format!("слот {}", index + 1)
                };
                let effect = match s.theme {
                    2..=5 => EFFECTS[(s.theme - 2) as usize].to_owned(),
                    code => format!("Режим {code}"),
                };
                ui.colored_label(ACCENT_GREEN, format!("XInput · {slot} · {effect}"));
            } else {
                ui.weak(if xinput {
                    "XInput · нет данных"
                } else {
                    "Для записи нужен XInput"
                });
            }
            if ui
                .add_enabled(!busy, egui::Button::new("Прочитать"))
                .clicked()
            {
                self.start(Request::Read, "Профили прочитаны".into())
            }
        });
        ui.add_enabled_ui(!busy, |ui| self.controls(ui));
        if !self.message.is_empty() {
            ui.colored_label(
                if self.error {
                    ACCENT_AMBER
                } else {
                    ACCENT_GREEN
                },
                &self.message,
            );
        }
    }
    fn controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for i in 0..3 {
                let mark = if self.dirty[i] { " *" } else { "" };
                if ui
                    .selectable_label(self.selected == i, format!("Пресет {}{mark}", i + 1))
                    .clicked()
                {
                    self.selected = i;
                    self.test_preset = Some(i);
                    self.slot = i;
                    self.skip_rgb = false;
                    self.skip_motors = false;
                    self.message.clear();
                }
            }
        });
        let i = self.selected;
        let old = self.presets[i];
        ui.horizontal(|ui| {
            for (k, name) in EFFECTS.iter().enumerate() {
                ui.selectable_value(&mut self.effect, k, *name);
            }
        });
        let p = &mut self.presets[i];
        let chosen = preview(ui, p, self.effect, self.pixel);
        if let Some(j) = chosen {
            self.pixel = j
        }
        ui.push_id((i, self.effect), |ui| match self.effect {
            0 | 1 => {
                let pair = if self.effect == 0 {
                    &mut p.dynamic
                } else {
                    &mut p.fire
                };
                ui.horizontal_wrapped(|ui| {
                    color(ui, "Цвет", &mut pair[0]);
                    color(ui, "Фон", &mut pair[1]);
                });
                if self.effect == 1 {
                    ui.add(egui::Slider::new(&mut p.speed, 1..=15).text("Скорость"));
                }
            }
            2 => {
                ui.horizontal_wrapped(|ui| {
                    let j = self.pixel;
                    color(ui, &format!("LED {}", j + 1), &mut p.pixels[j]);
                    let rgb = p.pixels[j];
                    if ui
                        .button("Кольцо")
                        .on_hover_text("Залить выбранное кольцо")
                        .clicked()
                    {
                        let a = j / 12 * 12;
                        p.pixels[a..a + 12].fill(rgb)
                    }
                    if ui
                        .button("Оба")
                        .on_hover_text("Залить оба кольца")
                        .clicked()
                    {
                        p.pixels.fill(rgb)
                    }
                });
                ui.small("Нажми на точку кольца, чтобы выбрать светодиод.");
            }
            _ => {
                ui.weak("Выключение действует сразу на оба кольца.");
            }
        });
        ui.separator();
        ui.push_id(("levels", i), |ui| {
            level(ui, "Яркость", &mut p.brightness);
            for (motor, label) in p.motors.iter_mut().zip(["Левый мотор", "Правый мотор"])
            {
                let mut value = motor.unwrap_or(100);
                if level(ui, label, &mut value) {
                    *motor = Some(value);
                    self.test_preset = Some(i);
                }
            }
            if p.motors.contains(&None) {
                ui.small("Если не задать силу мотора, сохранится значение из профиля геймпада.");
            }
        });
        if *p != old {
            self.dirty[i] = true;
            self.message.clear()
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Сохранить на ПК").clicked() {
                match self.store(i) {
                    Ok(()) => {
                        self.error = false;
                        self.message = format!("Пресет {} сохранён на ПК", i + 1);
                    }
                    Err(e) => {
                        self.error = true;
                        self.message = e.to_string()
                    }
                }
            }
            if let Some(s) = &self.snap {
                if ui
                    .add_enabled(
                        s.theme != 2 + self.effect as u8,
                        egui::Button::new("Включить эффект"),
                    )
                    .on_hover_text("Сменить общий режим на геймпаде без записи цветов")
                    .clicked()
                {
                    self.start(
                        Request::Theme(2 + self.effect as u8),
                        "Общий эффект изменён".into(),
                    );
                }
            }
        });
        ui.small("Эффект общий. Яркость и сила моторов сохраняются для каждого пресета.");
        ui.separator();
        if let Some(s) = &self.snap {
            ui.horizontal_wrapped(|ui| {
                ui.label("Записать в");
                for k in 0..3 {
                    if ui
                        .selectable_value(&mut self.slot, k, format!("Слот {}", k + 1))
                        .changed()
                    {
                        self.skip_rgb = false;
                        self.skip_motors = false;
                        self.message.clear();
                    }
                }
            });
            let slot = self.slot;
            if s.enabled(slot) {
                ui.label(format!("Профиль {} · {}", slot + 1, s.name(slot)));
                let original = s.preset(slot);
                let draft = self.presets[i];
                let rgb_changed = Preset {
                    motors: original.motors,
                    ..draft.effective()
                } != original;
                let motors_changed = draft
                    .motors
                    .iter()
                    .zip(original.motors)
                    .any(|(&v, old)| v.is_some() && v != old);
                let different = rgb_changed || motors_changed;
                let mut desired = draft;
                if different {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Обновить");
                        if rgb_changed {
                            let mut yes = !self.skip_rgb;
                            ui.checkbox(&mut yes, "Подсветку");
                            self.skip_rgb = !yes;
                        }
                        if motors_changed {
                            let mut yes = !self.skip_motors;
                            ui.checkbox(&mut yes, "Вибрацию");
                            self.skip_motors = !yes;
                        }
                    });
                }
                if self.skip_rgb {
                    desired = Preset {
                        motors: draft.motors,
                        ..original
                    }
                }
                if self.skip_motors {
                    desired.motors = [None; 2]
                }
                let can_save = rgb_changed && !self.skip_rgb || motors_changed && !self.skip_motors;
                let snapshot = s.clone();
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(different, egui::Button::new("Загрузить из слота"))
                        .on_hover_text(
                            "Загрузить цвета и силу моторов. Цвета геймпада уже учитывают яркость.",
                        )
                        .clicked()
                    {
                        self.presets[i] = self.local[slot]
                            .filter(|p| {
                                Preset {
                                    motors: original.motors,
                                    ..p.effective()
                                } == original
                            })
                            .map(|p| Preset {
                                motors: original.motors,
                                ..p
                            })
                            .unwrap_or(original);
                        self.skip_rgb = false;
                        self.skip_motors = false;
                        self.dirty[i] = true;
                        self.message.clear()
                    }
                    if ui
                        .add_enabled(
                            can_save,
                            egui::Button::new(
                                RichText::new(format!("Записать в слот {}", slot + 1))
                                    .color(BG_DARK),
                            )
                            .fill(ACCENT_AMBER),
                        )
                        .clicked()
                    {
                        self.saving = Some(i);
                        self.start(
                            Request::Save(Box::new(snapshot), slot, desired),
                            format!(
                                "Слот {} обновлён и проверен. Пресет сохранён на ПК.",
                                slot + 1
                            ),
                        );
                    }
                });
            } else if s.disabled(slot) {
                ui.label("Профиль выключен. Его настройки сохранены.");
                if ui
                    .button(format!("Включить профиль {}", slot + 1))
                    .clicked()
                {
                    self.start(
                        Request::Create(Box::new(s.clone()), slot, Profile::Enable),
                        format!("Профиль {} включён", slot + 1),
                    );
                }
            } else {
                let name = &mut self.new_names[slot];
                let source = &mut self.sources[slot];
                ui.horizontal(|ui| {
                    ui.label("Имя профиля");
                    ui.add(
                        egui::TextEdit::singleline(name)
                            .char_limit(16)
                            .desired_width(180.),
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(source, None, "Стандартные настройки");
                    for k in 0..3 {
                        if s.enabled(k) {
                            ui.selectable_value(source, Some(k), format!("Копия слота {}", k + 1));
                        }
                    }
                });
                let valid_source = match *source {
                    Some(k) if s.enabled(k) => {
                        ui.small(format!(
                            "Из «{}» скопируются настройки, назначения, макросы и RGB.",
                            s.name(k)
                        ));
                        true
                    }
                    Some(_) => {
                        ui.colored_label(ACCENT_AMBER, "Выбери доступный источник.");
                        false
                    }
                    None => {
                        ui.small("Стандартные кнопки, вибрация и RGB. Без макросов.");
                        true
                    }
                };
                ui.small("Яркость и вибрацию можно записать отдельно после создания.");
                let valid_name = !name.trim().is_empty()
                    && name.trim().encode_utf16().count() <= 16
                    && !name.chars().any(char::is_control);
                if !valid_name {
                    ui.colored_label(ACCENT_AMBER, "Введи имя до 16 символов UTF-16.");
                }
                if ui
                    .add_enabled(
                        valid_name && valid_source,
                        egui::Button::new(format!("Создать профиль в слоте {}", slot + 1)),
                    )
                    .clicked()
                {
                    let profile = Profile::New {
                        name: name.trim().to_owned(),
                        source: *source,
                    };
                    self.start(
                        Request::Create(Box::new(s.clone()), slot, profile),
                        format!("Профиль в слоте {} создан и проверен", slot + 1),
                    );
                }
            }
        } else {
            if !self.connected {
                ui.weak("Переключи геймпад в XInput для записи в аппаратный профиль.");
            }
        }
    }
}

fn level(ui: &mut egui::Ui, label: &str, value: &mut u8) -> bool {
    ui.horizontal(|ui| {
        ui.add_sized([110., 23.], egui::Label::new(label));
        ui.spacing_mut().slider_width = (ui.available_width() - 72.).clamp(80., 260.);
        let response = ui.add(egui::Slider::new(value, 0..=100).suffix("%"));
        response.changed() || response.clicked()
    })
    .inner
}

fn color(ui: &mut egui::Ui, label: &str, rgb: &mut Rgb) {
    ui.label(label);
    ui.color_edit_button_srgb(rgb);
    ui.monospace(format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_motor_source() {
        let mut editor = Editor::default();
        assert_eq!(editor.test_levels(), [60, 60]);
        editor.active = Some(Some((0, [88, 88])));
        assert_eq!(editor.test_levels(), [88, 88]);
        editor.test_preset = Some(1);
        editor.presets[1].motors = [Some(40), Some(70)];
        assert_eq!(editor.test_levels(), [40, 70]);
        editor.presets[1].motors = [Some(0), None];
        assert_eq!(editor.test_levels(), [0, 60]);
        editor.active = Some(None);
        editor.test_preset = None;
        assert_eq!(editor.test_levels(), [60, 60]);
    }
}

fn preview(ui: &mut egui::Ui, p: &Preset, effect: usize, selected: usize) -> Option<usize> {
    let mut choice = None;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 116.), egui::Sense::hover());
    ui.painter().rect_filled(rect, 9., BG_DARK);
    for side in 0..2 {
        let center = rect.center() + Vec2::new((side as f32 - 0.5) * width.min(360.) * 0.5, 0.);
        ui.painter().circle_filled(center, 30., PANEL_BG);
        ui.painter().text(
            center,
            egui::Align2::CENTER_CENTER,
            if side == 0 { "L" } else { "R" },
            egui::FontId::proportional(16.),
            TEXT_DIM,
        );
        for k in 0..12 {
            let j = 12 * side + k;
            let angle = k as f32 * std::f32::consts::TAU / 12.;
            let at = center + Vec2::new(angle.sin(), -angle.cos()) * 43.;
            let rgb = match effect {
                0 => p.dynamic[(k > 2) as usize],
                1 => p.fire[(k % 4 > 1) as usize],
                2 => p.pixels[j],
                _ => [0; 3],
            };
            let [r, g, b] = p.dim(rgb);
            let mut stroke = Stroke::new(1., BORDER);
            if effect == 2 {
                let response = ui
                    .interact(
                        egui::Rect::from_center_size(at, Vec2::splat(18.)),
                        ui.scope_id().with(("led", j)),
                        egui::Sense::click(),
                    )
                    .on_hover_text(format!("LED {}", j + 1));
                if response.clicked() {
                    choice = Some(j)
                }
                if j == selected || response.hovered() {
                    stroke = Stroke::new(2., Color32::WHITE)
                }
            }
            ui.painter()
                .circle(at, 7.5, Color32::from_rgb(r, g, b), stroke);
        }
    }
    choice
}
