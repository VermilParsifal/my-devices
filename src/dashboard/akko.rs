//! USB editor for the ANSI 98-key board. Work stays local until explicit commit.
use super::*;
mod macros;
mod protocol;
use macros::{Sequence, Step};
use protocol::{Bank, Job, Key, Result};

const ROWS: [&[usize]; 6] = [
    &[
        0, 12, 18, 24, 30, 36, 42, 48, 54, 60, 66, 72, 78, 84, 90, 96, 102,
    ],
    &[
        1, 7, 13, 19, 25, 31, 37, 43, 49, 55, 61, 67, 73, 79, 85, 91, 97, 103,
    ],
    &[
        2, 8, 14, 20, 26, 32, 38, 44, 50, 56, 62, 68, 74, 80, 86, 92, 98, 104,
    ],
    &[3, 9, 15, 21, 27, 33, 39, 45, 51, 57, 63, 69, 81, 87, 93, 99],
    &[
        4, 16, 22, 28, 34, 40, 46, 52, 58, 64, 70, 76, 82, 88, 94, 100, 105,
    ],
    &[5, 17, 23, 41, 53, 59, 71, 77, 83, 89, 95, 101],
];
// Physical legends must not move when a key is reassigned.
const LEGENDS: [u8; 106] = [
    41, 53, 43, 57, 225, 224, 0, 30, 20, 4, 100, 0, 58, 31, 26, 22, 29, 227, 59, 32, 8, 7, 27, 226,
    60, 33, 21, 9, 6, 0, 61, 34, 23, 10, 25, 0, 62, 35, 28, 11, 5, 44, 63, 36, 24, 13, 17, 0, 64,
    37, 12, 14, 16, 230, 65, 38, 18, 15, 54, 0, 66, 39, 19, 51, 55, 101, 67, 45, 47, 52, 56, 228,
    68, 46, 48, 50, 229, 80, 69, 42, 49, 40, 82, 81, 76, 83, 95, 92, 89, 79, 73, 84, 96, 93, 90,
    98, 75, 85, 97, 94, 91, 99, 78, 86, 87, 88,
];
const MEDIA: &[(u16, &str)] = &[
    (0xcd, "Пуск / пауза"),
    (0xb5, "Следующий"),
    (0xb6, "Предыдущий"),
    (0xb7, "Стоп"),
    (0xe2, "Без звука"),
    (0xe9, "Громче"),
    (0xea, "Тише"),
    (0x192, "Калькулятор"),
    (0x194, "Проводник"),
    (0x223, "Домой"),
];
fn name(code: u8) -> String {
    match code {
        4..=29 => char::from(b'A' + code - 4).to_string(),
        30..=39 => ((code - 29) % 10).to_string(),
        40..=57 => [
            "Enter", "Esc", "Back", "Tab", "Space", "-", "=", "[", "]", "\\", "#", ";", "'", "~",
            ",", ".", "/", "Caps",
        ][(code - 40) as usize]
            .into(),
        58..=69 => format!("F{}", code - 57),
        70..=88 => [
            "PrtSc", "Scroll", "Pause", "Ins", "Home", "PgUp", "Del", "End", "PgDn", "→", "←", "↓",
            "↑", "Num", "N /", "N *", "N -", "N +", "N Ent",
        ][(code - 70) as usize]
            .into(),
        89..=98 => format!("N {}", (code - 88) % 10),
        99..=103 => ["N .", "ISO", "Menu", "Power", "N ="][(code - 99) as usize].into(),
        104..=115 => format!("F{}", code - 91),
        224..=231 => [
            "Ctrl", "Shift", "Alt", "Win", "RCtrl", "RShift", "RAlt", "RWin",
        ][(code - 224) as usize]
            .into(),
        240..=244 => format!("Мышь {}", code - 239),
        _ => format!("HID {code}"),
    }
}
fn legend(i: usize) -> String {
    if i == 59 {
        "Fn".into()
    } else {
        name(LEGENDS[i])
    }
}
fn action(k: Key, layer: usize) -> String {
    match k {
        [0, 0, 0, 0] => if layer == 0 {
            "Отключена"
        } else {
            "Основной слой"
        }
        .into(),
        [0, 0, v, 0] => name(v),
        [3, 0, a, b] => MEDIA
            .iter()
            .find(|(v, _)| *v == u16::from_le_bytes([a, b]))
            .map_or_else(
                || format!("Медиа {}", u16::from_le_bytes([a, b])),
                |(_, s)| s.to_string(),
            ),
        [9, m, i, 0] => format!(
            "Макрос {} · {}",
            i as usize + 1,
            ["Повтор", "Переключатель", "Пока нажата"]
                .get(m as usize)
                .unwrap_or(&"Другой")
        ),
        protocol::FN => "Fn".into(),
        _ => format!("Функция Akko · {:02X?}", k),
    }
}

#[derive(Default)]
pub(super) struct Editor {
    pending: Option<Receiver<Result<Bank>>>,
    work: Option<Work>,
    message: String,
    error: bool,
    confirm: bool,
    writing: bool,
    local: bool,
}
struct Work {
    original: Bank,
    draft: Bank,
    tab: usize,
    layer: usize,
    slot: usize,
    cell: usize,
    mode: u8,
    seq: Option<Sequence>,
    delay: u16,
}
impl Work {
    fn new(bank: Bank) -> Self {
        Self {
            seq: Sequence::decode(&bank.cells[0]).ok(),
            original: bank.clone(),
            draft: bank,
            tab: 0,
            layer: 0,
            slot: 90,
            cell: 0,
            mode: 0,
            delay: 40,
        }
    }
    fn dirty(&self) -> bool {
        self.original != self.draft || self.invalid()
    }
    fn invalid(&self) -> bool {
        self.seq.as_ref().is_some_and(|s| s.encode().is_err())
    }
    fn select_cell(&mut self, i: usize) {
        self.cell = i;
        self.seq = Sequence::decode(&self.draft.cells[i]).ok();
    }
}
impl Drop for Editor {
    fn drop(&mut self) {
        // Keep the process alive through a pending flash commit on tray exit.
        if self.writing
            && let Some(rx) = self.pending.take()
        {
            let _ = rx.recv();
        }
    }
}
impl Editor {
    pub fn open(&mut self, ctx: &Context, wired: bool) {
        if self.pending.is_none() && !self.work.as_ref().is_some_and(Work::dirty) {
            if !wired {
                self.local = true;
                self.confirm = false;
                self.work = Bank::local(false).ok().map(Work::new);
                self.error = false;
                self.message = if self.work.is_some() {
                    "Копия на ПК · для записи подключи USB, нажми Fn + U и прочитай клавиатуру."
                } else {
                    "Для первого чтения подключи клавиатуру по USB и нажми Fn + U."
                }
                .into();
                return;
            }
            self.start(ctx, Job::Read)
        }
    }
    fn start(&mut self, ctx: &Context, job: Job) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.local = false;
        self.writing = matches!(job, Job::Write(..) | Job::Switch(..));
        if matches!(job, Job::Read) {
            self.work = None;
        }
        self.confirm = false;
        self.pending = Some(rx);
        self.error = false;
        self.message = match job {
            Job::Read => "Читаю профили и макросы по USB…",
            Job::Switch(..) => "Переключаю профиль… Не отключай кабель.",
            Job::Write(..) => {
                "Записываю и проверяю данные · около 9 с на блок. Не отключай кабель."
            }
        }
        .into();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(protocol::run(job));
            ctx.request_repaint();
        });
    }
    pub fn show(&mut self, ui: &mut Ui, charge: Option<u8>, connection: Presence) -> bool {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(Ok(b)) => {
                    self.work = Some(Work::new(b));
                    self.pending = None;
                    self.message = "Данные сверены с клавиатурой".into();
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ui.ctx().request_repaint_after(Duration::from_millis(250));
                }
                err => {
                    self.message = if let Ok(Err(s)) = err {
                        s
                    } else {
                        "Ошибка чтения Akko".into()
                    };
                    self.error = true;
                    self.pending = None;
                }
            }
        }
        let busy = self.pending.is_some();
        let dirty = self.work.as_ref().is_some_and(Work::dirty);
        let mut job = None;
        let back = ui
            .horizontal_wrapped(|ui| {
                let back = ui.button("← Устройства").clicked();
                ui.heading("Akko 3098B");
                if ui
                    .add_enabled(!busy && !dirty, egui::Button::new("Прочитать по USB"))
                    .clicked()
                {
                    job = Some(Job::Read)
                }
                if matches!(connection, Presence::Bluetooth) {
                    ui.colored_label(READY, "Bluetooth");
                }
                ui.colored_label(
                    MUTED,
                    charge.map_or_else(
                        || match connection {
                            Presence::Receiver => "Заряд · приёмник не сообщает".into(),
                            _ => "Заряд · нет данных".into(),
                        },
                        |v| format!("Заряд · {v}%"),
                    ),
                );
                back
            })
            .inner;
        ui.horizontal_wrapped(|ui| {
            if busy {
                ui.spinner();
            }
            ui.colored_label(if self.error { SUN } else { MUTED }, &self.message);
        });
        if !busy && let Some(w) = &mut self.work {
            let p = w.draft.active as usize;
            ui.add_space(6.);
            panel().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label("Профиль");
                    for i in 0..4 {
                        if ui
                            .add_enabled(
                                !dirty,
                                egui::Button::selectable(p == i, format!("  {}  ", i + 1)),
                            )
                            .on_hover_text(if self.local{"Открыть в копии"}else{"Переключить на клавиатуре"})
                            .clicked()
                            && i != p
                        {
                            if self.local {
                                w.original.active=i as u8;
                                w.draft.active=i as u8;
                            } else {
                                job = Some(Job::Switch(w.original.clone(), i as u8));
                            }
                        }
                    }
                    ui.separator();
                    ui.colored_label(MUTED, format!("Профиль · {} Гц", 1000 / w.draft.rates[w.draft.active as usize] as u16))
                        .on_hover_text("Значение из профиля. Фактическая частота соединения не измеряется.");
                    ui.colored_label(MUTED, if self.local{"Копия на ПК"}else{"USB · прошивка 2.12"});
                });
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    for (i, s) in ["Клавиши", "Макросы", "Подсветка", "Копии"]
                        .into_iter()
                        .enumerate()
                    {
                        ui.selectable_value(&mut w.tab, i, s);
                    }
                });
                ui.add_space(10.);
                match w.tab {
                    0 => w.keys(ui),
                    1 => w.macros(ui),
                    2 => lighting(ui, &mut w.draft.light),
                    _ => {
                        if self.local {ui.label("Сохрани изменения кнопкой внизу. Затем прочитай клавиатуру по USB и загрузи сохранённые настройки.");} else if let Some(r) = w.copies(ui) {
                            self.error = r.is_err();
                            self.message = r.unwrap_or_else(|s| s);
                        }
                    }
                }
            });
            ui.add_space(10.);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        w.dirty() && !w.invalid(),
                        egui::Button::new(if self.local{"Сохранить на ПК"}else{"Записать в клавиатуру"}).min_size(vec2(174., 32.)),
                    )
                    .clicked()
                {
                    if self.local {
                        match w.original.validate(&w.draft).and_then(|_|w.draft.persist(false)){
                            Ok(())=>{w.original=w.draft.clone(); self.error=false;self.message="Копия обновлена. Для переноса подключи USB и загрузи её через «Копии».".into();}
                            Err(e)=>{self.error=true;self.message=e;}
                        }
                    }else{self.confirm = true;}
                }
                if ui
                    .add_enabled(w.dirty(), egui::Button::new("Отменить правки"))
                    .clicked()
                {
                    w.draft = w.original.clone();
                    w.select_cell(w.cell);
                }
                if w.dirty() {
                    ui.colored_label(SUN, "Есть изменения · переключение профиля приостановлено");
                }
            });
            if self.confirm {
                let modal =
                    egui::Modal::new(egui::Id::unique("akko-confirm")).show(ui.ctx(), |ui| {
                        ui.set_width(430.);
                        ui.heading(format!("Записать профиль {}?", p + 1));
                        let cells: Vec<_> = w
                            .original
                            .cells
                            .iter()
                            .zip(&w.draft.cells)
                            .enumerate()
                            .filter_map(|(i, (a, b))| (a != b).then_some((i + 1).to_string()))
                            .collect();
                        if !cells.is_empty() {
                            ui.colored_label(
                                SUN,
                                format!("Общие макросы для всех профилей · {}", cells.join(", ")),
                            );
                        }
                        if w.original.light != w.draft.light {
                            ui.label("Изменится подсветка");
                        }
                        egui::ScrollArea::vertical()
                            .max_height(230.)
                            .show(ui, |ui| {
                                for i in 0..2 {
                                    for &slot in ROWS.iter().flat_map(|r| r.iter()) {
                                        let a = w.original.selected()[i][slot];
                                        let b = w.draft.selected()[i][slot];
                                        if a != b {
                                            ui.label(format!(
                                                "{}{} · {} → {}",
                                                if i == 1 { "Fn + " } else { "" },
                                                legend(slot),
                                                action(a, i),
                                                action(b, i)
                                            ));
                                        }
                                    }
                                }
                            });
                        ui.label("Сохранится копия. Оставь USB подключённым до конца проверки.");
                        ui.horizontal(|ui| {
                            if ui.button("Записать").clicked() {
                                job = Some(Job::Write(w.original.clone(), w.draft.clone()));
                                self.confirm = false;
                            }
                            if ui.button("Отмена").clicked() {
                                self.confirm = false;
                            }
                        });
                    });
                if modal.should_close() {
                    self.confirm = false;
                }
            }
        }
        if let Some(j) = job {
            self.start(ui.ctx(), j)
        }
        back
    }
}

// Half and quarter units keep the nav cluster in line with the number pad.
fn keyboard(ui: &mut Ui, layer: Option<(&[Key], usize, usize)>) -> Option<usize> {
    let mut click = None;
    egui::ScrollArea::horizontal()
        .id_salt("akko-board")
        .show(ui, |ui| {
            let unit = (ui.available_width() / 20.5).clamp(39., 56.);
            let (rect, _) = ui.allocate_exact_size(vec2(unit * 20.5, 249.), Sense::hover());
            for (row, keys) in ROWS.iter().enumerate() {
                let mut x = 0.;
                for &slot in *keys {
                    if slot == 85 || slot == 86 || slot == 87 || slot == 88 || slot == 95 {
                        x = 16.5
                    }
                    if slot == 82 {
                        x = 14.25
                    }
                    if slot == 77 {
                        x = 13.25
                    }
                    if row == 0 && matches!(slot, 12 | 36 | 60 | 84) {
                        x += 0.5
                    }
                    let width = match slot {
                        79 | 95 => 2.,
                        2 | 80 => 1.5,
                        3 | 76 => 1.75,
                        4 | 81 => 2.25,
                        41 => 6.25,
                        5 | 17 | 23 => 1.25,
                        _ => 1.,
                    };
                    let h = if matches!(slot, 104 | 105) { 75. } else { 36. };
                    let y = 40. * row as f32 + if row > 0 { 8. } else { 0. };
                    let r = Rect::from_min_size(
                        rect.min + vec2(x * unit, y),
                        vec2(width * unit - 4., h),
                    );
                    x += width;
                    let title = legend(slot);
                    let response =
                        ui.interact(r, ui.scope_id().with(("key", slot)), Sense::click());
                    let selected = layer.is_some_and(|(_, _, i)| i == slot);
                    let fill = if selected {
                        Color32::from_rgb(40, 77, 101)
                    } else if response.hovered() {
                        OUTLINE
                    } else {
                        BACKGROUND
                    };
                    ui.painter().rect_filled(r, 6, fill);
                    if selected {
                        ui.painter()
                            .rect_stroke(r, 6, Stroke::new(1., SUN), StrokeKind::Inside);
                    }
                    let mut tip = title.clone();
                    if let Some((map, l, _)) = layer {
                        let k = map[slot];
                        let label = action(k, l);
                        tip = format!("{} · {}", title, label);
                        if (l == 0 && slot != 59 && k != [0, 0, LEGENDS[slot], 0])
                            || (l == 1 && k != [0; 4])
                        {
                            ui.painter()
                                .circle_filled(r.right_bottom() - vec2(6., 6.), 2., SUN);
                        }
                    }
                    ui.painter().text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        title,
                        FontId::proportional(11.),
                        if selected { SUN } else { TEXT },
                    );
                    if response.on_hover_text(tip).clicked() && slot != 59 {
                        click = Some(slot)
                    }
                }
            }
        });
    click
}

fn choices(ui: &mut Ui, mouse: bool) -> Option<u8> {
    let mut choice = None;
    for group in [
        4..=29,
        30..=39,
        40..=57,
        58..=69,
        104..=115,
        70..=82,
        83..=103,
        224..=231,
        240..=244,
    ] {
        if !mouse && *group.start() == 240 {
            break;
        }
        ui.horizontal_wrapped(|ui| {
            for k in group {
                if ui.button(name(k)).clicked() {
                    choice = Some(k);
                    ui.close();
                }
            }
        });
    }
    choice
}
impl Work {
    fn copies(&mut self, ui: &mut Ui) -> Option<Result<String>> {
        ui.label(
            "Сохраняются четыре раскладки, общие макросы и подсветка. Копия входит в экспорт.",
        );
        ui.label("Загрузка заменит в редакторе активную раскладку, подсветку и общие макросы.");
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.invalid(), egui::Button::new("Сохранить на ПК"))
                .clicked()
            {
                return Some(
                    self.original
                        .validate(&self.draft)
                        .and_then(|_| self.draft.persist(false))
                        .map(|_| "Сохранено · Akko/profiles.json".into()),
                );
            }
            for (label, backup) in [("Загрузить с ПК", false), ("До записи", true)]
            {
                if ui
                    .add_enabled(!self.dirty(), egui::Button::new(label))
                    .clicked()
                {
                    return Some(self.original.load(backup).map(|b| {
                        self.draft = b;
                        self.select_cell(self.cell);
                        "Копия загружена только в редактор".into()
                    }));
                }
            }
            None
        })
        .inner
    }
    fn keys(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.layer, 0, "Основной");
            ui.selectable_value(&mut self.layer, 1, "Fn");
            ui.colored_label(MUTED, "Точка · есть назначение поверх базовой клавиши");
        });
        let l = self.layer;
        let p = self.draft.active as usize;
        if let Some(slot) = keyboard(ui, Some((&self.draft.layers[p][l], l, self.slot))) {
            self.slot = slot
        }
        let slot = self.slot;
        let current = &mut self.draft.layers[p][l][slot];
        if matches!(current[0], 10 | 13 | 14) {
            ui.label(format!(
                "Fn + {} · системная функция Akko защищена от замены",
                legend(slot)
            ));
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.heading(format!(
                "{}{}  →  {}",
                if l == 1 { "Fn + " } else { "" },
                legend(slot),
                action(*current, l)
            ));
            if ui.button("Как в памяти").clicked() {
                *current = self.original.layers[p][l][slot];
            }
            if ui
                .button(if l == 0 {
                    "По надписи"
                } else {
                    "Основной слой"
                })
                .clicked()
            {
                *current = if l == 0 {
                    [0, 0, LEGENDS[slot], 0]
                } else {
                    [0; 4]
                };
            }
            if l == 0 && ui.button("Отключить клавишу").clicked() {
                *current = [0; 4];
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.menu_button("Клавиша", |ui| {
                ui.set_width(400.);
                if let Some(k) = choices(ui, false) {
                    *current = [0, 0, k, 0]
                }
            });
            ui.menu_button("Мультимедиа", |ui| {
                for &(id, label) in MEDIA {
                    if ui.button(label).clicked() {
                        let [a, b] = id.to_le_bytes();
                        *current = [3, 0, a, b];
                        ui.close();
                    }
                }
            });
            ui.menu_button("Макрос", |ui| {
                let mut count = 0;
                for (i, c) in self.draft.cells.iter().enumerate() {
                    if c.iter().any(|&x| x != 0) && Sequence::decode(c).is_ok() {
                        count += 1;
                        if ui.button(format!("Макрос {}", i + 1)).clicked() {
                            *current = [9, self.mode, i as u8, 0];
                            ui.close();
                        }
                    }
                }
                if count == 0 {
                    ui.label("Создай последовательность на вкладке «Макросы»");
                }
            });
            if current[0] == 9 {
                for (i, s) in ["Повтор", "Переключатель", "Пока нажата"]
                    .into_iter()
                    .enumerate()
                {
                    if ui.selectable_value(&mut current[1], i as u8, s).clicked() {
                        self.mode = i as u8;
                    }
                }
            }
        });
        ui.small("Fn защищена. Аппаратные сочетания подключения и системные функции могут иметь приоритет.");
    }

    fn macros(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Общие ячейки");
            for (i, cell) in self.draft.cells.iter().enumerate() {
                let text =
                    RichText::new(format!("{}", i + 1)).color(if cell.iter().any(|&x| x != 0) {
                        READY
                    } else {
                        MUTED
                    });
                if ui
                    .add_enabled(
                        !self.invalid(),
                        egui::Button::selectable(self.cell == i, text),
                    )
                    .clicked()
                {
                    self.cell = i;
                    self.seq = Sequence::decode(cell).ok();
                }
            }
        });
        let idx = self.cell;
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("Макрос {}", idx + 1));
            if ui.button("Как в памяти").clicked() {
                self.draft.cells[idx] = self.original.cells[idx].clone();
                self.select_cell(idx);
            }
            if self.seq.is_some() && ui.button("Очистить").clicked() {
                self.seq = Some(Sequence {
                    repeat: 1,
                    steps: vec![],
                });
            }
            ui.small("Назначение · Клавиши → Макрос");
        });
        let Some(seq) = &mut self.seq else {
            ui.colored_label(
                SUN,
                "Неизвестный формат. Ячейка доступна только для чтения.",
            );
            return;
        };
        ui.horizontal_wrapped(|ui| {
            ui.label("Повторов");
            ui.add(egui::DragValue::new(&mut seq.repeat).range(1..=999));
            ui.label("Пауза после события");
            ui.add(
                egui::DragValue::new(&mut self.delay)
                    .range(0..=65535)
                    .suffix(" мс"),
            );
            ui.menu_button("+ Добавить нажатие", |ui| {
                ui.set_width(400.);
                if let Some(code) = choices(ui, true) {
                    for down in [true, false] {
                        seq.steps.push(Step {
                            code,
                            down,
                            delay: self.delay,
                        });
                    }
                }
            });
        });
        let mut change = None;
        egui::ScrollArea::vertical()
            .id_salt("macro-steps")
            .max_height(260.)
            .show(ui, |ui| {
                let count = seq.steps.len();
                for (i, s) in seq.steps.iter_mut().enumerate() {
                    ui.push_id(i, |ui| {
                        ui.horizontal(|ui| {
                            ui.add_sized([40., 22.], egui::Label::new(format!("{}", i + 1)));
                            ui.menu_button(name(s.code), |ui| {
                                ui.set_width(400.);
                                if let Some(k) = choices(ui, true) {
                                    s.code = k;
                                }
                            });
                            ui.selectable_value(&mut s.down, true, "Нажать");
                            ui.selectable_value(&mut s.down, false, "Отпустить");
                            ui.add(
                                egui::DragValue::new(&mut s.delay)
                                    .range(0..=65535)
                                    .suffix(" мс"),
                            );
                            if ui.add_enabled(i > 0, egui::Button::new("↑")).clicked() {
                                change = Some((i, i - 1));
                            }
                            if ui
                                .add_enabled(i + 1 < count, egui::Button::new("↓"))
                                .clicked()
                            {
                                change = Some((i, i + 1));
                            }
                            if ui.button("Удалить").clicked() {
                                change = Some((i, i));
                            }
                        })
                    });
                }
            });
        if let Some((i, j)) = change {
            if i == j {
                seq.steps.remove(i);
            } else {
                seq.steps.swap(i, j)
            }
        }
        match seq.encode() {
            Ok(bytes) => {
                self.draft.cells[idx] = bytes;
                ui.small(format!(
                    "Событий · {} из 62. Для комбинаций переставь нажатия и отпускания стрелками.",
                    seq.steps.len()
                ));
            }
            Err(e) => {
                ui.colored_label(SUN, e);
            }
        }
    }
}

fn lighting(ui: &mut Ui, light: &mut [u8; 7]) {
    const MODES: [&str; 25] = [
        "Выключено",
        "Постоянный",
        "Дыхание",
        "Неон",
        "Волна",
        "Рябь",
        "Капли",
        "Змейка",
        "Отклик",
        "Схождение",
        "Синусоида",
        "Калейдоскоп",
        "Линии",
        "Свой рисунок",
        "Лазер",
        "Круги",
        "Сияние",
        "Дождь",
        "Метеор",
        "Затухание",
        "Музыка",
        "Экран",
        "Спектр",
        "Поезд",
        "Фейерверк",
    ];
    let [mode, speed, level, flags, r, g, b] = light;
    ui.horizontal_wrapped(|ui| {
        for (i, label) in MODES.iter().enumerate() {
            if matches!(i, 13 | 20..=22) {
                continue;
            }
            if ui.selectable_value(mode, i as u8, *label).changed() {
                *flags = if *flags & 15 == 7 { 7 } else { 8 };
                *speed = (*speed).min(4);
            }
        }
    });
    if *mode == 0 {
        return;
    }
    if matches!(*mode,13|20..=22|25..) {
        ui.label("Для редактирования выбери встроенный эффект");
        return;
    }
    ui.add_space(8.);
    let mut rgb = [*r, *g, *b];
    ui.horizontal_wrapped(|ui| {
        ui.label("Цвет");
        if ui.color_edit_button_srgb(&mut rgb).changed() {
            [*r, *g, *b] = rgb;
            *flags = (*flags & 0xf0) | 8;
        }
        ui.monospace(format!("#{r:02X}{g:02X}{b:02X}"));
        for (id, text) in [(8, "RGB"), (7, "Радуга")] {
            if ui.selectable_label(*flags & 15 == id, text).clicked() {
                *flags = (*flags & 0xf0) | id
            }
        }
    });
    ui.add(egui::Slider::new(level, 0..=4).text("Яркость"));
    if *mode > 1 {
        let mut v = 4u8.saturating_sub(*speed);
        if ui
            .add(egui::Slider::new(&mut v, 0..=4).text("Скорость"))
            .changed()
        {
            *speed = 4 - v;
        }
    }
    if matches!(*mode, 4 | 7 | 11 | 15 | 24) {
        let mut opt = *flags >> 4;
        if ui
            .add(
                egui::Slider::new(&mut opt, 0..=if *mode == 4 { 3 } else { 1 }).text("Направление"),
            )
            .changed()
        {
            *flags = (*flags & 15) | (opt << 4)
        }
    }
    ui.small("Цвет, скорость и направление зависят от эффекта. Изменения применятся после записи.");
}

#[test]
fn physical_map() {
    let slots: std::collections::HashSet<_> = ROWS.iter().flat_map(|r| r.iter().copied()).collect();
    assert_eq!(slots.len(), 98);
    assert!(slots.iter().all(|&s| s == 59 || LEGENDS[s] != 0));
    assert_eq!(legend(90), "Ins");
    assert_eq!(legend(101), "N .");
    assert_eq!(name(115), "F24");
}

#[test]
fn akko_tabs_read_only_until_edited() {
    let ctx = Context::default();
    let bank = Bank {
        active: 0,
        rates: [1; 4],
        layers: std::array::from_fn(|_| [vec![[0; 4]; 128], vec![[0; 4]; 128]]),
        light: [1, 4, 1, 8, 80, 227, 194],
        cells: vec![vec![0; 256]; protocol::CELLS],
    };
    let mut e = Editor::default();
    e.work = Some(Work::new(bank.clone()));
    for width in [540., 1064.] {
        for tab in 0..4 {
            e.work.as_mut().unwrap().tab = tab;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 800.))),
                    ..Default::default()
                },
                |ui| {
                    e.show(ui, None, Presence::Receiver);
                    assert!(
                        ui.min_rect().width() <= width + 1.,
                        "tab {tab} width {} > {width}",
                        ui.min_rect().width()
                    );
                },
            );
            out.textures_delta.clear();
            assert_eq!(bank, e.work.as_ref().unwrap().draft);
        }
    }
}
