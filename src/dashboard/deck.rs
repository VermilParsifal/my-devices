//! AJAZZ AKP153R. The LCD strip occupies column six and has no switches.
use super::*;
use serde::{Deserialize, Serialize};
use std::{fs, path::Path, sync::Arc};
mod actions;
mod hid;
mod profiles;
mod render;
mod stats;
mod worker;
use profiles::*;
use worker::Request;
type Pos = (usize, usize);
fn test_label(i: usize) -> String {
    if i % 6 == 5 {
        ["A", "B", "C"][i / 6].into()
    } else {
        (i / 6 * 5 + i % 6 + 1).to_string()
    }
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub struct Editor {
    client: worker::Client,
    book: Book,
    pos: Pos,
    idx: usize,
    enabled: bool,
    test: bool,
    message: String,
    file: String,
    clipboard: Option<Key>,
    textures: [Option<(Key, String, egui::TextureHandle)>; 18],
}
fn blank() -> Book {
    let mut b = Book {
        brightness: 70,
        sleep_min: 15,
        ..Default::default()
    };
    b.add(None);
    b
}
impl Editor {
    pub fn new(mic: microphone::Client) -> Self {
        let client = worker::Client::start(mic);
        let mut message = String::new();
        let book = if dir().join("profiles.json").exists() {
            Book::load().unwrap_or_else(|e| {
                message = e;
                blank()
            })
        } else {
            blank()
        };
        let enabled = message.is_empty() && dir().join("enabled").is_file();
        if enabled {
            let _ = client
                .tx
                .send(Request::Apply(Arc::new(book.clone()), (0, 0)));
        }
        Self {
            client,
            book,
            pos: (0, 0),
            idx: 0,
            enabled,
            test: false,
            message,
            file: String::new(),
            clipboard: None,
            textures: Default::default(),
        }
    }
    fn send(&self, r: Request) {
        let _ = self.client.tx.send(r);
    }
    fn save(&mut self) -> Result<(), String> {
        self.book.validate()?;
        let mut b = self.book.clone();
        b.images
            .retain(|id, _| b.pages.values().flatten().any(|k| &k.image == id));
        write("profiles.json", &serde_json::to_vec(&b).map_err(err)?)?;
        if self.enabled {
            self.send(Request::Apply(Arc::new(b), self.pos))
        }
        Ok(())
    }
    fn switch(&mut self) {
        let result = if self.enabled {
            self.send(Request::Stop);
            self.enabled = false;
            self.test = false;
            fs::remove_file(dir().join("enabled")).map_err(err)
        } else {
            self.save().and_then(|_| write("enabled", b"1")).map(|_| {
                self.enabled = true;
                self.send(Request::Apply(Arc::new(self.book.clone()), self.pos))
            })
        };
        self.message = result.err().unwrap_or_default();
    }
    fn tiles(&mut self, ui: &mut Ui, status: &worker::Status) {
        let size = ((ui.available_width() - 65.) / 6.).clamp(42., 85.);
        let (area, _) =
            ui.allocate_exact_size(vec2(size * 6. + 58., size * 3. + 16.), Sense::hover());
        let strip = area.min + vec2(size * 5. + 58., 0.);
        ui.painter().rect_filled(
            Rect::from_min_size(strip, vec2(size, size * 3. + 16.)),
            5.,
            Color32::BLACK,
        );
        for (i, k) in self.book.keys(self.pos).iter().enumerate() {
            let x = i % 6;
            let y = i / 6;
            let side = x == 5;
            let min = area.min
                + vec2(
                    if side {
                        size * 5. + 58.
                    } else {
                        x as f32 * (size + 8.)
                    },
                    y as f32 * (size + 8.),
                );
            let rect = Rect::from_min_size(min, Vec2::splat(size));
            let r = ui.interact(rect, ui.scope_id().with(("ajazz", i)), Sense::click());
            if r.clicked() {
                self.idx = i;
                self.file.clear()
            }
            let value = if self.pos == status.pos {
                &status.values[i][..]
            } else {
                ""
            };

            let slot = &mut self.textures[i];
            if !slot
                .as_ref()
                .is_some_and(|(prev, v, _)| prev == k && v == value)
            {
                let img = render::tile(&self.book, k, value);
                let texture = ui.ctx().load_texture(
                    format!("akp{i}"),
                    egui::ColorImage::from_rgb([85, 85], img.as_raw()),
                    egui::TextureOptions::LINEAR,
                );
                *slot = Some((k.clone(), value.to_owned(), texture));
            }
            let color = if self.test && !side && status.tested & (1 << (i / 6 * 5 + i % 6)) != 0 {
                READY
            } else if i == self.idx {
                SUN
            } else if r.hovered() {
                READY
            } else {
                OUTLINE
            };
            let p = ui.painter();
            let inner = if side { rect } else { rect.shrink(4.) };
            p.rect_filled(rect, 6., Color32::BLACK);
            p.image(
                slot.as_ref().unwrap().2.id(),
                inner,
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                Color32::WHITE,
            );
            if !side || i == self.idx || r.hovered() {
                p.rect_stroke(
                    rect,
                    5.,
                    Stroke::new(if i == self.idx { 2. } else { 1. }, color),
                    egui::StrokeKind::Inside,
                );
            }
            if k.action.is_empty() && k.title.is_empty() && k.image.is_empty() {
                p.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    if side {
                        format!("Зона {}", y + 1)
                    } else {
                        (y * 5 + x + 1).to_string()
                    },
                    FontId::proportional(12.),
                    MUTED,
                );
            }
        }
    }
    fn settings(&mut self, ui: &mut Ui) {
        let side = self.idx % 6 == 5;
        let key = if side {
            format!("Боковой экран · зона {}", self.idx / 6 + 1)
        } else {
            format!("Кнопка {}", self.idx / 6 * 5 + self.idx % 6 + 1)
        };
        ui.heading(key);
        let names: Vec<_> = self
            .book
            .profiles
            .iter()
            .map(|p| (&p.name, p.pages.len()))
            .collect();
        let id = &self.book.profiles[self.pos.0].pages[self.pos.1];
        let k = &mut self.book.pages.get_mut(id).unwrap()[self.idx];
        ui.horizontal_wrapped(|ui| {
            if ui.button("Копировать").clicked() {
                self.clipboard = Some(k.clone())
            }
            if let Some(c) = &self.clipboard
                && (!side || c.action.is_empty() || stats::dynamic(&c.action))
                && ui.button("Вставить").clicked()
            {
                *k = c.clone()
            }
            if ui.button("Очистить").clicked() {
                *k = Key::default()
            }
        });
        ui.add_space(8.);
        egui::ComboBox::from_id_salt("deck_action")
            .selected_text(k.label())
            .width(210.)
            .show_ui(ui, |ui| {
                for &(id, title) in ACTIONS {
                    if side && !id.is_empty() && !stats::dynamic(id) {
                        continue;
                    }
                    if ui.selectable_label(k.action == id, title).clicked() {
                        k.action = id.into();
                        k.value.clear()
                    }
                }
            });
        ui.label("Подпись");
        ui.text_edit_singleline(&mut k.title);
        let hint = match k.action.as_str() {
            "hotkey" => "Например, Ctrl+F12, Insert",
            "website" => "https://…",
            "open" => "Полный путь к .exe",
            "soundpadplay" => "Номер звука",
            "brightness" => "Яркость 1–100",
            _ => "",
        };
        if !hint.is_empty() {
            ui.label(hint);
            ui.text_edit_singleline(&mut k.value);
            if k.action == "hotkey"
                && let Err(e) = actions::sequence(&k.value)
            {
                ui.colored_label(SUN, e);
            }
        }
        if k.action == "rotate" {
            egui::ComboBox::from_id_salt("deck_target")
                .selected_text(names.get(k.destination).map_or("Выбрать", |v| v.0.as_str()))
                .show_ui(ui, |ui| {
                    for (n, (name, _)) in names.iter().enumerate() {
                        if ui
                            .selectable_value(&mut k.destination, n, name.as_str())
                            .changed()
                        {
                            k.page = 0
                        }
                    }
                });
            if let Some((_, count)) = names.get(k.destination) {
                ui.horizontal(|ui| {
                    ui.label("Страница");
                    let mut n = k.page + 1;
                    if ui
                        .add(egui::DragValue::new(&mut n).range(1..=*count))
                        .changed()
                    {
                        k.page = n - 1
                    }
                });
            }
        }
        if k.action == "save" || k.action == "record" {
            ui.label(if k.action == "save" {
                "Alt + F10"
            } else {
                "Alt + F9"
            });
        }
        ui.separator();
        ui.label("Иконка PNG или JPEG · путь или перетащи файл");
        let mut load = false;
        if let Some(path) = ui
            .ctx()
            .input(|i| i.raw.dropped_files.first().map(|f| f.path().to_owned()))
        {
            self.file = path.display().to_string();
            load = true;
        }
        ui.text_edit_singleline(&mut self.file);
        ui.horizontal(|ui| {
            if ui.button("Загрузить").clicked() || load {
                match render::load(Path::new(self.file.trim_matches('"'))) {
                    Ok(rgb) => {
                        let name = format!("image{}", self.book.images.len());
                        let mut id = name;
                        while self.book.images.contains_key(&id) {
                            id.push('_')
                        }
                        self.book.images.insert(id.clone(), rgb);
                        k.image = id;
                        self.file.clear();
                        self.message.clear()
                    }
                    Err(e) => self.message = e,
                }
            }
            if !k.image.is_empty() && ui.button("Убрать").clicked() {
                k.image.clear()
            }
        });
    }
    pub fn show(&mut self, ui: &mut Ui) -> bool {
        let status = self.client.status.lock().unwrap().clone();
        if self.enabled {
            ui.ctx().request_repaint_after(Duration::from_millis(250))
        }
        let back = ui
            .horizontal_wrapped(|ui| {
                let b = ui.button("← Устройства").clicked();
                ui.heading("AJAZZ AKP153R");
                if ui
                    .button(if self.enabled {
                        "Отключить"
                    } else {
                        "Включить управление"
                    })
                    .clicked()
                {
                    self.switch()
                }
                ui.label(if self.enabled {
                    &status.info
                } else {
                    "Управление выключено"
                });
                b
            })
            .inner;
        if back {
            return true;
        }
        ui.add_space(10.);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add(
                    egui::Slider::new(&mut self.book.brightness, 1..=100)
                        .text("Яркость")
                        .suffix("%"),
                )
                .changed()
                && self.enabled
            {
                self.send(Request::Light(self.book.brightness))
            }
            ui.label("Сон через");
            ui.add(
                egui::DragValue::new(&mut self.book.sleep_min)
                    .range(0..=240)
                    .suffix(" мин"),
            )
            .on_hover_text("0 — не гасить экран");
            if self.enabled {
                if ui
                    .button(if status.asleep {
                        "Разбудить"
                    } else {
                        "Сон"
                    })
                    .clicked()
                {
                    self.send(Request::Sleep(!status.asleep))
                }
                if ui.checkbox(&mut self.test, "Тест без действий").changed() {
                    self.send(Request::Test(self.test))
                }
                if ui.button("Показать страницу").clicked() {
                    self.send(Request::Page(self.pos))
                }
                if ui.button("Обновить экран").clicked() {
                    self.send(Request::Refresh)
                }
            }
        });
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            for (i, p) in self.book.profiles.iter().enumerate() {
                if ui.selectable_label(self.pos.0 == i, &p.name).clicked() {
                    self.pos = (i, 0)
                }
            }
            if ui.button("+ Профиль").clicked() {
                self.book.add(None);
                self.pos = (self.book.profiles.len() - 1, 0)
            }
        });
        ui.horizontal_wrapped(|ui| {
            let p = &mut self.book.profiles[self.pos.0];
            ui.add(egui::TextEdit::singleline(&mut p.name).desired_width(140.));
            ui.label("Страница");
            for i in 0..p.pages.len() {
                if ui
                    .selectable_label(self.pos.1 == i, (i + 1).to_string())
                    .clicked()
                {
                    self.pos.1 = i
                }
            }
            if ui.button("+").clicked() {
                self.pos.1 = p.pages.len();
                self.book.add(Some(self.pos.0))
            }
        });
        ui.add_space(12.);
        if ui.available_width() > 850. {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(578.);
                    self.tiles(ui, &status);
                });
                ui.vertical(|ui| self.settings(ui));
            });
        } else {
            self.tiles(ui, &status);
            self.settings(ui)
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui.button("Сохранить и применить").clicked() {
                self.message = self.save().err().unwrap_or_else(|| "Сохранено".into())
            }
            if ui.button("Отменить правки").clicked() {
                match Book::load() {
                    Ok(b) => {
                        self.book = b;
                        self.textures=Default::default();
                        self.clipboard=None;
                        self.pos = (0, 0);
                        self.message.clear();
                        if self.enabled {
                            self.send(Request::Light(self.book.brightness))
                        }
                    }
                    Err(e) => self.message = e,
                }
            }
            if self.enabled {
                ui.label(format!(
                    "Профиль {} / стр. {}   ·   отрисовка и отправка {:.1} мс   ·   всего {} пакетов графики",
                    status.pos.0 + 1,
                    status.pos.1 + 1,
                    status.last_ms,
                    status.packets
                ));
                if self.test {
                    ui.label(format!("Проверено {}/15", status.tested.count_ones()));
                }
                if let Some(i) = status.pressed {
                    ui.label(format!("Нажата кнопка {}", i / 6 * 5 + i % 6 + 1));
                }
            }
        });
        ui.label("15 кнопок слева · справа три зоны одного экрана. В режиме теста на устройстве показаны номера.");
        for s in [&self.message, &status.notice] {
            if !s.is_empty() {
                ui.colored_label(SUN, s);
            }
        }
        false
    }
}

#[cfg(test)]
mod tests;
