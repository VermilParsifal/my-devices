mod record;
use super::*;
use mouse::bindings::{self as b, ACTIONS, F5, Slot, Step};
use std::sync::mpsc;
const NAMES: [&str; 6] = ["Левая", "Правая", "Колесо", "Вперёд", "Назад", "За колесом"];
pub(super) struct Editor {
    recording: Option<record::Recorder>,
    cursor: usize,

    pub(super) draft: b::Layout,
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
                    if matches!(idx, 6 | 9 | 15) {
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
fn diagram(ui: &mut Ui, selected: &mut usize, keys: &b::Keys) -> bool {
    let (origin, scale) =
        models::artwork(ui, "Pulsar", include_bytes!("../../../assets/mouse.png"));
    let at = |x: f32, y: f32| origin + vec2(x, y) * scale;
    let mut clicked = false;
    let shell = ui.interact(
        Rect::from_min_size(origin, vec2(480., 360.) * scale),
        ui.scope_id().with("pulsar-shell"),
        Sense::click(),
    );
    // Button outlines in the oblique SVG's 480 × 360 viewBox, clockwise.
    let pointer = ui.input(|i| i.pointer.interact_pos());
    for (i, (x, y, lx, ly, outline)) in [
        (
            151.,
            94.,
            61.,
            65.,
            &[
                (92., 106.),
                (137., 41.),
                (160., 46.),
                (198., 70.),
                (226., 102.),
                (181., 141.),
                (176., 167.),
            ][..],
        ),
        (
            242.,
            54.,
            417.,
            42.,
            &[
                (165., 34.),
                (222., 20.),
                (246., 25.),
                (294., 75.),
                (252., 90.),
                (216., 60.),
            ][..],
        ),
        (
            179.,
            51.,
            61.,
            20.,
            &[
                (149., 40.),
                (169., 33.),
                (186., 37.),
                (212., 61.),
                (198., 70.),
            ][..],
        ),
        (
            158.,
            164.,
            61.,
            165.,
            &[
                (140., 152.),
                (149., 145.),
                (176., 168.),
                (169., 185.),
                (141., 162.),
            ][..],
        ),
        (
            192.,
            194.,
            61.,
            237.,
            &[(174., 188.), (179., 170.), (210., 197.), (210., 219.)][..],
        ),
        (
            221.,
            81.,
            417.,
            108.,
            &[(198., 71.), (215., 61.), (247., 88.), (227., 103.)][..],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let point = at(x, y);
        let polygon: Vec<_> = outline.iter().map(|&(x, y)| at(x, y)).collect();
        let inside = pointer.is_some_and(|pos| {
            polygon
                .iter()
                .zip(polygon.iter().cycle().skip(1))
                .all(|(&a, &b)| {
                    let ab = b - a;
                    let ap = pos - a;
                    ab.x * ap.y >= ab.y * ap.x
                })
        });

        let label = Rect::from_center_size(at(lx, ly), vec2(112., 31.) * scale);
        let name = ui
            .interact(label, ui.scope_id().with(("callout", i)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(title(keys[i]));

        if inside {
            shell
                .clone()
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(title(keys[i]));
        }
        if (inside && shell.clicked()) || name.clicked() {
            *selected = i;
            clicked = true;
        }
        let on = *selected == i;
        let hover = (inside && shell.hovered()) || name.hovered();
        let ink = if on {
            SUN
        } else if hover {
            TEXT
        } else {
            Color32::from_rgb(139, 168, 196)
        };
        if on || hover {
            ui.painter().add(egui::Shape::convex_polygon(
                polygon,
                ink.gamma_multiply(0.16),
                Stroke::new(1., ink),
            ));
        }
        let start = if lx < 240. {
            label.right_center()
        } else {
            label.left_center()
        };
        let elbow = pos2(start.x + (point.x - start.x) * 0.4, start.y);
        let p = ui.painter();
        p.add(egui::Shape::line(
            vec![start, elbow, point],
            Stroke::new(1.15, ink),
        ));
        p.circle(
            point,
            if on { 6. } else { 4. },
            ink,
            Stroke::new(1.5, BACKGROUND),
        );
        p.rect(
            label,
            7,
            if on {
                SUN
            } else {
                Color32::from_rgb(38, 54, 71)
            },
            Stroke::new(1., if hover { ink } else { Color32::TRANSPARENT }),
            StrokeKind::Inside,
        );
        p.text(
            label.center(),
            Align2::CENTER_CENTER,
            format!("{}  {}", i + 1, NAMES[i]),
            FontId::proportional(14. * scale),
            if on { BACKGROUND } else { TEXT },
        );
    }
    clicked
}
fn preview(ui: &mut Ui, selected: &mut usize, keys: &b::Keys) -> bool {
    ui.heading("Состояние мыши");
    let mut clicked = diagram(ui, selected, keys);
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
                    clicked = true;
                    *selected = i
                }
            }
        });
    }
    clicked
}
impl Editor {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some() || self.recording.is_some()
    }
    pub(super) fn load_layout(&mut self, layout: b::Layout) {
        self.draft = layout;
        self.confirm = false;
        self.cursor = 0;
        self.message.clear();
        self.initialized = true;
    }
    pub(super) fn recording(&self) -> bool {
        self.recording.is_some()
    }
    pub(super) fn pause(&mut self) {
        if let Some(r) = &mut self.recording {
            r.stop()
        }
    }
    pub(super) fn model(&mut self, ui: &mut Ui, raw: Option<b::Keys>) -> bool {
        if !self.initialized {
            if let Ok(last) = b::Layout::local(0, None) {
                self.draft = last;
            }
            if let Some(keys) = raw {
                self.draft.keys = keys;
            }
            self.initialized = true;
        }

        ui.add_enabled_ui(self.pending.is_none() && self.recording.is_none(), |ui| {
            preview(ui, &mut self.selected, &self.draft.keys)
        })
        .inner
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
                    for i in 1..=4 {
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
            panel().show(ui, |ui| {
                edit(
                    ui,
                    &mut self.draft,
                    &mut self.selected,
                    &mut self.recording,
                    &mut self.cursor,
                )
            });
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
            ui.small("Нижние кнопки переключают DPI и частоту опроса отдельно. При записи пустые назначения этих кнопок восстанавливаются.");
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
fn click_each_button() {
    for (expected, (x, y)) in [
        (151., 94.),
        (242., 54.),
        (179., 51.),
        (158., 164.),
        (192., 194.),
        (221., 81.),
        (61., 65.),
        (417., 42.),
        (61., 20.),
        (61., 165.),
        (61., 237.),
        (417., 108.),
    ]
    .into_iter()
    .enumerate()
    {
        let ctx = Context::default();
        let mut selected = 6;
        let point = pos2(x, y);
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
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(480., 400.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    diagram(ui, &mut selected, &b::Layout::default().keys);
                },
            );
            output.textures_delta.clear();
        }

        assert_eq!(selected, expected % 6);
    }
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
            diagram(ui, &mut selected, &layout.keys);
            edit(ui, &mut layout, &mut selected, &mut None, &mut 0);
        });
    });
    output.textures_delta.clear();
    assert_eq!(selected, 5);
    assert_eq!(title([33, 3, 62, 0]), "Ctrl+Shift+F5");
}
