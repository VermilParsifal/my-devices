use super::*;
use crate::mouse::{self, Action, Client, RATES, Settings};
pub(super) struct Editor {
    pub client: Client,
    original: Option<Settings>,
    draft: Option<Settings>,
    message: String,
    error: Option<String>,
    writing: bool,
    selected: usize,
    cached: Option<Settings>,
    g61: Vec<mouse::G61>,
    g61_id: Option<[u8; 4]>,
    viewed: usize,
    tab: usize,
}
impl Editor {
    pub fn new(ctx: Context) -> Self {
        Self {
            client: Client::start(ctx),
            original: None,
            draft: None,
            message: String::new(),
            error: None,
            writing: false,
            selected: 1,
            cached: None,
            g61: vec![],
            g61_id: None,
            viewed: 0,
            tab: 0,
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
        self.viewed = self
            .g61
            .iter()
            .position(|p| Some(p.id) == self.g61_id)
            .unwrap_or_default();
    }
    pub fn poll(&mut self) {
        while let Ok((applied, result)) = self.client.rx.try_recv() {
            match result {
                Ok(s) => {
                    if self.draft == self.original || applied {
                        self.draft = Some(s.settings);
                        self.original = self.draft;
                        if applied {
                            self.message = "Запись подтверждена мышью".into();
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
                ui.colored_label(
                    if s.percent <= 20 { SUN } else { READY },
                    format!("{}%  ·  2,4 ГГц", s.percent),
                );
            }
            if ui.button("Обновить").clicked() {
                self.refresh()
            }
        });
        ui.add_space(GUTTER);
        if let Some(error) = &self.error {
            ui.colored_label(SUN, error);
        }
        if let Some(s) = now {
            let c = s.settings;
            ui.columns(3, |cols| {
                for (col, (name, value)) in cols.iter_mut().zip([
                    ("По данным приёмника", format!("{} DPI", c.dpi[c.active])),
                    (
                        "Активная ступень",
                        format!("{} из {}", c.active + 1, c.count),
                    ),
                    ("Частота опроса", format!("{} Гц", RATES[c.rate])),
                ]) {
                    panel().show(col, |ui| {
                        ui.set_width(ui.available_width());
                        ui.colored_label(MUTED, name);
                        ui.label(RichText::new(value).size(21.).color(TEXT).strong());
                    });
                }
            });
        } else if self.error.is_none() {
            ui.spinner();
        }
        ui.add_space(GUTTER);
        ui.horizontal_wrapped(|ui| {
            for (index, name) in ["Чувствительность", "Профили", "Кнопки"].iter().enumerate()
            {
                let active = self.tab == index;
                if ui
                    .add(
                        egui::Button::new(RichText::new(*name).color(if active {
                            BACKGROUND
                        } else {
                            TEXT
                        }))
                        .fill(if active { SUN } else { SURFACE })
                        .min_size(vec2(110., 30.)),
                    )
                    .clicked()
                {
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
            self.buttons(ui, now);
            return back;
        }
        let Some(mut edit) = self.draft else {
            ui.label("Включи мышь и подключи приёмник 2,4 ГГц. Настройки появятся автоматически.");
            return back;
        };
        ui.add_enabled_ui(!self.writing, |ui| {
            if self.tab == 0 {
                stages(ui, &mut edit)
            } else {
                self.profiles(ui, &mut edit)
            }
        });
        if self.draft != Some(edit) && self.tab == 0 {
            self.message.clear();
        }
        self.draft = Some(edit);
        let changed = self.draft != self.original;
        let conflict = now.is_some_and(|s| Some(s.settings) != self.original);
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
                    changed && !self.writing && !conflict && now.is_some(),
                    egui::Button::new(RichText::new("Записать в мышь").color(BACKGROUND).strong())
                        .fill(SUN)
                        .min_size(vec2(150., 32.)),
                )
                .clicked()
            {
                if let Some(original) = self.original {
                    self.writing = self
                        .client
                        .tx
                        .send(Action::Apply {
                            original,
                            desired: edit,
                        })
                        .is_ok();
                    self.message = "Сохраняю копию и проверяю запись…".into();
                }
            }
            if ui
                .add_enabled(!self.writing && now.is_some(), egui::Button::new("Из мыши"))
                .clicked()
            {
                self.original = now.map(|s| s.settings);
                self.draft = self.original;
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
            "Перед записью сохраняется копия. Назначения кнопок и макросы не затрагиваются.",
        );
        if !self.message.is_empty() {
            ui.colored_label(SUN, &self.message);
        }
        back
    }
    fn buttons(&mut self, ui: &mut Ui, now: Option<mouse::Snapshot>) {
        let raw = now.and_then(|s| s.buttons);
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Назначения кнопок");
            let note = match (now, raw) {
                (None, _) => "Мышь недоступна. Ниже показаны локальные профили G61.",
                (_, None) => "Мышь не сообщила назначения. Данные G61 могут отличаться.",
                _ => "Назначения из G61 и коды приёмника показаны отдельно.",
            };
            ui.colored_label(MUTED, note);
            ui.add_space(10.);
            ui.horizontal_wrapped(|ui| {
                for (i, p) in self.g61.iter().enumerate() {
                    let label = if p.name.is_empty() {
                        format!("Профиль {}", p.index)
                    } else {
                        p.name.clone()
                    };
                    let label = if Some(p.id) == self.g61_id {
                        format!("{label} · выбран в G61")
                    } else {
                        label
                    };
                    ui.selectable_value(&mut self.viewed, i, label);
                }
            });
            let p = self.g61.get(self.viewed);
            if p.is_none() {
                ui.colored_label(SUN, "Совместимые профили G61 не найдены.");
            }
            ui.add_space(10.);
            egui::Grid::new("pulsar-buttons")
                .min_col_width(95.)
                .spacing(vec2(20., 12.))
                .show(ui, |ui| {
                    ui.colored_label(MUTED, "Кнопка мыши");
                    ui.colored_label(MUTED, "Профиль G61");
                    if raw.is_some() {
                        ui.colored_label(MUTED, "Байты HID");
                    }
                    ui.end_row();
                    for (i, name) in [
                        "Левая",
                        "Правая",
                        "Колесо",
                        "Боковая передняя",
                        "Боковая задняя",
                        "За колесом",
                    ]
                    .iter()
                    .enumerate()
                    {
                        ui.label(format!("{}   {name}", i + 1));
                        ui.colored_label(
                            if i == 5 { SUN } else { TEXT },
                            p.map_or("—", |s| s.bindings[i].as_str()),
                        );
                        if let Some(slots) = raw {
                            ui.monospace(format!("{:02X?}", slots[i]));
                        }
                        ui.end_row();
                    }
                });
            ui.add_space(12.);
            ui.colored_label(
                MUTED,
                "Просмотр профиля не меняет назначения, DPI и активную ступень.",
            );
        });
    }
    fn profiles(&mut self, ui: &mut Ui, edit: &mut Settings) {
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Профили на компьютере");
            ui.label(
                "Сохраняются семь ступеней DPI, их цвета, выбранная ступень и частота опроса.",
            );
            ui.add_space(12.);
            ui.horizontal_wrapped(|ui| {
                for n in 1..=6 {
                    if ui
                        .selectable_label(self.selected == n, format!("Профиль {n}"))
                        .clicked()
                    {
                        self.selected = n;
                        self.cached = mouse::profile(n, None).ok();
                        self.message.clear();
                    }
                }
            });
            ui.add_space(10.);
            let saved = self.cached;
            if let Some(s) = saved.as_ref() {
                ui.colored_label(
                    READY,
                    format!("{} DPI   ·   {} Гц", s.dpi[s.active], RATES[s.rate]),
                );
            } else {
                ui.colored_label(MUTED, "Свободный слот");
            }
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(if saved.is_some() {
                        "Заменить профиль"
                    } else {
                        "Сохранить профиль"
                    })
                    .clicked()
                {
                    self.message = match mouse::profile(self.selected, Some(*edit)) {
                        Ok(s) => {
                            self.cached = Some(s);
                            "Профиль сохранён на ПК".into()
                        }
                        Err(e) => e,
                    };
                }
                if ui
                    .add_enabled(saved.is_some(), egui::Button::new("Загрузить в редактор"))
                    .clicked()
                    && let Some(s) = saved
                {
                    *edit = s;
                    self.message =
                        "Профиль загружен. Для применения нажми «Записать в мышь».".into();
                }
                if ui.button("Папка профилей").clicked()
                    && let Ok(p) = mouse::folder()
                {
                    let _ = std::process::Command::new("explorer.exe").arg(p).spawn();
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
fn stages(ui: &mut Ui, s: &mut Settings) {
    panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Частота опроса").strong());
            for (i, hz) in RATES.iter().enumerate() {
                if ui
                    .selectable_label(i == s.rate, RichText::new(format!("{hz} Гц")).color(TEXT))
                    .clicked()
                {
                    s.rate = i
                }
            }
        });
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
            ui.colored_label(MUTED, "Выбери активную ступень и цвет индикатора");
        });
        ui.add_space(4.);
        for i in 0..7 {
            ui.push_id(i, |ui| {
                if i >= s.count {
                    ui.disable();
                }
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
                    ui.color_edit_button_srgb(&mut s.colors[i]);
                    ui.spacing_mut().slider_width = (ui.available_width() - 105.).max(120.);
                    ui.add(
                        egui::Slider::new(&mut s.dpi[i], 100..=16000)
                            .step_by(100.)
                            .suffix(" DPI"),
                    );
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
    };
    let mut edit = before;
    for w in [540., 1064.] {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w, 750.))),
                ..Default::default()
            },
            |ui| {
                stages(ui, &mut edit);
                assert!(ui.min_rect().width() <= w + 1.);
            },
        );
        output.textures_delta.clear();
        assert_eq!(before, edit);
    }
}
