use super::*;
mod buttons;
mod rate;
use crate::mouse::{self, Action, Client, RATES, Settings};
pub(super) struct Editor {
    pub client: Client,
    rate: rate::Meter,
    original: Option<Settings>,
    draft: Option<Settings>,
    message: String,
    error: Option<String>,
    writing: bool,
    follow: bool,
    saved_follow: bool,
    default_stage: Option<usize>,
    selected: usize,
    cached: Option<mouse::Profile>,
    combined: bool,
    confirm_slot: Option<usize>,
    g61: Vec<mouse::G61>,
    g61_id: Option<[u8; 4]>,
    editor: buttons::Editor,
    tab: usize,
}
impl Editor {
    pub fn recording(&self) -> bool {
        self.editor.recording()
    }
    pub fn pause(&mut self) {
        self.confirm_slot = None;
        self.editor.pause()
    }
    pub fn new(ctx: Context) -> Self {
        let follow = mouse::follow_dpi();
        Self {
            follow,
            saved_follow: follow,
            default_stage: mouse::default_stage(),
            client: Client::start(ctx),
            rate: Default::default(),
            original: None,
            draft: None,
            message: String::new(),
            error: None,
            writing: false,
            selected: 1,
            cached: None,
            combined: false,
            confirm_slot: None,
            g61: vec![],
            g61_id: None,
            editor: Default::default(),
            tab: 0,
        }
    }
    pub fn sync_default(&self) {
        if !self.writing
            && let Some(s) = self.client.shared.get()
            && let Some(action) = s.taskbar_action(self.default_stage)
        {
            let _ = self.client.tx.send(action);
        }
    }
    pub fn refresh(&mut self) {
        if self.tab != 0 {
            self.read_g61();
        }
        if !self.writing {
            let _ = self.client.tx.send(Action::Refresh);
        }
    }
    fn read_g61(&mut self) {
        self.g61 = mouse::g61_profiles();
        self.g61_id = mouse::selected_g61();
    }
    pub fn poll(&mut self) {
        while let Ok((applied, result)) = self.client.rx.try_recv() {
            match result {
                Ok(s) => {
                    if self.draft == self.original || applied {
                        self.draft = Some(s.settings);
                        self.original = self.draft;
                        if applied {
                            self.saved_follow = self.follow;
                            self.message = if self.combined {
                                if s.buttons.is_some() {
                                    "DPI, свет и кнопки подтверждены. Проверь макросы.".into()
                                } else {
                                    "DPI и свет подтверждены. Кнопки отправлены без подтверждения, проверь их вручную.".into()
                                }
                            } else {
                                format!(
                                    "Приёмник подтвердил все значения и цвета индикатора · {} из {}",
                                    s.settings.count, s.settings.count
                                )
                            };
                            self.writing = false;
                        }
                    }
                    self.error = None;
                }
                Err(e) => {
                    self.error = Some(e.clone());
                    if applied {
                        self.message = e;
                        self.writing = false;
                    }
                }
            }
        }
    }
    pub fn show(&mut self, ui: &mut Ui) -> bool {
        let mut back = false;
        let now = self.client.shared.get();
        ui.horizontal_wrapped(|ui| {
            back = ui.button("← Устройства").clicked();
            ui.heading("HATOR Pulsar 2 Pro Wireless");
            if let Some(s) = now {
                use crate::battery::Power;
                let (color, text) = match s.battery {
                    Power::ChargingWithoutLevel => (READY, "Заряжается".to_owned()),
                    Power::Level(b) if b.percent == 100 && b.charging => {
                        (READY, "100%  ·  Вероятно, на питании".to_owned())
                    }
                    Power::Level(b) if b.percent == 100 => {
                        (READY, "100%  ·  Полный заряд".to_owned())
                    }
                    Power::Level(b) if b.charging => {
                        (READY, format!("{}%  ·  Вероятно, заряжается", b.percent))
                    }
                    Power::Level(b) => (
                        if b.percent <= 20 { SUN } else { READY },
                        format!("{}%", b.percent),
                    ),
                };
                ui.colored_label(color, format!("{text}  ·  2,4 ГГц"));
            }
            if ui.button("Обновить").clicked() {
                self.refresh()
            }
        });
        ui.add_space(GUTTER);
        if let Some(error) = &self.error {
            ui.colored_label(SUN, error);
        }
        ui.separator();
        if ui.available_width() >= 820. {
            ui.columns(2, |cols| {
                self.model(&mut cols[0], now);
                self.controls(&mut cols[1], now);
            });
        } else {
            self.model(ui, now);
            self.controls(ui, now);
        }
        back
    }
    fn model(&mut self, ui: &mut Ui, now: Option<mouse::Snapshot>) {
        panel().show(ui, |ui| {
            if self.editor.model(ui, now.and_then(|s| s.buttons)) && self.tab != 2 && !self.writing
            {
                self.tab = 2;
                self.read_g61();
            }
            ui.add_space(6.);
            ui.small("Назначения из редактора");
        });
        ui.add_space(GUTTER);
        if let Some(s) = now {
            let c = s.settings;
            ui.columns(3, |cols| {
                for (col, (name, value)) in cols.iter_mut().zip([
                    (
                        if s.confirmed {
                            "Сенсор"
                        } else {
                            "Сохранено"
                        },
                        format!("{} DPI", c.dpi[c.active]),
                    ),
                    (
                        if s.confirmed {
                            "Ступень"
                        } else {
                            "В памяти"
                        },
                        format!("{} из {}", c.active + 1, c.count),
                    ),
                    ("Опрос в памяти", format!("{} Гц", RATES[c.rate])),
                ]) {
                    panel().show(col, |ui| {
                        ui.set_width(ui.available_width());
                        ui.colored_label(MUTED, name);
                        ui.label(RichText::new(value).size(16.).color(TEXT).strong());
                    });
                }
            });
            if !s.confirmed {
                ui.small(
                    "Нижняя кнопка переключает DPI. Клик по мыши на панели применяет ступень по умолчанию.",
                );
            }
        } else if self.error.is_none() {
            ui.spinner();
        }
        ui.add_space(GUTTER);
    }
    fn controls(&mut self, ui: &mut Ui, now: Option<mouse::Snapshot>) {
        ui.horizontal_wrapped(|ui| {
            for (index, name) in ["Чувствительность", "Профили", "Кнопки"].iter().enumerate()
            {
                let active = self.tab == index;
                if device_tab(ui, name, active) && !self.writing && !self.editor.busy() {
                    self.confirm_slot = None;
                    self.tab = index;
                    self.message.clear();
                    if index != 0 {
                        self.read_g61();
                    }
                    if index == 1 {
                        self.cached = mouse::profile(self.selected, None).ok();
                    }
                }
            }
        });
        ui.add_space(8.);
        if self.tab == 2 {
            self.editor
                .show(ui, now, &self.client, &self.g61, self.g61_id);
            return;
        }
        let Some(mut edit) = self.draft else {
            ui.label("Включи мышь и подключи приёмник 2,4 ГГц. Настройки появятся автоматически.");
            return;
        };
        ui.add_enabled_ui(!self.writing, |ui| {
            if self.tab == 0 {
                let mut default = self.default_stage;
                stages(ui, &mut edit, &mut default);
                self.rate.show(ui);
                if default != self.default_stage {
                    match mouse::save_default_stage(default) {
                        Ok(()) => self.default_stage = default,
                        Err(e) => self.message = e,
                    }
                }
                lighting(ui, &mut edit, &mut self.follow);
            } else {
                self.profiles(ui, &mut edit)
            }
        });
        if self.draft != Some(edit) && self.tab == 0 {
            self.message.clear();
        }
        self.draft = Some(edit);
        if self.follow
            && edit.body.is_some()
            && self.original.is_some_and(|old| {
                old.active != edit.active
                    || old.colors[edit.active] != edit.colors[edit.active]
                    || old.body != edit.body
            })
        {
            edit.body = Some(edit.colors[edit.active]);
            self.draft = Some(edit);
        }
        let combined = self.tab == 1;
        let changed = if combined {
            self.cached.as_ref().is_some_and(|p| p.layout.is_some())
        } else {
            self.draft != self.original || self.follow != self.saved_follow
        };
        let conflict = now.is_some_and(|s| Some(s.settings) != self.original);
        if conflict || now.is_none() || !combined {
            self.confirm_slot = None;
        }
        let confirm = self.confirm_slot == Some(self.selected);
        if confirm {
            ui.colored_label(
                SUN,
                format!(
                    "Заменить DPI, свет, кнопки и макросы профилем {}? Полный откат недоступен.",
                    self.selected
                ),
            );
        }
        ui.add_space(GUTTER);
        if conflict {
            ui.colored_label(
                SUN,
                "Мышь изменила настройки. Нажми «Из мыши» и повтори правки.",
            );
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    changed && !self.writing && !self.editor.busy() && !conflict && now.is_some(),
                    egui::Button::new(
                        RichText::new(if confirm {
                            "Да, записать"
                        } else if combined {
                            "Записать выбранный профиль"
                        } else {
                            "Записать в мышь"
                        })
                        .color(BACKGROUND)
                        .strong(),
                    )
                    .fill(SUN)
                    .min_size(vec2(150., 32.)),
                )
                .clicked()
            {
                if let Some(original) = self.original {
                    if combined && !confirm {
                        self.confirm_slot = Some(self.selected);
                        return;
                    }
                    self.confirm_slot = None;
                    self.combined = combined;
                    let layout = if combined {
                        let Some(profile) = &self.cached else { return };
                        let Some(layout) = profile.layout.clone() else {
                            return;
                        };
                        edit = profile.settings;
                        self.follow = profile.follow;
                        if self.follow && edit.body.is_some() {
                            edit.body = Some(edit.colors[edit.active]);
                        }
                        self.editor.load_layout(layout.clone());
                        self.draft = Some(edit);
                        Some(Box::new((layout, now.and_then(|s| s.buttons))))
                    } else {
                        None
                    };
                    self.writing = self
                        .client
                        .tx
                        .send(Action::Apply {
                            original,
                            desired: edit,
                            layout,
                            follow: self.follow,
                        })
                        .is_ok();
                    self.message = "Сохраняю копию и проверяю запись…".into();
                }
            }
            if confirm {
                if ui.button("Отмена").clicked() {
                    self.confirm_slot = None;
                }
                return;
            }
            if ui
                .add_enabled(!self.writing && now.is_some(), egui::Button::new("Из мыши"))
                .clicked()
            {
                self.original = now.map(|s| s.settings);
                self.draft = self.original;
                self.follow = self.saved_follow;
                self.message.clear();
            }
            if ui
                .add_enabled(!self.writing, egui::Button::new("Предыдущие настройки"))
                .clicked()
            {
                match mouse::previous() {
                    Ok(s) => {
                        self.draft = Some(s);
                        self.message = "Копия загружена в редактор".into()
                    }
                    Err(e) => self.message = e,
                }
            }
            if self.writing {
                ui.spinner();
            }
        });
        ui.colored_label(
            MUTED,
            if combined {
                "Запись заменит настройки мыши, шесть кнопок и макросы данными выбранного слота. Сначала сохрани изменения в профиль."
            } else {
                "Перед записью сохраняется копия. Назначения кнопок и макросы не затрагиваются."
            },
        );
        if !self.message.is_empty() {
            ui.colored_label(SUN, &self.message);
        }
    }
    fn profiles(&mut self, ui: &mut Ui, edit: &mut Settings) {
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Профили на компьютере");
            ui.label("DPI, частота, цвет и яркость корпуса, синхронизация, кнопки и макросы.");
            ui.add_space(12.);
            ui.horizontal_wrapped(|ui| {
                for n in 1..=4 {
                    if ui
                        .selectable_label(self.selected == n, format!("Профиль {n}"))
                        .clicked()
                    {
                        self.confirm_slot = None;
                        self.selected = n;
                        self.cached = mouse::profile(n, None).ok();
                        self.message.clear();
                    }
                }
            });
            ui.add_space(10.);
            let saved = self.cached.as_ref();
            if let Some(profile) = saved {
                let s = profile.settings;
                if profile.layout.is_none() {
                    ui.colored_label(
                        SUN,
                        "Старый профиль · загрузи, проверь кнопки и пересохрани",
                    );
                }
                ui.colored_label(
                    READY,
                    format!("{} DPI   ·   {} Гц", s.dpi[s.active], RATES[s.rate]),
                );
            } else {
                ui.colored_label(MUTED, "Свободный слот");
            }
            let occupied = saved.is_some();
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(if occupied {
                        "Заменить профиль"
                    } else {
                        "Сохранить профиль"
                    })
                    .clicked()
                {
                    self.confirm_slot = None;
                    self.message = match mouse::profile(
                        self.selected,
                        Some((*edit, self.editor.draft.clone(), self.follow)),
                    ) {
                        Ok(s) => {
                            self.cached = Some(s);
                            "Профиль сохранён на ПК".into()
                        }
                        Err(e) => e,
                    };
                }
                if ui
                    .add_enabled(occupied, egui::Button::new("Загрузить в редактор"))
                    .clicked()
                    && let Some(profile) = self.cached.clone()
                {
                    let s = profile.settings;
                    self.follow = profile.follow;
                    if let Some(l) = profile.layout {
                        self.editor.load_layout(l);
                    }
                    let body = s.body.or(edit.body);
                    let brightness = s.brightness.or(edit.brightness);
                    *edit = s;
                    edit.body = body;
                    edit.brightness = brightness;
                    self.message = "Настройки и назначения загружены в редактор.".into();
                }
                if ui.button("Папка профилей").clicked()
                    && let Err(e) = mouse::folder().and_then(|p| {
                        std::process::Command::new("explorer.exe")
                            .arg(p)
                            .spawn()
                            .map_err(|e| e.to_string())
                    })
                {
                    self.message = e;
                }
            });
        });
        if !self.g61.is_empty() {
            ui.add_space(GUTTER);
            panel().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.heading("Импорт из G61 Pulsar Wireless");
                ui.colored_label(
                    MUTED,
                    "Загружаются только DPI и цвета. Частота и активная ступень сохраняются.",
                );
                for p in &self.g61 {
                    ui.push_id(p.index, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if ui.button(format!("Загрузить №{}", p.index)).clicked() {
                                edit.dpi = p.dpi;
                                edit.colors = p.colors;
                                self.message = format!(
                                    "G61 №{} загружен в редактор. Мышь не изменена.",
                                    p.index
                                );
                            }
                            for i in 0..7 {
                                let [r, g, b] = p.colors[i];
                                let (rect, _) =
                                    ui.allocate_exact_size(vec2(9., 9.), Sense::hover());
                                ui.painter().circle_filled(
                                    rect.center(),
                                    4.,
                                    Color32::from_rgb(r, g, b),
                                );
                                ui.label(p.dpi[i].to_string());
                            }
                        });
                    });
                }
            });
        }
    }
}
fn lighting(ui: &mut Ui, s: &mut Settings, follow: &mut bool) {
    ui.add_space(8.);
    panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.strong("Подсветка корпуса");
            if let Some(rgb) = &mut s.body {
                ui.add_enabled_ui(!*follow, |ui| ui.color_edit_button_srgb(rgb));
                if ui.checkbox(follow, "В цвет ступени DPI").changed() && *follow {
                    *rgb = s.colors[s.active];
                }
            } else {
                ui.colored_label(MUTED, "Доступна в режиме постоянного света");
            }
        });
        if let Some(level) = &mut s.brightness {
            ui.horizontal(|ui| {
                ui.label("Яркость");
                ui.spacing_mut().slider_width = (ui.available_width() - 82.).max(60.);
                ui.add(egui::Slider::new(level, 25..=100).step_by(25.).suffix("%"));
            });
        }
        if *follow {
            ui.small("Цвет обновляется при переключении DPI. Для ручной синхронизации нажми значок мыши на панели задач.");
        } else {
            ui.small("Цвет корпуса общий. Цвета выше относятся к индикатору DPI.");
        }
    });
}
fn stages(ui: &mut Ui, s: &mut Settings, default: &mut Option<usize>) {
    panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Частота опроса").strong());
            for (i, color) in [
                (1, Color32::from_rgb(36, 100, 183)),
                (2, Color32::from_rgb(21, 117, 80)),
                (3, Color32::from_rgb(176, 55, 68)),
            ] {
                let active = i == s.rate;
                let button = egui::Button::new(
                    RichText::new(format!("{} Гц", RATES[i])).color(Color32::WHITE),
                )
                .min_size(egui::vec2(72., 26.))
                .fill(if active { color } else { color.gamma_multiply(0.62) })
                .stroke(if active {
                    egui::Stroke::new(1.5, TEXT)
                } else {
                    egui::Stroke::NONE
                });
                if ui.add(button).clicked() {
                    s.rate = i;
                }
            }
        });
        if s.rate == 0 {
            ui.colored_label(SUN, "В старом профиле указано 125 Гц. Выбери частоту от 250 Гц.");
        }
        ui.add_space(6.);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Ступени DPI").size(17.));
            egui::ComboBox::from_id_salt("pulsar-stages")
                .selected_text(s.count.to_string())
                .width(54.)
                .show_ui(ui, |ui| {
                    for n in 1..=7 {
                        ui.selectable_value(&mut s.count, n, n.to_string());
                    }
                });
            s.active = s.active.min(s.count - 1);
            ui.colored_label(MUTED, "Выделена ступень после записи");
        });
        ui.small(
            "ЛКМ по мыши на панели задач применяет отмеченную ступень и её цвет.",
        );
        ui.add_space(4.);
        for i in 0..s.count {
            ui.push_id(i, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .add_sized(
                            [72., 28.],
                            egui::Button::new(
                                RichText::new(format!("DPI {}", i + 1))
                                    .strong()
                                    .color(if i == s.active { BACKGROUND } else { TEXT }),
                            )
                            .fill(if i == s.active {
                                SUN
                            } else {
                                BACKGROUND
                            }),
                        )
                        .clicked()
                    {
                        s.active = i
                    }
                    ui.color_edit_button_srgb(&mut s.colors[i])
                        .on_hover_text("Цвет индикатора DPI");
                    ui.spacing_mut().slider_width = (ui.available_width() - 215.).max(60.);
                    ui.add(
                        egui::Slider::new(&mut s.dpi[i], 100..=16000)
                            .step_by(100.)
                            .suffix(" DPI"),
                    );
                    let mut checked = *default == Some(i);
                    if ui.checkbox(&mut checked, "По умолчанию")
                        .on_hover_text("Сохраняется на ПК сразу. Без галочки используется текущая или последняя сохранённая ступень.")
                        .changed() {
                        *default = checked.then_some(i);
                    }
                });
            });
        }
        ui.add_space(8.);
        ui.horizontal_wrapped(|ui| {
            if ui.button("Стандартные DPI").clicked() {
                s.count = 7;
                s.dpi = [500, 1000, 1500, 2400, 4000, 8000, 16000];
                s.active = 1;
            }
            if ui.button("Стандартные цвета").clicked() {
                s.colors = [
                    [0, 255, 0],
                    [0, 0, 255],
                    [255, 0, 0],
                    [255, 255, 0],
                    [0, 255, 255],
                    [255, 0, 255],
                    [255, 255, 255],
                ];
            }
        });
    });
}

#[test]
fn stages_render_without_editing() {
    let ctx = Context::default();
    let before = Settings {
        dpi: [4200, 4500, 5400, 5600, 4000, 8000, 16000],
        rate: 2,
        active: 2,
        count: 7,
        colors: [[1, 2, 3]; 7],
        body: Some([0, 255, 130]),
        brightness: Some(100),
    };
    let mut edit = before;
    for w in [540., 1064.] {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w, 750.))),
                ..Default::default()
            },
            |ui| {
                let mut default = Some(1);
                stages(ui, &mut edit, &mut default);
                assert_eq!(default, Some(1));
                lighting(ui, &mut edit, &mut false);
                assert!(ui.min_rect().width() <= w + 1.);
            },
        );
        output.textures_delta.clear();
        assert_eq!(before, edit);
    }
}
