use super::*;
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Profile,
    Section,
    Page,
}
pub(super) struct Pending {
    pos: Pos,
    kind: Kind,
}
impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Profile => "Удалить профиль",
            Self::Section => "Удалить раздел",
            Self::Page => "Удалить страницу",
        }
    }
    pub(super) fn button(
        self,
        ui: &mut Ui,
        book: &Book,
        pos: Pos,
        pending: &mut Option<Pending>,
        busy: bool,
    ) {
        let request = Pending { pos, kind: self };
        let allowed = request.allowed(book);
        let why = if busy {
            "Дождись загрузки картинки"
        } else if self == Self::Profile {
            "Нужен хотя бы один профиль"
        } else {
            "В профиле должна остаться хотя бы одна страница"
        };
        if ui
            .add_enabled(allowed && !busy, egui::Button::new(self.label()))
            .on_disabled_hover_text(why)
            .clicked()
        {
            *pending = Some(request);
        }
    }
}
impl Pending {
    fn range(&self, book: &Book) -> std::ops::Range<usize> {
        match self.kind {
            Kind::Profile => 0..book.profiles[self.pos.0].pages.len(),
            Kind::Section => book.group(self.pos),
            Kind::Page => self.pos.1..self.pos.1 + 1,
        }
    }
    fn allowed(&self, book: &Book) -> bool {
        let Some(pr) = book.profiles.get(self.pos.0) else {
            return false;
        };
        self.pos.1 < pr.pages.len()
            && if self.kind == Kind::Profile {
                book.profiles.len() > 1
            } else {
                self.range(book).len() < pr.pages.len()
            }
    }
    fn apply(&self, book: &mut Book) -> Option<Pos> {
        if !self.allowed(book) {
            return None;
        }
        let profile = self.pos.0;
        let range = self.range(book);
        let (removed, next) = if self.kind == Kind::Profile {
            let pr = book.profiles.remove(profile);
            (pr.pages, (profile.min(book.profiles.len() - 1), 0))
        } else {
            let old_group = book.group(self.pos);
            let pages = &mut book.profiles[profile].pages;
            let removed = pages.drain(range.clone()).collect::<Vec<_>>();
            let page = if self.kind == Kind::Page && old_group.len() > 1 {
                range.start.min(old_group.end - 2)
            } else {
                range.start.min(pages.len() - 1)
            };
            (removed, (profile, page))
        };
        for id in removed {
            if !book.profiles.iter().any(|p| p.pages.contains(&id)) {
                book.pages.remove(&id);
                book.groups.remove(&id);
                book.backgrounds.remove(&id);
            }
        }
        // Surviving links keep pointing at the same logical page. A removed
        // destination returns to the source profile's first surviving page.
        for (source, pr) in book.profiles.iter().enumerate() {
            for id in &pr.pages {
                for key in book
                    .pages
                    .get_mut(id)
                    .unwrap()
                    .iter_mut()
                    .filter(|k| k.action == "rotate")
                {
                    if key.destination == profile
                        && (self.kind == Kind::Profile || range.contains(&key.page))
                    {
                        key.destination = source;
                        key.page = 0;
                    } else if self.kind == Kind::Profile && key.destination > profile {
                        key.destination -= 1;
                    } else if self.kind != Kind::Profile
                        && key.destination == profile
                        && key.page >= range.end
                    {
                        key.page -= range.len();
                    }
                }
            }
        }
        Some(next)
    }
}
impl Editor {
    pub(super) fn remove_dialog(&mut self, ctx: &Context) {
        let Some(request) = self.removal.take() else {
            return;
        };
        if !request.allowed(&self.book) || self.assets.busy() {
            return;
        }
        let (pi, pg) = request.pos;
        let profile = &self.book.profiles[pi];
        let section = self
            .book
            .groups
            .get(&profile.pages[pg])
            .map_or("Другие", String::as_str);
        let range = request.range(&self.book);
        let mut confirm = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("deck-confirm-removal")).show(ctx, |ui| {
            ui.set_width(360.);
            ui.heading(format!("{}?", request.kind.label()));
            ui.strong(match request.kind {
                Kind::Profile => format!("{} · страниц {}", profile.name, range.len()),
                Kind::Section => format!("{} / {section} · страниц {}", profile.name, range.len()),
                Kind::Page => format!(
                    "{} / {section} / страница {}",
                    profile.name,
                    pg + 1 - self.book.group(request.pos).start
                ),
            });
            ui.label(
                "Кнопки перехода на удалённые страницы будут открывать главную своего профиля.",
            );
            ui.small("До сохранения можно вернуть всё через «Отменить правки».");
            ui.horizontal(|ui| {
                cancel = ui.button("Отмена").clicked();
                confirm = ui
                    .button(egui::RichText::new("Удалить").color(Color32::from_rgb(255, 113, 115)))
                    .clicked();
            });
        });
        if confirm {
            if let Some(pos) = request.apply(&mut self.book) {
                self.pos = pos;
                self.selection = 0;
                self.idx = 0;
                self.second = false;
                self.file.clear();
                self.page_file.clear();
                self.clipboard = None;
                self.batch = Default::default();
                self.textures = Default::default();
                self.dirty = true;
                self.message.clear();
            }
        } else if !cancel && !modal.should_close() {
            self.removal = Some(request);
        }
    }
}

#[test]
fn delete_remaps_links_and_protects_last_page_and_profile() {
    let mut b = blank();
    for kind in [Kind::Page, Kind::Section, Kind::Profile] {
        assert!(Pending { pos: (0, 0), kind }.apply(&mut b).is_none());
    }
    for _ in 1..5 {
        b.add(Some(0));
    }
    for (i, group) in ["home", "home", "sounds", "sounds", "web"]
        .into_iter()
        .enumerate()
    {
        b.groups.insert(i.to_string(), group.into());
        b.backgrounds.entry(i.to_string()).or_default().color = [i as u8; 3];
    }
    b.add(None);
    b.add(None);
    let link = |destination, page| Key {
        action: "rotate".into(),
        destination,
        page,
        ..Default::default()
    };
    b.pages.get_mut("0").unwrap()[0] = link(0, 4);
    b.pages.get_mut("5").unwrap()[0] = link(0, 2);
    b.pages.get_mut("5").unwrap()[1] = link(0, 1);
    b.pages.get_mut("6").unwrap()[0] = link(1, 0);
    b.pages.get_mut("6").unwrap()[1] = link(0, 0);
    assert_eq!(
        Pending {
            kind: Kind::Page,
            pos: (0, 1)
        }
        .apply(&mut b),
        Some((0, 0))
    );
    assert_eq!(b.keys((0, 0))[0].page, 3);
    assert_eq!(b.keys((1, 0))[0].page, 1);
    assert_eq!(b.keys((1, 0))[1].destination, 1);
    assert_eq!(
        Pending {
            kind: Kind::Section,
            pos: (0, 2)
        }
        .apply(&mut b),
        Some((0, 1))
    );
    assert_eq!(b.profiles[0].pages, ["0", "4"]);
    for id in ["1", "2", "3"] {
        assert!(
            !b.groups.contains_key(id)
                && !b.backgrounds.contains_key(id)
                && !b.pages.contains_key(id)
        );
    }
    assert_eq!(b.navigate((0, 0), &b.keys((0, 0))[0]), Some((0, 1)));
    assert_eq!(b.navigate((1, 0), &b.keys((1, 0))[0]), Some((1, 0)));
    Pending {
        kind: Kind::Profile,
        pos: (0, 0),
    }
    .apply(&mut b)
    .unwrap();
    assert_eq!(b.navigate((1, 0), &b.keys((1, 0))[0]), Some((0, 0)));
    assert_eq!(b.navigate((1, 0), &b.keys((1, 0))[1]), Some((1, 0)));
    b.validate().unwrap();
}
#[cfg(test)]
impl Pending {
    pub(super) fn for_test(pos: Pos) -> Self {
        Self {
            pos,
            kind: Kind::Page,
        }
    }
}
