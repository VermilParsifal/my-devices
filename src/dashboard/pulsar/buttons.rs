mod record;
use super::*;
use mouse::bindings::{self as b, ACTIONS, F5, Slot, Step};
use std::sync::mpsc;
const NAMES: [&str; 6] = ["Левая", "Правая", "Колесо", "Вперёд", "Назад", "За колесом"];
pub(super) struct Editor {
    recording: Option<record::Recorder>,
    cursor: usize,
    image: Option<egui::TextureHandle>,
    draft: b::Layout,
    selected: usize,
    profile: usize,
    message: String,
    pending: Option<mpsc::Receiver<Result<String, String>>>,
    confirm: bool,
    initialized: bool,
}
impl Default for Editor {
    fn default() -> Self {
        Self {
            recording: None,
            cursor: 0,
            image: None,
            draft: Default::default(),
            selected: 5,
            profile: 1,
            message: String::new(),
            pending: None,
            confirm: false,
            initialized: false,
        }
    }
}
fn key_name(k: u8) -> String {
    match k {
        4..=29 => char::from(b'A' + k - 4).to_string(),
        30..=39 => ((k - 29) % 10).to_string(),
        40..=44 => ["Enter", "Esc", "Backspace", "Tab", "Space"][(k - 40) as usize].into(),
        58..=69 => format!("F{}", k - 57),
        104..=115 => format!("F{}", k - 91),
        73..=82 => [
            "Insert", "Home", "PgUp", "Delete", "End", "PgDn", "→", "←", "↓", "↑",
        ][(k - 73) as usize]
            .into(),
        _ => format!("HID {k}"),
    }
}
fn title(slot: Slot) -> String {
    match slot {
        [33, m, k, 0] => {
            let mut s = String::new();
            for (flag, name) in [(1, "Ctrl+"), (2, "Shift+"), (4, "Alt+"), (8, "Win+")] {
                if m & flag != 0 {
                    s.push_str(name)
                }
            }
            s + &key_name(k)
        }
        [112, id, 1, n] => format!("Макрос {id} ×{n}"),
        _ => ACTIONS
            .iter()
            .find(|a| a.1 == slot)
            .map(|a| a.0.to_owned())
            .unwrap_or_else(|| format!("{slot:02X?}")),
    }
}
fn key_picker(ui: &mut Ui, key: &mut u8) {
    egui::ComboBox::from_id_salt("key")
        .width(90.)
        .selected_text(key_name(*key))
        .show_ui(ui, |ui| {
            for k in (4..=115).filter(|k| b::valid_key(*k)) {
                ui.selectable_value(key, k, key_name(k));
            }
        });
}
fn edit(
    ui: &mut Ui,
    layout: &mut b::Layout,
    selected: &mut usize,
    recording: &mut Option<record::Recorder>,
    cursor: &mut usize,
) {
    let i = *selected;
    let slot = &mut layout.keys[i];
    ui.set_width(ui.available_width());
    ui.spacing_mut().interact_size.y = 27.;
    ui.heading(format!("{}   {}", i + 1, NAMES[i]));
    ui.add_space(8.);
    ui.horizontal_wrapped(|ui| {
        if ui.selectable_label(slot[0] == 33, "Клавиатура").clicked() && slot[0] != 33 {
            *slot = F5
        }
        if ui.selectable_label(slot[0] == 112, "Макрос").clicked() && slot[0] != 112 {
            *slot = [112, b::macro_id(i), 1, 1];
        }
        if ui
            .selectable_label(!matches!(slot[0], 33 | 112), "Действия")
            .clicked()
            && matches!(slot[0], 33 | 112)
        {
            *slot = ACTIONS[i.min(4)].1
        }
    });
    ui.add_space(6.);
    if !matches!(slot[0], 33 | 112) {
        ui.colored_label(MUTED, "Действие кнопки");
        egui::ComboBox::from_id_salt(("action", i))
            .width(ui.available_width())
            .selected_text(title(*slot))
            .show_ui(ui, |ui| {
                for (idx, &(name, value)) in ACTIONS.iter().enumerate() {
                    if matches!(idx, 6 | 8 | 14) {
                        ui.separator();
                    }
                    ui.selectable_value(slot, value, name);
                }
            });
    }
    ui.add_space(10.);
    if slot[0] == 33 {
        Frame::new()
            .fill(BACKGROUND)
            .corner_radius(10)
            .inner_margin(16)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.colored_label(MUTED, "Сочетание при нажатии");
                    ui.add_space(8.);
                    ui.label(
                        RichText::new(title(*slot).replace('+', "  +  "))
                            .size(24.)
                            .color(SUN),
                    );
                });
            });
        ui.add_space(12.);
        ui.colored_label(MUTED, "Клавиша и модификаторы");
        ui.horizontal_wrapped(|ui| {
            key_picker(ui, &mut slot[2]);
            for (flag, name) in [(1, "Ctrl"), (2, "Shift"), (4, "Alt"), (8, "Win")] {
                if ui.selectable_label(slot[1] & flag != 0, name).clicked() {
                    slot[1] ^= flag;
                }
            }
        });
    }
    ui.add_space(10.);
    if slot[0] == 112 {
        let steps = &mut layout.sequences[i];
        ui.horizontal_wrapped(|ui| {
            if primary(ui, "●  Записать").clicked() {
                *recording = Some(Default::default())
            }
            if ui
                .add_enabled(steps.len() < b::LIMIT, egui::Button::new("+ Шаг"))
                .clicked()
            {
                steps.push(Step::default());
                *cursor = steps.len() - 1;
            }
            ui.label("Повторы");
            ui.add(egui::DragValue::new(&mut slot[3]).range(1..=255));
        });
        ui.add_space(8.);
        let duration = steps
            .iter()
            .map(|s| u32::from(s.hold) + u32::from(s.delay))
            .sum::<u32>();
        ui.horizontal(|ui| {
            ui.strong("Последовательность");
            ui.colored_label(
                MUTED,
                format!(
                    "{} / 84    ·    {:.2} с",
                    steps.len(),
                    duration as f32 / 1000.
                ),
            );
        });
        ui.add_space(4.);
        *cursor = (*cursor).min(steps.len().saturating_sub(1));
        if steps.is_empty() {
            ui.colored_label(MUTED, "Начни запись или добавь первый шаг вручную.");
        }
        egui::ScrollArea::vertical()
            .max_height(148.)
            .id_salt(("steps", i))
            .show(ui, |ui| {
                for (j, s) in steps.iter().enumerate() {
                    let on = j == *cursor;
                    let (rect, hit) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 32.), Sense::click());
                    if hit.clicked() {
                        *cursor = j
                    }
                    let bg = if on {
                        Color32::from_rgb(51, 68, 81)
                    } else if hit.hovered() {
                        OUTLINE
                    } else {
                        BACKGROUND
                    };
                    let p = ui.painter();
                    p.rect_filled(rect, 6, bg);
                    let text = |x: f32, label: String, c: Color32| {
                        p.text(
                            pos2(rect.left() + x, rect.center().y),
                            Align2::LEFT_CENTER,
                            label,
                            FontId::proportional(13.),
                            c,
                        );
                    };
                    text(9., format!("{:02}", j + 1), if on { SUN } else { MUTED });
                    text(39., step_name(s.mouse, s.key), if on { SUN } else { TEXT });
                    text(rect.width() * 0.46, format!("{} мс", s.hold), TEXT);
                    text(rect.width() * 0.68, format!("+ {} мс", s.delay), MUTED);
                }
            });
        let j = *cursor;
        if j < steps.len() {
            ui.add_space(8.);
            ui.horizontal_wrapped(|ui| {
                ui.strong(format!("Шаг {}", j + 1));
                if ui.add_enabled(j > 0, egui::Button::new("↑")).clicked() {
                    steps.swap(j, j - 1);
                    *cursor -= 1;
                }
                if ui
                    .add_enabled(j + 1 < steps.len(), egui::Button::new("↓"))
                    .clicked()
                {
                    steps.swap(j, j + 1);
                    *cursor += 1;
                }
                if steps.len() < b::LIMIT && ui.button("Копировать").clicked() {
                    steps.insert(j + 1, steps[j]);
                    *cursor += 1;
                }
                if ui.button("Удалить").clicked() {
                    steps.remove(j);
                }
            });
            *cursor = (*cursor).min(steps.len().saturating_sub(1));
            if let Some(s) = steps.get_mut(*cursor) {
                ui.horizontal_wrapped(|ui| {
                    if ui.selectable_label(!s.mouse, "Клавиша").clicked() && s.mouse {
                        s.mouse = false;
                        s.key = 62;
                    }
                    if ui.selectable_label(s.mouse, "Мышь").clicked() && !s.mouse {
                        s.mouse = true;
                        s.key = 1;
                    }
                    if s.mouse {
                        egui::ComboBox::from_id_salt("mouse")
                            .width(105.)
                            .selected_text(title([17, s.key, 0, 0]))
                            .show_ui(ui, |ui| {
                                for &(name, value) in &ACTIONS[..5] {
                                    ui.selectable_value(&mut s.key, value[1], name);
                                }
                            });
                    } else {
                        key_picker(ui, &mut s.key)
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("Удержание");
                    ui.add(
                        egui::DragValue::new(&mut s.hold)
                            .range(1..=255)
                            .suffix(" мс"),
                    );
                    ui.label("Пауза");
                    ui.add(
                        egui::DragValue::new(&mut s.delay)
                            .range(1..=255)
                            .suffix(" мс"),
                    );
                });
                let delay = s.delay;
                if ui.small_button("Эта пауза для всех шагов").clicked() {
                    for step in steps {
                        step.delay = delay;
                    }
                }
            }
        }
    }
}
fn primary(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).strong().color(BACKGROUND))
            .fill(SUN)
            .min_size(vec2(96., 30.)),
    )
}
fn step_name(mouse: bool, key: u8) -> String {
    if mouse {
        title([17, key, 0, 0])
    } else {
        key_name(key)
    }
}
fn texture(ctx: &Context) -> Option<egui::TextureHandle> {
    let path = std::path::PathBuf::from(std::env::var_os("ProgramFiles(x86)")?)
        .join("G61 Pulsar Wireless/skins/mouse/mouse_nr.png");
    let image = image::open(path).ok()?.to_rgba8();
    if image.dimensions() != (512, 360) {
        return None;
    }
    Some(ctx.load_texture(
        "Pulsar 2 Pro",
        egui::ColorImage::from_rgba_unmultiplied([512, 360], image.as_raw()),
        Default::default(),
    ))
}
fn preview(
    ui: &mut Ui,
    texture: Option<&egui::TextureHandle>,
    selected: &mut usize,
    keys: &b::Keys,
) {
    ui.horizontal(|ui| {
        ui.strong("Pulsar 2 Pro");
        ui.colored_label(MUTED, "Выбери кнопку на корпусе");
    });
    ui.add_space(5.);
    if let Some(tex) = texture {
        let w = ui.available_width();
        let scale = (w / 464.).min(0.78);
        let (rect, _) = ui.allocate_exact_size(vec2(w, 360. * scale), Sense::hover());
        let origin = rect.center() - vec2(228., 180.) * scale;
        ui.painter().image(
            tex.id(),
            Rect::from_min_size(origin, vec2(512., 360.) * scale),
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
        for (i, (x, y, r)) in [
            (95., 102., 39.),
            (218., 41., 29.),
            (121., 49., 24.),
            (125., 180., 22.),
            (174., 206., 22.),
            (187., 80., 20.),
        ]
        .into_iter()
        .enumerate()
        {
            let pos = origin + vec2(x, y) * scale;
            let response = ui
                .interact(
                    Rect::from_center_size(pos, Vec2::splat(r * 2. * scale)),
                    ui.scope_id().with(i),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!("{} · {}", NAMES[i], title(keys[i])));
            if response.clicked() {
                *selected = i
            }
            let on = *selected == i;
            let fill = if on {
                SUN
            } else if response.hovered() {
                TEXT
            } else {
                BACKGROUND
            };
            let p = ui.painter();
            if on {
                p.circle_filled(pos, 23. * scale, Color32::from_black_alpha(95));
            }
            p.circle(
                pos,
                16. * scale,
                fill,
                Stroke::new(1.5, if on { BACKGROUND } else { TEXT }),
            );
            p.text(
                pos,
                Align2::CENTER_CENTER,
                i + 1,
                FontId::proportional(16. * scale),
                if on || response.hovered() {
                    BACKGROUND
                } else {
                    TEXT
                },
            );
        }
    } else {
        diagram(ui, selected)
    }
    ui.separator();
    for row in 0..2 {
        ui.columns(3, |cols| {
            for (j, col) in cols.iter_mut().enumerate() {
                let i = row * 3 + j;
                let on = i == *selected;
                let name = format!("{}  {}\n{}", i + 1, NAMES[i], title(keys[i]));
                if col
                    .add_sized(
                        [col.available_width(), 42.],
                        egui::Button::new(RichText::new(name).color(if on { SUN } else { TEXT }))
                            .fill(BACKGROUND)
                            .stroke(Stroke::new(1., if on { SUN } else { OUTLINE })),
                    )
                    .clicked()
                {
                    *selected = i
                }
            }
        });
    }
}
fn diagram(ui: &mut Ui, selected: &mut usize) {
    let w = ui.available_width();
    let scale = (w / 440.).min(1.15);
    let (rect, _) = ui.allocate_exact_size(vec2(w, 322. * scale), Sense::hover());
    let pt = |x: f32, y: f32| pos2(rect.center().x + x * scale, rect.top() + y * scale);
    let p = ui.painter().clone();
    let shell = |x: f32, y: f32| Rect::from_min_max(pt(-x, y), pt(x, 306.));
    p.rect_filled(shell(90., 17.).translate(vec2(0., 6.)), 78, BACKGROUND);
    p.rect_filled(shell(90., 17.), 78, OUTLINE);
    p.rect_filled(shell(87., 19.), 77, BACKGROUND);
    p.rect_filled(
        Rect::from_min_max(pt(-83., 92.), pt(83., 301.)),
        74,
        Color32::from_rgb(39, 55, 72),
    );
    for t in -5..=5 {
        let foot = |v: i32| pt(v as f32 * 10., 291. - (v * v) as f32 * 0.57);
        p.line_segment([foot(t), foot(t + 1)], Stroke::new(2., READY));
    }
    p.text(
        pt(0., 236.),
        Align2::CENTER_CENTER,
        "H A T O R",
        FontId::proportional(12. * scale),
        MUTED,
    );
    let parts = [
        (-44., 78., 76., 105., -155., 40.),
        (44., 78., 76., 105., 155., 40.),
        (0., 76., 22., 46., 155., 92.),
        (-88., 132., 14., 44., -155., 126.),
        (-88., 184., 14., 44., -155., 190.),
        (0., 149., 26., 32., 155., 154.),
    ];
    for (i, (x, y, dx, dy, lx, ly)) in parts.into_iter().enumerate() {
        let area = Rect::from_center_size(pt(x, y), vec2(dx, dy) * scale);
        let label = Rect::from_center_size(pt(lx, ly), vec2(113., 29.) * scale);
        let hit = ui
            .interact(area, ui.scope_id().with(("part", i)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let cap = ui
            .interact(label, ui.scope_id().with(("callout", i)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if hit.clicked() || cap.clicked() {
            *selected = i
        }
        let active = i == *selected;
        let hot = hit.hovered() || cap.hovered();
        let color = if active {
            SUN
        } else if hot {
            TEXT
        } else {
            MUTED
        };
        let fill = if active {
            Color32::from_rgb(95, 70, 40)
        } else if hot {
            Color32::from_rgb(66, 88, 106)
        } else {
            Color32::from_rgb(49, 69, 88)
        };
        let edge = Stroke::new(
            1.,
            if active || hot {
                color
            } else {
                Color32::from_rgb(74, 95, 114)
            },
        );
        if i < 2 {
            let side = if i == 0 { -1. } else { 1. };
            let points = [
                (6., 23.),
                (30., 26.),
                (49., 32.),
                (66., 47.),
                (78., 67.),
                (84., 93.),
                (83., 126.),
                (23., 137.),
                (15., 115.),
                (6., 43.),
            ];
            p.add(egui::Shape::convex_polygon(
                points.map(|(x, y)| pt(x * side, y)).to_vec(),
                fill,
                edge,
            ));
        } else {
            p.rect(area, 7, fill, edge, StrokeKind::Inside);
            if i == 2 {
                for j in -3..=3 {
                    let h = y + 5. * j as f32;
                    p.line_segment([pt(-7., h), pt(7., h)], Stroke::new(1., color));
                }
            }
        }
        let anchor = pt(lx - lx.signum() * 56., ly);
        let end = pt(x, y + if i == 2 { 18. } else { 0. });
        let elbow = pos2(anchor.x + (end.x - anchor.x) * 0.35, anchor.y);
        p.line_segment([anchor, elbow], edge);
        p.line_segment([elbow, end], edge);
        p.circle_filled(end, 3., color);
        p.rect(
            label,
            8,
            if active { SUN } else { BACKGROUND },
            edge,
            StrokeKind::Inside,
        );
        p.text(
            label.center(),
            Align2::CENTER_CENTER,
            format!("{}  {}", i + 1, NAMES[i]),
            FontId::proportional(13. * scale),
            if active { BACKGROUND } else { color },
        );
    }
}

impl Editor {
    pub(super) fn recording(&self) -> bool {
        self.recording.is_some()
    }
    pub(super) fn pause(&mut self) {
        if let Some(r) = &mut self.recording {
            r.stop()
        }
    }
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        now: Option<mouse::Snapshot>,
        client: &Client,
        g61: &[mouse::G61],
        current: Option<[u8; 4]>,
    ) {
        let raw = now.and_then(|s| s.buttons);
        if !self.initialized {
            self.image = texture(ui.ctx());
            if let Some(keys) = raw {
                self.draft.keys = keys
            } else if let Ok(last) = b::Layout::local(0, None) {
                self.draft = last;
            }
            self.initialized = true;
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(result) => {
                    self.message = result.unwrap_or_else(|e| e);
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.message = "Связь прервалась".into();
                    self.pending = None;
                }
                _ => {}
            }
        }
        if let Some(r) = &mut self.recording
            && r.show(ui.ctx(), &mut self.draft.sequences[self.selected])
        {
            self.recording = None;
            self.confirm = false;
            self.message.clear();
            self.cursor = 0;
        }
        let busy = self.pending.is_some();
        let before = self.draft.clone();
        if now.is_none() {
            self.confirm = false;
        }
        ui.add_enabled_ui(!busy, |ui| {
            panel().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.strong("Локальный набор");
                    for i in 1..=6 {
                        ui.selectable_value(&mut self.profile, i, i.to_string());
                    }
                    if ui.button("Сохранить на ПК").clicked() {
                        self.message = b::Layout::local(self.profile, Some(&self.draft))
                            .map(|_| "Сохранено на ПК".into())
                            .unwrap_or_else(|e| e);
                    }
                    if ui.button("Загрузить").clicked() {
                        match b::Layout::local(self.profile, None) {
                            Ok(l) => {
                                self.draft = l;
                                self.message.clear()
                            }
                            Err(e) => self.message = e,
                        }
                    }
                    if ui.button("Шаблон F5").clicked() {
                        self.draft = Default::default();
                        self.message.clear()
                    }
                    if let Some(keys) = raw
                        && ui.button("Из мыши").clicked()
                    {
                        self.draft.keys = keys;
                        self.message.clear()
                    }
                });
                let source = match raw {
                    Some(keys) if keys == self.draft.keys => {
                        "Назначения совпадают с мышью. Шаги макросов хранятся на ПК."
                    }
                    Some(_) => "Черновик отличается от назначений мыши.",
                    None => "Черновик на ПК  ·  Приёмник не передаёт назначения и макросы.",
                };
                ui.colored_label(MUTED, source);
            });
            ui.add_space(10.);
            if ui.available_width() > 820. {
                ui.columns(2, |cols| {
                    panel().show(&mut cols[0], |ui| {
                        preview(
                            ui,
                            self.image.as_ref(),
                            &mut self.selected,
                            &self.draft.keys,
                        )
                    });
                    panel().show(&mut cols[1], |ui| {
                        edit(
                            ui,
                            &mut self.draft,
                            &mut self.selected,
                            &mut self.recording,
                            &mut self.cursor,
                        )
                    });
                });
            } else {
                preview(
                    ui,
                    self.image.as_ref(),
                    &mut self.selected,
                    &self.draft.keys,
                );
                panel().show(ui, |ui| {
                    edit(
                        ui,
                        &mut self.draft,
                        &mut self.selected,
                        &mut self.recording,
                        &mut self.cursor,
                    )
                });
            }
            ui.add_space(10.);
            if before != self.draft || self.recording.is_some() {
                self.confirm = false;
                self.message.clear();
            }
            if !self.draft.keys.contains(&b::LEFT) {
                ui.colored_label(SUN, "Оставь хотя бы одну кнопку с левым кликом.");
            }
            let ids = self
                .draft
                .keys
                .iter()
                .filter(|s| s[0] == 112)
                .map(|s| s[1].to_string())
                .collect::<Vec<_>>();
            if !ids.is_empty() {
                ui.colored_label(
                    SUN,
                    format!("Будут перезаписаны слоты макросов № {}.", ids.join(", ")),
                );
            }
            ui.horizontal_wrapped(|ui| {
                if self.confirm {
                    ui.colored_label(
                        SUN,
                        "Заменить все 6 назначений? Автоматического отката нет.",
                    );
                    if ui.button("Отмена").clicked() {
                        self.confirm = false;
                    }
                }
                if ui
                    .add_enabled(
                        now.is_some() && self.draft.keys.contains(&b::LEFT),
                        egui::Button::new(
                            RichText::new(if self.confirm {
                                "Да, заменить"
                            } else {
                                "Записать в мышь"
                            })
                            .color(BACKGROUND),
                        )
                        .fill(SUN)
                        .min_size(vec2(155., 32.)),
                    )
                    .clicked()
                {
                    if self.confirm {
                        let (tx, rx) = mpsc::channel();
                        match b::Layout::local(0, Some(&self.draft)) {
                            Ok(l) => {
                                let _ = client.tx.send(Action::Bindings(Box::new(l), raw, tx));
                                self.pending = Some(rx);
                                self.message.clear();
                            }
                            Err(e) => self.message = e,
                        }
                    }
                    self.confirm = !self.confirm;
                }
            });
        });
        if busy {
            ui.spinner();
            ui.label("Передача по 2,4 ГГц…");
        }
        if !self.message.is_empty() {
            ui.colored_label(SUN, &self.message);
        }
        if !g61.is_empty() {
            ui.collapsing(
                "Для сравнения · локальные данные G61",
                |ui| {
                    for p in g61 {
                        ui.label(format!(
                            "{} {} {}   ·   {}",
                            p.index,
                            p.name,
                            if Some(p.id) == current {
                                "(выбран)"
                            } else {
                                ""
                            },
                            p.bindings.join(" / ")
                        ));
                    }
                },
            );
        }
    }
}
#[test]
#[ignore = "requires installed G61 artwork"]
fn installed_mouse() {
    let ctx = Context::default();
    let tex = texture(&ctx).expect("Pulsar image");
    let mut selected = 1;
    let mut output = ctx.run_ui(Default::default(), |ui| {
        preview(ui, Some(&tex), &mut selected, &b::Layout::default().keys);
    });
    output.textures_delta.clear();
}
#[test]
fn select_side_button() {
    let ctx = Context::default();
    let mut selected = 5;
    let point = pos2(220. - 88., 132.);
    for pressed in [None, Some(true), Some(false)] {
        let mut events = vec![egui::Event::PointerMoved(point)];
        if let Some(pressed) = pressed {
            events.push(egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            });
        }
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(440., 400.))),
                events,
                ..Default::default()
            },
            |ui| diagram(ui, &mut selected),
        );
        output.textures_delta.clear();
    }
    assert_eq!(selected, 3);
}
#[test]
fn editor_render() {
    let ctx = Context::default();
    let mut layout = b::Layout::default();
    layout.keys[5] = [112, 1, 1, 1];
    layout.sequences[5].push(Step::default());
    let mut selected = 5;
    let mut output = ctx.run_ui(Default::default(), |ui| {
        ui.vertical(|ui| {
            diagram(ui, &mut selected);
            edit(ui, &mut layout, &mut selected, &mut None, &mut 0);
        });
    });
    output.textures_delta.clear();
    assert_eq!(selected, 5);
    assert_eq!(title([33, 3, 62, 0]), "Ctrl+Shift+F5");
}
