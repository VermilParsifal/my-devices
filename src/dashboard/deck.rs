//! AJAZZ AKP153R. The LCD strip occupies column six and has no switches.
use super::*;
use serde::{Deserialize, Serialize};
use std::{fs, path::Path, sync::Arc};
mod actions;
mod argus;
mod assets;
mod audio;
pub(super) use audio::{Defaults, Output, defaults, endpoints, fifine_endpoint, render_defaults, set_defaults, set_render_defaults};
mod audio_picker;
mod colors;
mod edit;
mod removal;
mod sensors;
mod shadow;
use edit::Drag;
mod glyphs;
mod hid;
mod icons;
mod media;
mod monitor;
mod neon;
mod osd;
mod profiles;
mod render;
mod stats;
mod vram;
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
    outputs: Vec<audio::Output>,
    nv: serde_json::Value,
    endpoint_input: bool,
    refreshed: Option<Instant>,
    neon: bool,
    assets: assets::Jobs,
    pack: Option<Vec<neon::Icon>>,
    atlas: Option<egui::TextureHandle>,
    icons: bool,
    backgrounds: bool,
    lock_panel: media::LockPanel,
    batch: media::Batch,
    colors: Option<colors::Picker>,
    removal: Option<removal::Pending>,
    second: bool,
    selection: u32,
    paint: [u8; 3],
    preview: Arc<Book>,
    live: bool,
    saved: Arc<Book>,
    navigation: u64,
    dirty: bool,
    page_file: String,
    test: bool,
    message: String,
    file: String,
    query: String,
    widgets: bool,
    clipboard: Option<Key>,
    continuous: bool,
    textures: [Option<(Key, String, egui::TextureHandle)>; 18],
}
fn blank() -> Book {
    let mut b = Book {
        brightness: 70,
        ..Default::default()
    };
    b.add(None);
    b
}
impl Editor {
    pub fn new(mic: microphone::Client, redmi:crate::redmi::Watch, screens: Option<presets::Controller>) -> Self {
        let client = worker::Client::with_buds(mic, Some(redmi), screens);
        let mut message = String::new();
        let book = if dir().join("profiles.json").exists() {
            Book::load(|book| {
                let keys = std::array::from_fn(|i| book.visual((0, 0), i));
                let _ = client.tx.send(Request::Prepare(Box::new(keys)));
            })
            .unwrap_or_else(|e| {
                let _ = client.tx.send(Request::Refresh);
                message = e;
                blank()
            })
        } else {
            blank()
        };
        Self::with_book(client, book, message)
    }
    fn with_book(client: worker::Client, book: Book, message: String) -> Self {
        let saved = Arc::new(book.clone());
        if message.is_empty() {
            let _ = client.tx.send(Request::Apply(saved.clone(), (0, 0)));
        }
        Self {
            client,
            book,
            pos: (0, 0),
            idx: 0,
            outputs: vec![],
            nv: shadow::config(),
            endpoint_input: false,
            refreshed: None,
            neon: false,
            assets: Default::default(),
            pack: None,
            atlas: None,
            icons: false,
            backgrounds: false,
            lock_panel: Default::default(),
            batch: Default::default(),
            colors: None,
            removal: None,
            second: false,
            selection: 0,
            paint: [22, 40, 66],
            preview: saved.clone(),
            live: message.is_empty(),
            saved,
            navigation: 0,
            dirty: false,
            page_file: String::new(),
            test: false,
            message,
            file: String::new(),
            query: String::new(),
            widgets: false,
            clipboard: None,
            continuous: false,
            textures: Default::default(),
        }
    }
    fn send(&self, r: Request) {
        let _ = self.client.tx.send(r);
    }
    fn snapshot(&self) -> Book {
        let mut b = self.book.clone();
        b.images.retain(|id, _| {
            self.book.lock_images().contains(&id)
                || b.pages
                    .values()
                    .flatten()
                    .any(|k| &k.image == id || &k.alternate == id)
                || b.backgrounds.values().any(|bg| {
                    &bg.side == id
                        || &bg.image == id
                        || bg.cells.values().any(|c| c == id)
                        || [&bg.image, &bg.strip].iter().any(|prefix| {
                            !prefix.is_empty() && id.starts_with(&format!("{prefix}-"))
                        })
                })
        });
        b.movies.retain(|id, _| b.images.contains_key(id));
        b
    }
    fn save(&mut self) -> Result<(), String> {
        self.book.validate()?;
        audio::remember(&mut self.book);
        let b = self.snapshot();
        write("profiles.json", &serde_json::to_vec(&b).map_err(err)?)?;
        self.saved = Arc::new(b);
        self.preview = self.saved.clone();
        self.live = true;
        self.dirty = false;
        self.send(Request::Apply(self.saved.clone(), self.pos));
        Ok(())
    }
    fn select(&mut self, pos: Pos) {
        self.selection = 0;
        self.second = false;
        self.pos = pos;
        self.page_file.clear();
        self.file.clear();
        if self
            .preview
            .profiles
            .get(pos.0)
            .is_some_and(|p| pos.1 < p.pages.len())
        {
            self.send(Request::Page(pos))
        }
    }
    fn tiles(&mut self, ui: &mut Ui, status: &worker::Status) {
        if self.continuous != status.continuous {
            self.continuous = status.continuous;
            self.textures = Default::default();
        }
        let size = ((ui.available_width() - 59.) / 6.).clamp(30., 80.).floor();
        let offset = ((ui.available_width() - size * 6. - 58.) * 0.5)
            .max(0.)
            .floor();
        let (area, _) =
            ui.allocate_exact_size(vec2(size * 6. + 58., size * 3. + 16.), Sense::hover());
        let area = area.translate(vec2(offset, 0.));
        let strip = area.min + vec2(size * 5. + 58., 0.);
        ui.painter().rect_filled(
            Rect::from_min_size(strip, vec2(size, size * 3. + 16.)),
            5.,
            Color32::BLACK,
        );
        let frames = self.book.frames(self.pos);
        let movie = if self.test {
            None
        } else {
            self.book.movie(self.pos).map(|_| {
                self.book.backgrounds[&self.book.profiles[self.pos.0].pages[self.pos.1]]
                    .side
                    .clone()
            })
        };
        if self.book.animated(self.pos) {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
        let mut canvas = None;
        let mut swap = None;
        for i in 0..18 {
            let mut key = self.book.visual(self.pos, i);
            if let Some((_, _, n)) = &mut key.layer {
                *n = frames[0];
            }
            if i % 6 == 5
                && let Some(id) = &movie
            {
                key.layer = Some((id.clone(), i, frames[1]));
            }
            let k = &key;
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
            let rect =
                if self.continuous && (self.covered(i) || side && movie.is_some()) && !self.test {
                    let h = size * 3. + 16.;
                    Rect::from_min_max(
                        strip + vec2(0., (h * y as f32 / 3.).round()),
                        strip + vec2(size, (h * (y + 1) as f32 / 3.).round()),
                    )
                } else {
                    Rect::from_min_size(min, Vec2::splat(size))
                };
            let r = ui
                .interact(
                    rect,
                    ui.scope_id().with(("ajazz", i)),
                    Sense::click_and_drag(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(if self.covered(i) {
                    "Единый экран".into()
                } else {
                    format!("{}  ·  {}", test_label(i), k.label())
                });
            if !self.covered(i) && self.book.keys(self.pos)[i] != Key::default() {
                r.dnd_set_drag_payload(Drag::Slot(self.pos, i));
            }
            let target = r.dnd_hover_payload::<Drag>().map(|d| self.can_drop(*d, i));
            if let Some(src) = r.dnd_release_payload::<Drag>() {
                swap = Some((*src, i));
            }
            if r.clicked() {
                if ui.input(|input| input.modifiers.ctrl) {
                    if self.selection == 0 {
                        self.selection = 1 << self.idx;
                    }
                    self.selection ^= 1 << i;
                } else {
                    self.selection = 1 << i
                }

                self.second = false;
                self.idx = if self.selection != 0 && self.selection & (1 << i) == 0 {
                    self.selection.trailing_zeros() as usize
                } else {
                    i
                };
                self.widgets = self.idx % 6 == 5;
                self.file.clear()
            }
            let value = if self.pos == status.pos
                && self.preview.profiles.get(self.pos.0).is_some_and(|p| {
                    self.pos.1 < p.pages.len()
                        && self.preview.visual(self.pos, i).action == k.action
                }) {
                &status.values[i][..]
            } else {
                ""
            };

            let slot = &mut self.textures[i];
            if !slot
                .as_ref()
                .is_some_and(|(prev, v, _)| prev == k && v == value)
            {
                let img = if side && movie.is_some() {
                    let full = canvas.get_or_insert_with(|| {
                        media::canvas(&self.book, self.pos, &status.values, frames[1])
                    });
                    media::preview(full, y)
                } else {
                    render::display(&self.book, k, value, self.continuous)
                };
                let texture = ui.ctx().load_texture(
                    format!("akp{i}"),
                    egui::ColorImage::from_rgb([85, 85], img.as_raw()),
                    egui::TextureOptions::LINEAR,
                );
                *slot = Some((k.clone(), value.to_owned(), texture));
            }
            let selected = if self.selection != 0 {
                self.selection & (1 << i) != 0
            } else {
                i == self.idx
            };
            let color = if let Some(valid) = target {
                if valid { READY } else { Color32::LIGHT_RED }
            } else if self.test && !side && status.tested & (1 << (i / 6 * 5 + i % 6)) != 0 {
                READY
            } else if selected {
                SUN
            } else if r.hovered() {
                READY
            } else {
                OUTLINE
            };
            let p = ui.painter();
            let inner = if side { rect } else { rect.shrink(4.) };
            let empty = k.layer.is_none()
                && k.action.is_empty()
                && k.title.is_empty()
                && k.image.is_empty();
            p.rect_filled(
                rect,
                9.,
                if empty && !side {
                    BACKGROUND
                } else {
                    Color32::BLACK
                },
            );
            if !empty {
                p.image(
                    slot.as_ref().unwrap().2.id(),
                    inner,
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    Color32::WHITE,
                );
            }
            if target.is_some() || (!self.covered(i) && (!side || selected || r.hovered())) {
                p.rect_stroke(
                    rect,
                    5.,
                    Stroke::new(if target.is_some() || selected { 2. } else { 1. }, color),
                    egui::StrokeKind::Inside,
                );
            }
            if self.test {
                p.rect_filled(inner, 4., BACKGROUND);
                p.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    if side {
                        test_label(i)
                    } else {
                        (y * 5 + x + 1).to_string()
                    },
                    FontId::proportional(22.),
                    color,
                );
            }
        }
        if self.covered(self.idx) && !self.test {
            ui.painter().rect_stroke(
                Rect::from_min_size(strip, vec2(size, size * 3. + 16.)),
                4.,
                Stroke::new(2., SUN),
                egui::StrokeKind::Inside,
            );
        }
        if let Some(payload) = egui::DragAndDrop::payload::<Drag>(ui.ctx())
            && let Some(at) = ui.ctx().pointer_hover_pos()
        {
            let painter = ui.ctx().layer_painter(egui::LayerId::new(
                egui::Order::Tooltip,
                ui.scope_id().with("drag"),
            ));
            let origin = at + vec2(12., 12.);
            match *payload {
                Drag::Slot(pos, from) if pos == self.pos => {
                    if let Some((_, _, texture)) = &self.textures[from] {
                        painter.image(
                            texture.id(),
                            Rect::from_min_size(origin, Vec2::splat(48.)),
                            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                            Color32::WHITE,
                        );
                    }
                }
                Drag::Action(action) => {
                    if let Some((_, label)) = ACTIONS.iter().find(|v| v.0 == action) {
                        let galley = painter.layout_no_wrap(
                            (*label).into(),
                            FontId::proportional(14.),
                            BACKGROUND,
                        );
                        painter.rect_filled(
                            Rect::from_min_size(origin, galley.size()).expand(5.),
                            4.,
                            SUN,
                        );
                        painter.galley(origin, galley, BACKGROUND);
                    }
                }
                _ => {}
            }
        }
        if let Some((drag, to)) = swap {
            self.place(drag, to);
        }
    }
    fn settings(&mut self, ui: &mut Ui) {
        if self.covered(self.idx) {
            ui.heading("Боковой экран");
            if !self.continuous {
                ui.label("Для этого подключения доступен вывод в три отдельные области.");
            }
            ui.label("Исходные виджеты сохранены.");
            let id = &self.book.profiles[self.pos.0].pages[self.pos.1];
            if let Some(bg) = self.book.backgrounds.get_mut(id)
                && bg.strip == "clock"
                && let Some(color) = colors::palette(ui, "Цвет часов", bg.clock_color, false, true)
            {
                bg.clock_color = color;
                self.dirty = true;
            }
            if ui.button("Вернуть виджеты").clicked() {
                self.book
                    .backgrounds
                    .get_mut(&self.book.profiles[self.pos.0].pages[self.pos.1])
                    .unwrap()
                    .strip
                    .clear();
                self.dirty = true;
            }
            return;
        }
        if ui.available_width() > 490. {
            ui.columns(2, |cols| {
                self.slot_header(&mut cols[0]);
                self.fields(&mut cols[1]);
            });
        } else {
            self.slot_header(ui);
            ui.separator();
            self.fields(ui);
        }
    }
    fn slot_header(&mut self, ui: &mut Ui) {
        ui.spacing_mut().text_edit_width = ui.available_width() - 10.;
        let side = self.idx % 6 == 5;
        let key = if side {
            format!("Боковой экран · зона {}", self.idx / 6 + 1)
        } else {
            format!("Кнопка {}", self.idx / 6 * 5 + self.idx % 6 + 1)
        };
        ui.horizontal(|ui| {
            if let Some((k, value, icon)) = &self.textures[self.idx] {
                // Preview the state being edited without changing the live output.
                let preview = if matches!(k.action.as_str(), "toggle" | "mute")
                    && (value == "B") != self.second
                {
                    let tile = render::tile(&self.book, k, if self.second { "B" } else { "A" });
                    ui.ctx().load_texture(
                        "icon-state",
                        egui::ColorImage::from_rgb([85, 85], tile.as_raw()),
                        egui::TextureOptions::LINEAR,
                    )
                } else {
                    icon.clone()
                };
                ui.add(egui::Image::new((preview.id(), Vec2::splat(56.))).corner_radius(6));
            }
            ui.vertical(|ui| {
                ui.heading(key);
                let selected = &self.book.keys(self.pos)[self.idx];
                ui.colored_label(
                    MUTED,
                    if side {
                        "Только отображение"
                    } else if selected.action.is_empty() {
                        "Нет действия"
                    } else {
                        selected.label()
                    },
                );
            });
        });
        ui.add_space(5.);
        let id = &self.book.profiles[self.pos.0].pages[self.pos.1];
        let k = &mut self.book.pages.get_mut(id).unwrap()[self.idx];
        ui.horizontal_wrapped(|ui| {
            if ui.button("Копировать").clicked() {
                ui.ctx()
                    .copy_text(format!("AJAZZ · {}", test_label(self.idx)));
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
        ui.separator();
        if matches!(k.action.as_str(), "toggle" | "mute") {
            ui.horizontal(|ui| {
                ui.selectable_value(
                    &mut self.second,
                    false,
                    if k.action == "mute" {
                        "Звук"
                    } else {
                        "Иконка A"
                    },
                );
                ui.selectable_value(
                    &mut self.second,
                    true,
                    if k.action == "mute" {
                        "Без звука"
                    } else {
                        "Иконка B"
                    },
                );
            });
        } else {
            ui.label("Иконка · 85 × 85 · 1∶1");
        }
        let alt = matches!(k.action.as_str(), "toggle" | "mute") && self.second;
        let original = k.clone();
        let icon = if alt { &mut k.alternate } else { &mut k.image };
        let mut load = false;
        if ((!self.icons && !self.backgrounds) || ui.rect_contains_pointer(ui.max_rect()))
            && let Some(path) = ui
                .ctx()
                .input(|i| i.raw.dropped_files.first().map(|f| f.path().to_owned()))
        {
            self.file = path.display().to_string();
            load = true;
        }
        ui.add(
            egui::TextEdit::singleline(&mut self.file)
                .hint_text("Перетащи PNG, JPEG или вставь путь"),
        );
        ui.horizontal_wrapped(|ui| {
            if ui.button("Обзор…").clicked()
                && let Some(path) = icons::browse()
            {
                self.file = path;
                load = true;
            }
            if ui
                .add_enabled(!self.file.trim().is_empty(), egui::Button::new("Загрузить"))
                .clicked()
                || load
            {
                self.assets.choose(
                    ui,
                    id.clone(),
                    assets::Target::Icon(self.idx, alt, original.clone()),
                    self.file.clone(),
                );
                self.file.clear();
            }
            if ui.button("Иконки").clicked() {
                self.backgrounds = false;
                self.icons = true;
                self.query.clear();
            }
            if !icon.is_empty() && ui.button("Убрать").clicked() {
                icon.clear();
                if alt {
                    k.alternate_color = None;
                } else {
                    k.icon_color = None;
                }
            }
        });
        self.icon_palette(ui, alt);
        self.widget_palette(ui);
        self.cell_background(ui);
    }
    fn icon_palette(&mut self, ui: &mut Ui, alt: bool) {
        let mask = if self.selection == 0 {
            1 << self.idx
        } else {
            self.selection
        };
        let mut targets = 0u32;
        let mut chosen = None;
        let mut mixed = false;
        for (i, key) in self.book.keys(self.pos).iter().enumerate() {
            if mask & (1 << i) == 0 || self.covered(i) {
                continue;
            }
            let switch = matches!(key.action.as_str(), "toggle" | "mute");
            if !switch
                && (alt || self.book.visual(self.pos, i).image.is_empty() || key.image.is_empty())
            {
                continue;
            }
            let color = if alt {
                key.alternate_color
            } else {
                key.icon_color
            };
            mixed |= targets != 0 && chosen != color;
            targets |= 1 << i;
            chosen = color;
        }
        if targets == 0 {
            return;
        }
        let change = colors::palette(ui, "Цвет иконки", chosen, mixed, true);
        if let Some(color) = change {
            let id = &self.book.profiles[self.pos.0].pages[self.pos.1];
            for (i, key) in self.book.pages.get_mut(id).unwrap().iter_mut().enumerate() {
                if targets & (1 << i) != 0 {
                    if alt {
                        key.alternate_color = color;
                    } else {
                        key.icon_color = color;
                    }
                }
            }
            self.dirty = true;
        }
    }
    fn fields(&mut self, ui: &mut Ui) {
        ui.spacing_mut().text_edit_width = ui.available_width() - 10.;
        let side = self.idx % 6 == 5;
        let profiles = &self.book.profiles;
        let groups = &self.book.groups;
        let names: Vec<_> = self
            .book
            .profiles
            .iter()
            .map(|p| (&p.name, p.pages.len()))
            .collect();
        let id = &self.book.profiles[self.pos.0].pages[self.pos.1];
        let k = &mut self.book.pages.get_mut(id).unwrap()[self.idx];

        ui.label(if side {
            "Виджет"
        } else {
            "Действие"
        });
        egui::ComboBox::from_id_salt("deck_action")
            .selected_text(k.label())
            .width(ui.available_width())
            .truncate()
            .show_ui(ui, |ui| {
                for &(id, title) in ACTIONS {
                    if side && !id.is_empty() && !stats::dynamic(id) {
                        continue;
                    }
                    if ui.selectable_label(k.action == id, title).clicked() {
                        if k.action != id {
                            k.action = id.into();
                            k.value.clear();
                            k.options = Default::default();
                            k.outputs = Default::default();
                        }
                    }
                }
            });
        ui.add_space(6.);
        ui.label("Подпись");
        ui.text_edit_singleline(&mut k.title);
        if audio_picker::handles(&k.action) {
            ui.weak("HATOR → Realtek → Redmi Buds → HAIER TV. Стрелки пропускают недоступные выходы. Нажми по центру для переключения. Через 5 секунд без подтверждения вернётся значок текущего выхода.");
        }
        let hint = match k.action.as_str() {
            "hotkey" => "Например, Ctrl+F12, Insert",
            "website" => "https://…",
            "open" => "Путь к .exe или .cmd",
            "soundpadplay" => "Номер или точное название звука",
            "brightness" => "Яркость 1–100",
            _ => "",
        };
        if !hint.is_empty() {
            ui.label(hint);
            if ui.text_edit_singleline(&mut k.value).changed() {
                k.options.sound_title.clear();
            }
            if k.action == "hotkey"
                && let Err(e) = actions::sequence(&k.value)
            {
                ui.colored_label(SUN, e);
            }
        }
        if matches!(k.action.as_str(), "toggle" | "set") {
            let input = k.options.input;
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut k.options.input, false, "Выход");
                ui.selectable_value(&mut k.options.input, true, "Вход");
            });
            if input != k.options.input {
                k.value.clear();
                k.outputs = Default::default();
            }
            if self.endpoint_input != k.options.input {
                self.outputs.clear();
                self.refreshed = None;
                self.endpoint_input = k.options.input;
            }
            ui.checkbox(&mut k.options.communications, "Устройство для связи");
            ui.checkbox(&mut k.options.exact, "Только точный ID")
                .on_hover_text("Отключает поиск по контейнеру и имени при смене ID");
            if self
                .refreshed
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(2))
            {
                if let Ok(list) = audio::endpoints(k.options.input) {
                    self.outputs = list
                }
                self.refreshed = Some(Instant::now());
            }

            let mut ids = k
                .value
                .split_once('|')
                .map(|(a, b)| [a.to_owned(), b.to_owned()])
                .unwrap_or_default();
            for n in 0..if k.action == "set" { 1 } else { 2 } {
                ui.small(if n == 0 {
                    "Устройство A"
                } else {
                    "Устройство B"
                });
                let resolved = audio::chosen(&self.outputs, &ids[n], k, n);
                let title = resolved.map(|x| x.1.name.clone()).unwrap_or_else(|| {
                    if ids[n].is_empty() {
                        "Выбрать устройство".into()
                    } else {
                        format!("Недоступно · {}", k.outputs[n].name)
                    }
                });
                let other = audio::chosen(&self.outputs, &ids[1 - n], k, 1 - n);
                egui::ComboBox::from_id_salt(("audio", n))
                    .width(ui.available_width())
                    .truncate()
                    .selected_text(title)
                    .show_ui(ui, |ui| {
                        for output in &self.outputs {
                            if Some(output) == other {
                                continue;
                            }
                            if ui
                                .selectable_label(Some(output) == resolved, &output.1.name)
                                .on_hover_text(&output.0)
                                .clicked()
                            {
                                ids[n] = output.0.clone();
                                k.outputs[n] = output.1.clone();
                            }
                        }
                    });
            }
            if ui.button("Обновить список").clicked() {
                self.outputs = audio::endpoints(k.options.input).unwrap_or_default();
            }
            if ids.iter().any(|v| !v.is_empty()) {
                k.value = ids.join("|");
            }
        }
        if k.action == "rotate" {
            ui.label("Открыть профиль");
            egui::ComboBox::from_id_salt("deck_target")
                .width(ui.available_width())
                .truncate()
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
            if let Some(profile) = profiles.get(k.destination) {
                let mut local = 0;
                let mut last = None;
                let mut labels = vec![];
                for id in &profile.pages {
                    let group = groups.get(id);
                    if last != group {
                        local = 0;
                        last = group;
                    }
                    local += 1;
                    labels.push(format!(
                        "{} · {}",
                        group.map_or("Страница", String::as_str),
                        local
                    ));
                }
                egui::ComboBox::from_id_salt("target-page")
                    .width(ui.available_width())
                    .truncate()
                    .selected_text(labels.get(k.page).map_or("Страница", String::as_str))
                    .show_ui(ui, |ui| {
                        for (n, label) in labels.iter().enumerate() {
                            ui.selectable_value(&mut k.page, n, label);
                        }
                    });
            }
        }
        if matches!(k.action.as_str(), "soundpadplay" | "soundpadremove") {
            if ui
                .add_enabled(
                    self.assets.sound_job.is_none(),
                    egui::Button::new("Обновить звуки Soundpad"),
                )
                .clicked()
            {
                self.assets.refresh_sounds(ui);
            }
            if !self.assets.sounds.is_empty() {
                egui::ComboBox::from_id_salt("sp-sound")
                    .width(ui.available_width())
                    .truncate()
                    .selected_text(if k.options.sound_title.is_empty() {
                        "Выбрать звук"
                    } else {
                        &k.options.sound_title
                    })
                    .show_ui(ui, |ui| {
                        for (i, name) in &self.assets.sounds {
                            if ui
                                .selectable_label(k.value == i.to_string(), format!("{i} · {name}"))
                                .clicked()
                            {
                                k.value = i.to_string();
                                k.options.sound_title = name.clone();
                            }
                        }
                    });
            }
        }
        if monitor::supports(&k.action) {
            monitor::fields(ui, k);
        }
        if shadow::IDS.contains(&k.action.as_str()) {
            ui.label("Сочетание NVIDIA · пусто для авто");
            ui.text_edit_singleline(&mut k.value);
            match shadow::keys(k, &self.nv) {
                Ok(keys) => {
                    ui.colored_label(READY, shadow::label(&keys));
                }
                Err(e) => {
                    ui.colored_label(SUN, e);
                }
            }
            if ui.button("Обновить из NVIDIA App").clicked() {
                self.nv = shadow::config();
            }
        }
        match k.action.as_str() {
            "soundpadplay" => {
                ui.checkbox(&mut k.options.hold, "Остановка при отпускании или повторе");
                ui.checkbox(&mut k.options.show_name, "Показывать название");
            }
            "soundpadremove" => {
                ui.label("Номер звука в текущем списке");
                if ui.text_edit_singleline(&mut k.value).changed() {
                    k.options.sound_title.clear();
                }
                ui.colored_label(SUN, "Удаляет запись из списка. Файл остаётся на диске.");
            }
            "soundpadloadsoundlist" => {
                ui.label("Путь к списку .spl");
                ui.text_edit_singleline(&mut k.value);
                if ui.button("Выбрать список…").clicked()
                    && let Some(v) = icons::browse_file(true)
                {
                    k.value = v;
                }
            }
            "temperature" | "Cpu_Package_Power" => {
                ui.label("Источник — Argus (доступ для ИИ и датчики ядра). Резерв — общая память HWiNFO.");
            }
            "PhysicalDisk" => {
                ui.label("Занято на диске · буква или * для смены по таймеру");
                ui.text_edit_singleline(&mut k.value);
            }
            _ => {}
        }
        if matches!(k.action.as_str(), "soundpadrecordptt" | "ptt")
            || (k.action == "soundpadplay" && k.options.hold)
        {
            ui.small(
                "AKP153R 00.003 · нажми для старта, нажми ещё раз для остановки. На OSD1 отпусти кнопку. Лимит 60 с.",
            );
        }
    }
    fn cell_background(&mut self, ui: &mut Ui) {
        let id = self.book.profiles[self.pos.0].pages[self.pos.1].clone();
        let bg = self.book.backgrounds.entry(id.clone()).or_default();
        ui.separator();
        ui.label("Фон ячейки · 85 × 85 · 1∶1");
        let mask = if self.selection == 0 {
            1 << self.idx
        } else {
            self.selection
        };
        ui.horizontal_wrapped(|ui| {
            ui.color_edit_button_srgb(&mut self.paint);
            if ui.button("Цвет").clicked() {
                bg.hide_cells = false;
                let [r, g, b] = self.paint;
                for i in 0..18 {
                    if mask & (1 << i) != 0 {
                        bg.cells.insert(i, format!("color{r:02x}{g:02x}{b:02x}"));
                    }
                }
                self.dirty = true;
            }
            if ui.button("Сбросить").clicked() {
                bg.cells.retain(|i, _| *i >= 18 || mask & (1 << i) == 0);
                self.dirty = true;
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Картинка…").clicked()
                && let Some(path) = icons::browse()
            {
                self.assets
                    .choose(ui, id.clone(), assets::Target::Cells(mask), path);
            }
        });
        ui.small(format!(
            "Выбрано {} · Ctrl + щелчок для группы",
            mask.count_ones()
        ))
        .on_hover_text("Непрозрачная иконка закрывает фон.");
    }
    fn appearance(&mut self, ui: &mut Ui) {
        let id = self.book.profiles[self.pos.0].pages[self.pos.1].clone();
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.lock_panel.open, false, "Фон страницы");
            ui.selectable_value(&mut self.lock_panel.open, true, "Блокировка");
        });
        if self.lock_panel.open {
            self.lock_background(ui, &id);
            return;
        }
        let bg = self.book.backgrounds.entry(id.clone()).or_default();
        let old = bg.clone();
        ui.small("PNG, JPEG или GIF · до 16 МБ");
        ui.small("Нажми на область, чтобы выбрать файл, или вставь путь.");
        assets::image_path(ui, &mut self.page_file);
        let mut pick = None;
        for (name, hint, target) in [
            ("15 кнопок", "425 × 255  ·  5∶3", assets::Target::Page(5)),
            ("Боковой экран", "85 × 406  ·  85∶406", assets::Target::Side),
            (
                "Вся панель",
                "854 × 480  ·  427∶240",
                assets::Target::Page(6),
            ),
        ] {
            ui.horizontal_wrapped(|ui| {
                if ui.button(format!("{name}…")).clicked() {
                    pick = Some(target)
                }
                ui.small(hint);
            });
        }
        if let Some(target) = pick
            && let Some(path) = assets::pick_path(&mut self.page_file)
        {
            self.assets.choose(ui, id.clone(), target, path);
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label("Кнопки");
            if ui.color_edit_button_srgb(&mut bg.color).changed() {
                bg.image.clear();
                bg.buttons_only = true;
            }
            if ui.button("Сбросить фон").clicked() {
                bg.image.clear();
                bg.color = [0; 3];
                bg.buttons_only = true;
            }
        });
        if !bg.cells.is_empty() {
            ui.checkbox(&mut bg.hide_cells, "Скрыть фоны отдельных ячеек");
        }
        ui.checkbox(&mut bg.original, "Исходные фоны значков AJAZZ");
        ui.separator();
        ui.label("Поверх бокового фона");
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut bg.strip, String::new(), "Виджеты");
            ui.selectable_value(&mut bg.strip, "clock".into(), "Часы");
            ui.selectable_value(&mut bg.strip, "hidden".into(), "Только фон");
        });
        if ui.button("Убрать боковой фон").clicked() {
            bg.side.clear();
            if bg.strip != "clock" {
                bg.strip.clear();
            }
        }
        ui.small(
            "Для GIF на всю панель выбирай плавные смены кадров. Виджеты и назначения сохраняются.",
        );
        if *bg != old {
            self.dirty = true;
        }
        ui.separator();
        self.batch.ui(ui, &mut self.book, &id, &mut self.dirty);
    }
    fn inspector(&mut self, ui: &mut Ui) {
        ui.spacing_mut().text_edit_width = ui.available_width() - 10.;
        {
            let old = self.book.keys(self.pos)[self.idx].clone();
            ui.push_id((self.pos, self.idx), |ui| self.settings(ui));
            if old != self.book.keys(self.pos)[self.idx] {
                self.dirty = true;
            }
        }
    }
    fn layout(&mut self, ui: &mut Ui, status: &worker::Status) {
        let mut pos = self.pos;
        ui.horizontal_wrapped(|ui| {
            ui.label("Профиль");
            egui::ComboBox::from_id_salt("akpProfile")
                .selected_text(&self.book.profiles[pos.0].name)
                .width((ui.available_width() - 225.).clamp(105., 250.))
                .truncate()
                .show_ui(ui, |ui| {
                    for (n, profile) in self.book.profiles.iter().enumerate() {
                        if ui.selectable_label(pos.0 == n, &profile.name).clicked() {
                            pos = (n, 0);
                        }
                    }
                });
            if ui.button("+ Профиль").clicked() {
                self.book.add(None);
                pos = (self.book.profiles.len() - 1, 0);
                self.dirty = true;
            }
            ui.menu_button("Переименовать", |ui| {
                ui.label("Название профиля");
                let response = ui.text_edit_singleline(&mut self.book.profiles[pos.0].name);
                if response.changed() {
                    self.dirty = true;
                }
                if ui.button("Готово").clicked()
                    || (response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                {
                    ui.close();
                }
            });
            removal::Kind::Profile.button(
                ui,
                &self.book,
                pos,
                &mut self.removal,
                self.assets.busy(),
            );
        });
        ui.add_space(6.);
        ui.separator();
        self.tiles(ui, status);
        ui.add_space(6.);
        let row = |ui: &mut Ui, title: &str, draw: &mut dyn FnMut(&mut Ui)| {
            ui.horizontal_top(|ui| {
                ui.add_sized(vec2(66., 26.), egui::Label::new(title));
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 0.),
                    egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true),
                    draw,
                );
            });
        };
        let pages = &self.book.profiles[pos.0].pages;
        if pages.iter().any(|id| self.book.groups.contains_key(id)) {
            row(ui, "Раздел", &mut |ui| {
                let mut start = 0;
                while start < pages.len() {
                    let range = self.book.group((pos.0, start));
                    let name = self
                        .book
                        .groups
                        .get(&pages[start])
                        .map_or("Другие", String::as_str);
                    if ui.selectable_label(range.contains(&pos.1), name).clicked() {
                        pos.1 = start;
                    }
                    start = range.end;
                }
                removal::Kind::Section.button(
                    ui,
                    &self.book,
                    pos,
                    &mut self.removal,
                    self.assets.busy(),
                );
            });
        }
        row(ui, "Страница", &mut |ui| {
            let range = self.book.group(pos);
            for (local, i) in range.enumerate() {
                if ui
                    .selectable_label(pos.1 == i, format!(" {} ", local + 1))
                    .clicked()
                {
                    pos.1 = i;
                }
            }
            if ui.button("+").on_hover_text("Добавить страницу").clicked() {
                pos.1 = self.book.add_after_group(pos);
                if let Some(k) = &mut self.clipboard
                    && k.action == "rotate"
                    && k.destination == pos.0
                    && k.page >= pos.1
                {
                    k.page = k.page.saturating_add(1);
                }
                self.dirty = true;
            }
            if ui.button("На главную").clicked() {
                pos.1 = 0;
            }
            removal::Kind::Page.button(ui, &self.book, pos, &mut self.removal, self.assets.busy());
        });
        if pos != self.pos {
            self.select(pos);
        }
        ui.small("Перетащи для обмена   ·   Ctrl+C / Ctrl+V   ·   Del");
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label("Яркость");
            if ui
                .add(egui::Slider::new(&mut self.book.brightness, 1..=100).suffix("%"))
                .changed()
            {
                self.dirty = true;
                self.send(Request::Light(self.book.brightness));
            }
            if ui.checkbox(&mut self.test, "Тест без действий").changed() {
                self.send(Request::Test(self.test));
            }
            if self.test {
                ui.colored_label(READY, format!("{}/15", status.tested.count_ones()));
            }
        });
    }
    pub fn show(&mut self, ui: &mut Ui) -> bool {
        self.poll_assets(ui);

        let status = self.client.status.lock().unwrap().clone();
        ui.ctx().request_repaint_after(Duration::from_millis(200));
        if status.navigation != self.navigation {
            self.navigation = status.navigation;
            if self
                .book
                .profiles
                .get(status.pos.0)
                .is_some_and(|p| status.pos.1 < p.pages.len())
            {
                if let Some(id) = ui.memory(|m| m.focused()) {
                    ui.memory_mut(|m| m.surrender_focus(id));
                }
                self.selection = 0;
                self.second = false;
                self.pos = status.pos;
                self.file.clear();
            }
        }
        if self.colors.is_none() && self.removal.is_none() {
            self.shortcuts(ui);
        }
        let back = ui
            .horizontal_wrapped(|ui| {
                let back = ui.button("← Устройства").clicked();
                ui.heading("AJAZZ AKP153R");
                ui.colored_label(
                    if status.info.starts_with("Подключён") {
                        READY
                    } else {
                        MUTED
                    },
                    &status.info,
                );
                if ui.button("Фон").clicked() {
                    self.backgrounds = true;
                }
                if ui
                    .button("Цвета…")
                    .on_hover_text("Иконки и виджеты на одной или нескольких страницах")
                    .clicked()
                {
                    self.colors = Some(colors::Picker::new(self.pos));
                }
                if ui.button("Обновить экран").clicked() {
                    self.send(Request::Refresh);
                }
                back
            })
            .inner;
        ui.add_space(12.);
        let width = ui.available_width();
        ui.spacing_mut().interact_size.y = 26.;
        let right = (width * 0.32).clamp(170., 375.);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.;
            for (grid, w) in [(true, width - right - 12.), (false, right)] {
                ui.allocate_ui_with_layout(vec2(w, 0.), Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing = vec2(7., 5.);
                    panel().show(ui, |ui| {
                        ui.set_width(w - 28.);
                        if grid {
                            self.layout(ui, &status);
                        } else {
                            ui.set_min_height(625.);
                            self.library(ui, 506.);
                        }
                    });
                    if grid {
                        self.footer(ui, &status);
                        panel().show(ui, |ui| {
                            ui.set_width(w - 28.);
                            self.inspector(ui);
                        });
                    }
                });
            }
        });
        self.color_dialog(ui.ctx());
        self.remove_dialog(ui.ctx());
        self.publish();
        back
    }
    fn publish(&mut self) {
        if !self.live || !self.dirty {
            return;
        }
        if self.preview.pages != self.book.pages
            || self.preview.backgrounds != self.book.backgrounds
            || self.preview.lock_images() != self.book.lock_images()
            || self.preview.profiles.len() != self.book.profiles.len()
        {
            self.preview = Arc::new(self.book.clone());
            self.send(Request::Apply(self.preview.clone(), self.pos));
        }
    }
    fn footer(&mut self, ui: &mut Ui, status: &worker::Status) {
        ui.horizontal_wrapped(|ui| {
            let loading = self.assets.busy();
            if loading {
                ui.spinner();
                ui.label("Загрузка изображения…");
            }
            if !loading
                && (ui
                    .add(
                        egui::Button::new(
                            RichText::new("Сохранить профиль")
                                .color(BACKGROUND)
                                .strong(),
                        )
                        .fill(SUN)
                        .min_size(vec2(175., 34.)),
                    )
                    .clicked()
                    || self.removal.is_none()
                        && self.colors.is_none()
                        && ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::S)))
            {
                self.message = self.save().err().unwrap_or_else(|| "Сохранено".into());
            }
            if ui
                .add_enabled(self.dirty || loading, egui::Button::new("Отменить правки"))
                .clicked()
            {
                self.assets.cancel();
                self.lock_panel = Default::default();
                self.batch = Default::default();
                self.book = (*self.saved).clone();
                self.textures = Default::default();
                self.clipboard = None;
                self.preview = self.saved.clone();
                let pos = if self
                    .book
                    .profiles
                    .get(status.pos.0)
                    .is_some_and(|p| status.pos.1 < p.pages.len())
                {
                    status.pos
                } else {
                    (0, 0)
                };
                self.pos = pos;
                self.selection = 0;
                self.file.clear();
                self.send(Request::Apply(self.saved.clone(), pos));
                self.dirty = false;
                self.message.clear();
                self.send(Request::Light(self.book.brightness));
            }
            if self.dirty {
                ui.colored_label(SUN, "Не сохранено");
            } else if !self.message.is_empty() {
                ui.label(&self.message);
            }
            if let Some(i) = status.holding {
                ui.colored_label(
                    SUN,
                    format!("Активна кнопка {} · повтор для остановки", test_label(i)),
                );
            }
            if let Some(i) = status.pressed {
                ui.colored_label(MUTED, format!("Последняя кнопка  {}", test_label(i)));
            }
        });
        if self.dirty && self.message != "Сохранено" && !self.message.is_empty() {
            ui.colored_label(SUN, &self.message);
        }
        if !status.notice.is_empty() {
            ui.colored_label(SUN, &status.notice);
        }
    }
}
#[cfg(test)]
mod tests;
