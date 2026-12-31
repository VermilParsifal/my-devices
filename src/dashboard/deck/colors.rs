use super::*;
type Color = [u8; 3];

// Outer option records a click, inner None restores the source.
pub(super) fn palette(
    ui: &mut Ui,
    label: &str,
    chosen: Option<Color>,
    mixed: bool,
    reset: bool,
) -> Option<Option<Color>> {
    let mut change = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        let mut rgb = chosen.unwrap_or([255; 3]);
        if ui
            .color_edit_button_srgb(&mut rgb)
            .on_hover_text("Выбрать свой цвет")
            .changed()
        {
            change = Some(Some(rgb));
        }
        if mixed {
            ui.small("Разные");
        }
        if reset
            && ui
                .add_enabled(mixed || chosen.is_some(), egui::Button::new("Оригинал"))
                .clicked()
        {
            change = Some(None);
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 5.;
        for rgb in [
            [255, 255, 255],
            [255, 85, 101],
            [255, 180, 65],
            [74, 230, 158],
            [49, 213, 255],
            [102, 144, 255],
            [187, 128, 255],
            [255, 113, 207],
        ] {
            let [r, g, b] = rgb;
            let (rect, response) = ui.allocate_exact_size(Vec2::splat(22.), Sense::click());
            ui.painter()
                .circle_filled(rect.center(), 8., Color32::from_rgb(r, g, b));
            if response.hovered() || response.has_focus() || (!mixed && chosen == Some(rgb)) {
                ui.painter()
                    .circle_stroke(rect.center(), 10., Stroke::new(1., Color32::WHITE));
            }
            if response
                .on_hover_text(format!("#{r:02X}{g:02X}{b:02X}"))
                .clicked()
            {
                change = Some(Some(rgb));
            }
        }
    });
    change
}

#[derive(PartialEq, Copy, Clone)]
enum Scope {
    Page,
    Selected,
    Profile,
}

pub(super) struct Picker {
    pos: Pos,
    scope: Scope,
    selected: Vec<bool>,
    icons: bool,
    widgets: bool,
    color: Color,
}

impl Picker {
    pub fn new(pos: Pos) -> Self {
        Self {
            pos,
            scope: Scope::Page,
            selected: vec![],
            icons: true,
            widgets: true,
            color: [74, 230, 158],
        }
    }
    fn includes(&self, i: usize) -> bool {
        match self.scope {
            Scope::Page => self.pos.1 == i,
            Scope::Selected => self.selected.get(i) == Some(&true),
            Scope::Profile => true,
        }
    }
    fn apply(&self, book: &mut Book, color: Option<Color>) -> bool {
        let mut changed = false;
        for (i, id) in book.profiles[self.pos.0].pages.iter().enumerate() {
            if !self.includes(i) {
                continue;
            }
            if self.widgets
                && let Some(bg) = book.backgrounds.get_mut(id)
                && bg.strip == "clock"
            {
                changed |= bg.clock_color != color;
                bg.clock_color = color;
            }
            for k in book.pages.get_mut(id).unwrap() {
                if stats::dynamic(&k.action) {
                    if self.widgets {
                        changed |= k.widget_color != color;
                        k.widget_color = color;
                    }
                } else if self.icons {
                    let pair = matches!(k.action.as_str(), "toggle" | "mute");
                    if pair || !k.image.is_empty() {
                        changed |= k.icon_color != color;
                        k.icon_color = color;
                    }
                    if pair {
                        changed |= k.alternate_color != color;
                        k.alternate_color = color;
                    }
                }
            }
        }
        changed
    }
    fn pages(&mut self, ui: &mut Ui, book: &Book) {
        let pages = &book.profiles[self.pos.0].pages;
        if self.selected.is_empty() {
            self.selected.resize(pages.len(), false);
            self.selected[self.pos.1] = true;
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Выбрать все").clicked() {
                self.selected.fill(true);
            }
            if ui.button("Снять выбор").clicked() {
                self.selected.fill(false);
            }
        });
        egui::ScrollArea::vertical()
            .max_height(210.)
            .show(ui, |ui| {
                let mut start = 0;
                while start < pages.len() {
                    let range = book.group((self.pos.0, start));
                    ui.push_id(start, |ui| {
                        if let Some(name) = book.groups.get(&pages[start]) {
                            let count = self.selected[range.clone()].iter().filter(|&&v| v).count();
                            let mut all = count == range.len();
                            let partial = count > 0 && !all;
                            if ui
                                .add(egui::Checkbox::new(&mut all, name).indeterminate(partial))
                                .changed()
                            {
                                self.selected[range.clone()].fill(all);
                            }
                        }
                        ui.horizontal_wrapped(|ui| {
                            for (n, i) in range.clone().enumerate() {
                                ui.toggle_value(&mut self.selected[i], format!(" {} ", n + 1));
                            }
                        });
                    });
                    start = range.end;
                }
            });
    }
    fn show(&mut self, ctx: &Context, book: &mut Book, dirty: &mut bool) -> bool {
        let mut close = false;
        let response = egui::Modal::new(egui::Id::unique("deck-colors")).show(ctx, |ui| {
            ui.set_width(390.);
            let profile = &book.profiles[self.pos.0];
            let id = &profile.pages[self.pos.1];
            ui.heading(format!("Цвета · {}", profile.name));
            let section = book.groups.get(id).map_or("", String::as_str);
            ui.label(format!(
                "{}   Страница {}",
                section,
                self.pos.1 + 1 - book.group(self.pos).start
            ));
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.scope, Scope::Page, "Эта страница");
                ui.selectable_value(&mut self.scope, Scope::Selected, "Выбрать страницы");
                ui.selectable_value(&mut self.scope, Scope::Profile, "Весь профиль");
            });
            if self.scope == Scope::Selected {
                self.pages(ui, book);
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.icons, "Иконки")
                    .on_hover_text("Оба состояния переключателей");
                ui.checkbox(&mut self.widgets, "Виджеты")
                    .on_hover_text("Подписи и показания, включая боковой экран");
            });
            if let Some(Some(color)) = palette(ui, "Цвет", Some(self.color), false, false) {
                self.color = color;
            }
            let count = (0..profile.pages.len())
                .filter(|&i| self.includes(i))
                .count();
            ui.small("Изменения можно отменить до сохранения профиля.");
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(count > 0 && (self.icons || self.widgets), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(format!("Применить · {count}")).clicked() {
                            *dirty |= self.apply(book, Some(self.color));
                            close = true;
                        }
                        if ui.button("Вернуть оригинал").clicked() {
                            *dirty |= self.apply(book, None);
                            close = true;
                        }
                    });
                });
                if ui.button("Отмена").clicked() {
                    close = true;
                }
            });
        });
        close || response.should_close()
    }
}
impl Editor {
    pub(super) fn color_dialog(&mut self, ctx: &Context) {
        if let Some(picker) = self.colors.as_mut()
            && picker.show(ctx, &mut self.book, &mut self.dirty)
        {
            self.colors = None;
        }
    }
    pub(super) fn widget_palette(&mut self, ui: &mut Ui) {
        let mask = if self.selection == 0 {
            1 << self.idx
        } else {
            self.selection
        };
        let mut targets = 0u32;
        let mut chosen = None;
        let mut mixed = false;
        for (i, k) in self.book.keys(self.pos).iter().enumerate() {
            if mask & (1 << i) != 0 && !self.covered(i) && stats::dynamic(&k.action) {
                mixed |= targets != 0 && chosen != k.widget_color;
                chosen = k.widget_color;
                targets |= 1 << i;
            }
        }
        if targets != 0
            && let Some(color) = palette(ui, "Цвет виджета", chosen, mixed, true)
        {
            let id = &self.book.profiles[self.pos.0].pages[self.pos.1];
            for (i, key) in self.book.pages.get_mut(id).unwrap().iter_mut().enumerate() {
                if targets & (1 << i) != 0 {
                    key.widget_color = color;
                }
            }
            self.dirty = true;
        }
    }
}

#[test]
fn batch_colors_preserve_targets_profiles_and_backgrounds() {
    let mut b = blank();
    b.add(Some(0));
    b.add(Some(0));
    b.add(None);
    for keys in b.pages.values_mut() {
        keys[0].action = "toggle".into();
        keys[1].image = "tabler:volume".into();
        keys[5].action = "cpu".into();
    }
    b.backgrounds.entry("0".into()).or_default().color = [20, 30, 40];
    b.backgrounds.entry("2".into()).or_default().strip = "clock".into();
    let mut p = Picker::new((0, 1));
    let mint = Some([74, 230, 158]);
    p.widgets = false;
    assert!(p.apply(&mut b, mint));
    assert_eq!(b.keys((0, 1))[0].alternate_color, mint);
    assert_eq!(b.keys((0, 1))[1].icon_color, mint);
    assert_eq!(b.keys((0, 1))[5].widget_color, None);
    assert_eq!(b.keys((0, 0))[1].icon_color, None);
    p.scope = Scope::Selected;
    p.selected = vec![true, false, true];
    p.widgets = true;
    p.icons = false;
    p.apply(&mut b, mint);
    assert_eq!(b.visual((0, 2), 11).widget_color, mint);
    assert_eq!(b.keys((0, 1))[5].widget_color, None);
    assert_eq!(b.keys((0, 0))[5].widget_color, mint);
    assert_eq!(b.keys((0, 0))[1].icon_color, None);
    p.scope = Scope::Profile;
    p.icons = true;
    p.apply(&mut b, mint);
    let mut b: Book = serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap();
    assert_eq!(b.backgrounds["0"].color, [20, 30, 40]);
    for i in 0..3 {
        let keys = b.keys((0, i));
        assert_eq!(keys[0].icon_color, mint);
        assert_eq!(keys[5].widget_color, mint);
        assert!(keys[2] == Key::default());
    }
    assert_eq!(b.keys((1, 0))[0].icon_color, None);
    assert_eq!(b.keys((1, 0))[5].widget_color, None);
    p.apply(&mut b, None);
    assert_eq!(b.keys((0, 0))[0].alternate_color, None);
    assert_eq!(b.visual((0, 2), 5).widget_color, None);
}

#[test]
fn text_color_reaches_both_widget_lines() {
    let b = blank();
    let k = Key {
        action: "memory".into(),
        widget_color: Some([255, 64, 14]),
        ..Default::default()
    };
    let img = render::tile(&b, &k, "27%");
    for rows in [4..34, 33..78] {
        assert!(
            rows.into_iter()
                .any(|y| (0..85).any(|x| img[(x, y)].0 == [255, 64, 14]))
        );
    }
    assert_eq!(img[(0, 0)].0, [0; 3]);
}
