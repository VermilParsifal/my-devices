use super::*;

#[derive(Clone, Copy)]
pub(super) enum Drag {
    Slot(Pos, usize),
    Action(&'static str),
}

fn accepts(i: usize, action: &str) -> bool {
    i % 6 != 5 || action.is_empty() || stats::dynamic(action)
}

impl Editor {
    pub(super) fn covered(&self, i: usize) -> bool {
        i % 6 == 5
            && self
                .book
                .backgrounds
                .get(&self.book.profiles[self.pos.0].pages[self.pos.1])
                .is_some_and(|bg| !bg.strip.is_empty())
    }
    pub(super) fn can_drop(&self, drag: Drag, to: usize) -> bool {
        if self.covered(to) {
            return false;
        }
        let page = self.book.keys(self.pos);
        match drag {
            Drag::Action(action) => accepts(to, action),
            Drag::Slot(pos, from) => {
                pos == self.pos
                    && from != to
                    && !self.covered(from)
                    && accepts(to, &page[from].action)
                    && accepts(from, &page[to].action)
            }
        }
    }
    pub(super) fn place(&mut self, drag: Drag, to: usize) {
        if !self.can_drop(drag, to) {
            if matches!(drag,Drag::Slot(pos,i) if pos==self.pos && i==to) {
                return;
            }
            self.message = if self.covered(to) {
                "Сначала верни виджеты в оформлении"
            } else {
                "На боковой экран можно перенести только виджет или картинку"
            }
            .into();
            return;
        }
        let id = &self.book.profiles[self.pos.0].pages[self.pos.1];
        let page = self.book.pages.get_mut(id).unwrap();
        match drag {
            Drag::Slot(_, from) => page.swap(from, to),
            Drag::Action(action) => {
                if page[to].action == action {
                    return;
                }
                page[to].action = action.into();
                page[to].value.clear();
                page[to].options = Default::default();
                page[to].outputs = Default::default();
                page[to].destination = 0;
                page[to].page = 0;
            }
        }
        self.idx = to;
        self.selection = 0;
        self.file.clear();
        self.dirty = true;
        self.message.clear();
    }

    pub(super) fn shortcuts(&mut self, ui: &mut Ui) {
        if ui.ctx().text_edit_focused() || self.covered(self.idx) {
            return;
        }
        let (copy, paste, delete) = ui.input_mut(|input| {
            let copy = input.consume_key(egui::Modifiers::CTRL, egui::Key::C)
                || input.events.iter().any(|e| matches!(e, egui::Event::Copy));
            let paste = input.consume_key(egui::Modifiers::CTRL, egui::Key::V)
                || input
                    .events
                    .iter()
                    .any(|e| matches!(e, egui::Event::Paste(s) if s.starts_with("AJAZZ · ")));
            (
                copy,
                paste,
                input.consume_key(egui::Modifiers::NONE, egui::Key::Delete),
            )
        });
        let id = &self.book.profiles[self.pos.0].pages[self.pos.1];
        let slot = &mut self.book.pages.get_mut(id).unwrap()[self.idx];
        if copy && *slot != Key::default() {
            // egui-winit only delivers Paste for a nonempty system clipboard.
            // Keep paths, commands and image pixels inside the editor.
            ui.ctx()
                .copy_text(format!("AJAZZ · {}", test_label(self.idx)));
            self.clipboard = Some(slot.clone());
            self.message = "Скопировано".into();
        }
        if delete {
            *slot = Key::default();
        } else if paste && let Some(source) = &self.clipboard {
            if !accepts(self.idx, &source.action) {
                self.message = "Это действие требует кнопки".into();
                return;
            }
            *slot = source.clone();
        } else {
            return;
        }
        self.file.clear();
        self.message.clear();
        self.dirty = true;
        self.selection = 0;
    }

    pub(super) fn library(&mut self, ui: &mut Ui, height: f32) {
        ui.heading("Библиотека");
        ui.add_space(4.);
        if !self.backgrounds {
            ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text("Поиск")
                    .desired_width(ui.available_width() - 10.),
            );
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .selectable_label(
                    !self.backgrounds && !self.icons && !self.widgets,
                    "Действия",
                )
                .clicked()
            {
                self.backgrounds = false;
                self.icons = false;
                self.widgets = false;
            }
            if ui
                .selectable_label(!self.backgrounds && !self.icons && self.widgets, "Виджеты")
                .clicked()
            {
                self.backgrounds = false;
                self.icons = false;
                self.widgets = true;
            }
            if ui
                .selectable_label(!self.backgrounds && self.icons, "Иконки")
                .clicked()
            {
                self.backgrounds = false;
                self.icons = true;
            }
            if ui.selectable_label(self.backgrounds, "Фон").clicked() {
                self.backgrounds = true;
            }
        });
        if self.backgrounds {
            egui::ScrollArea::vertical()
                .id_salt("backgrounds")
                .max_height((height - 48.).max(180.))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width().max(120.));
                    self.appearance(ui);
                });
            return;
        }
        if self.icons {
            self.icon_grid(ui, (height - 32.).max(150.));
            return;
        }
        let query = self.query.trim().to_lowercase();
        let groups: &[(&str, &[&str])] = if self.widgets {
            &[
                (
                    "System Monitor",
                    &[
                        "cpu",
                        "memory",
                        "free_ram",
                        "temperature",
                        "Cpu_Package_Power",
                        "PhysicalDisk",
                        "Gpu_Temperature",
                        "Gpu_Core_Clock",
                        "Gpu_Memory_Clock",
                        "Gpu_Memory_Utility",
                        "Cpu_Clock",
                        "Gpu_Core_Utility",
                        "uptime",
                    ],
                ),
                ("Сеть", &["NetWork", "rx", "tx"]),
                ("Время", &["time", "date"]),
                ("Устройства", &["mic"]),
            ]
        } else {
            &[
                ("Управление", &["hotkey", "website", "open", "brightness"]),
                ("Экраны", &["display_toggle"]),
                ("Курсор", &["cursor_center","cursor_tv"]),
                ("Навигация", &["rotate", "next", "previous"]),
                ("Звук", &["mic", "mute", "up", "down"]),
                ("Плеер", &["play", "prev", "skip"]),
                ("Audio Switcher", &["toggle", "set", "output_prev", "output_apply", "output_next"]),
                (
                    "Soundpad",
                    &[
                        "soundpadplay",
                        "soundpadplayrand",
                        "soundpadpause",
                        "soundpadstop",
                        "soundpadrecordptt",
                        "soundpadloadsoundlist",
                        "soundpadremove",
                    ],
                ),
                ("NVIDIA ShadowPlay", shadow::IDS),
            ]
        };
        if self.widgets && (query.is_empty() || "вертикальные часы с датой".contains(&query))
        {
            if ui
                .button("Часы на всю полосу")
                .on_hover_text("Заменить три зоны часами и датой. Виджеты сохранятся.")
                .clicked()
            {
                let page = self.book.profiles[self.pos.0].pages[self.pos.1].clone();
                self.book.backgrounds.entry(page).or_default().strip = "clock".into();
                self.idx = 5;
                self.selection = 0;
                self.dirty = true;
                self.file.clear();
            }
        }
        let mut pick = None;
        egui::ScrollArea::vertical()
            .id_salt(("actions", self.widgets))
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut any = false;
                for &(category, ids) in groups {
                    let matches: Vec<_> = ids
                        .iter()
                        .filter_map(|&action| {
                            let &(_, name) = ACTIONS.iter().find(|v| v.0 == action)?;
                            format!("{category} {name} {action}")
                                .to_lowercase()
                                .contains(&query)
                                .then_some((action, name))
                        })
                        .collect();
                    if matches.is_empty() {
                        continue;
                    }
                    any = true;
                    ui.add_space(3.);
                    egui::CollapsingHeader::new(RichText::new(category).strong().color(SUN))
                        .id_salt((category, self.widgets))
                        .default_open(matches!(category, "System Monitor" | "Сеть" | "Управление"))
                        .open((!query.is_empty()).then_some(true))
                        .show(ui, |ui| {
                            for (action, name) in matches {
                                let active = self.book.keys(self.pos)[self.idx].action == action;
                                let item = ui.add(
                                    egui::Button::new(name)
                                        .selected(active)
                                        .sense(Sense::click_and_drag())
                                        .min_size(vec2(ui.available_width(), 28.)),
                                );
                                item.dnd_set_drag_payload(Drag::Action(action));
                                if item.clicked() {
                                    pick = Some(action);
                                }
                                item.on_hover_cursor(egui::CursorIcon::Grab)
                                    .on_hover_text("Перетащи на ячейку или нажми для выбранной");
                            }
                        });
                    ui.separator();
                }
                if !any {
                    ui.colored_label(MUTED, "Нет совпадений");
                }
            });
        if let Some(action) = pick {
            self.place(Drag::Action(action), self.idx);
        }
    }
}
