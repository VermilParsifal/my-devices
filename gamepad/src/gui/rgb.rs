use super::*;
use crate::lighting::{self, Preset, Profile, Request, Rgb, Snapshot};

const EFFECTS: [&str; 4] = ["След", "Огонь", "24 LED", "Выкл."];
type Library = [Option<Preset>; 3];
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
    snap: Option<Snapshot>,
    pending: Option<mpsc::Receiver<Result<Snapshot, String>>>,
    message: String,
    success: String,
    error: bool,
}

impl Editor {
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
        self.error = result.is_err();
        match result {
            Ok(s) => {
                if self.snap.is_none() {
                    self.effect = (s.theme - 2) as usize;
                }
                for i in 0..3 {
                    if !self.dirty[i] && self.local[i].is_none() && s.enabled(i) {
                        self.presets[i] = s.preset(i)
                    }
                }
                self.snap = Some(s);
                self.message = std::mem::take(&mut self.success);
            }
            Err(e) => {
                self.snap = None;
                self.message = e;
            }
        }
    }
    pub fn show(&mut self, ui: &mut egui::Ui, xinput: bool) {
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
            if xinput {
                self.start(Request::Read, "Профили прочитаны".into())
            }
        }
        let busy = self.pending.is_some();
        ui.horizontal(|ui| {
            if busy {
                ui.spinner();
                ui.label("Обмен с геймпадом…");
            } else if let Some(s) = &self.snap {
                let slot = if s.active() == 3 {
                    "стандартный".into()
                } else {
                    format!("слот {}", s.active() + 1)
                };
                ui.colored_label(
                    ACCENT_GREEN,
                    format!("XInput · {slot} · {}", EFFECTS[(s.theme - 2) as usize]),
                );
            } else {
                ui.weak("Для записи нужен XInput");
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
                    self.slot = i;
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
        if *p != old {
            self.dirty[i] = true;
            self.message.clear()
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Сохранить на ПК").clicked() {
                let mut library = self.local;
                library[i] = Some(self.presets[i]);
                match std::fs::write(path(), serde_json::to_vec_pretty(&library).unwrap()) {
                    Ok(()) => {
                        self.local = library;
                        self.dirty[i] = false;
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
        ui.small("Эффект общий. В пресете хранятся цвета трёх режимов и скорость огня.");
        ui.separator();
        if let Some(s) = &self.snap {
            ui.horizontal_wrapped(|ui| {
                ui.label("Записать в");
                for k in 0..3 {
                    ui.selectable_value(&mut self.slot, k, format!("Слот {}", k + 1));
                }
            });
            let slot = self.slot;
            if s.enabled(slot) {
                ui.label(format!("Профиль {} · {}", slot + 1, s.name(slot)));
                let original = s.preset(slot);
                let different = original != self.presets[i];
                let snapshot = s.clone();
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(different, egui::Button::new("Взять цвета из слота"))
                        .on_hover_text("Заменить текущий черновик цветами и скоростью из слота")
                        .clicked()
                    {
                        self.presets[i] = original;
                        self.dirty[i] = true;
                        self.message.clear()
                    }
                    if ui
                        .add_enabled(
                            different,
                            egui::Button::new(
                                RichText::new(format!("Записать RGB в слот {}", slot + 1))
                                    .color(BG_DARK),
                            )
                            .fill(ACCENT_AMBER),
                        )
                        .clicked()
                    {
                        self.start(
                            Request::Save(Box::new(snapshot), slot, self.presets[i]),
                            format!(
                                "Слот {} · RGB записан, остальные настройки сверены",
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
                ui.small("Цвета из редактора можно записать отдельно после создания.");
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
            ui.weak("Переключи геймпад в XInput для записи в аппаратный профиль.");
        }
    }
}

fn color(ui: &mut egui::Ui, label: &str, rgb: &mut Rgb) {
    ui.label(label);
    ui.color_edit_button_srgb(rgb);
    ui.monospace(format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]));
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
            let [r, g, b] = rgb;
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
