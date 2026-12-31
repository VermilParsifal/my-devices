use super::*;
use std::sync::mpsc::{self, Receiver, TryRecvError};
pub(super) enum Target {
    Icon(usize, bool, Key),
    Cells(u32),
    Page(u32),
}
type ImageJob = (String, Target, Receiver<Result<Vec<Vec<u8>>, String>>);
#[derive(Default)]
pub(super) struct Jobs {
    pub image: Option<ImageJob>,
    pub sounds: Vec<(u32, String)>,
    pub sound_job: Option<Receiver<Result<Vec<(u32, String)>, String>>>,
    pack: Option<Receiver<Result<Vec<neon::Icon>, String>>>,
    atlas: Option<Receiver<egui::TextureHandle>>,
}
fn spawn<T: Send + 'static>(
    ui: &Ui,
    f: impl FnOnce(&Context) -> T + Send + 'static,
) -> Receiver<T> {
    let (tx, rx) = mpsc::channel();
    let ctx = ui.ctx().clone();
    std::thread::spawn(move || {
        let _ = tx.send(f(&ctx));
        ctx.request_repaint();
    });
    rx
}
impl Jobs {
    pub fn refresh_sounds(&mut self, ui: &Ui) {
        self.sound_job = Some(spawn(ui, |_| actions::titles()));
    }
    pub fn neon(&mut self, ui: &Ui, import: bool) {
        self.pack = Some(spawn(ui, move |ctx| {
            if import {
                neon::import()?;
            }
            Ok(neon::load(ctx))
        }));
    }
    pub fn start(&mut self, ui: &Ui, page: String, target: Target, path: String) {
        let columns = match target {
            Target::Page(n) => n,
            _ => 0,
        };
        let rx = spawn(ui, move |_| {
            let file = Path::new(path.trim().trim_matches('"'));
            if columns == 0 {
                render::load(file).map(|v| vec![v])
            } else {
                render::panorama(file, columns)
            }
        });
        self.image = Some((page, target, rx));
    }
}
impl Editor {
    pub(super) fn poll_assets(&mut self, ui: &Ui) {
        if let Some(rx) = &self.assets.sound_job
            && let Ok(result) = rx.try_recv()
        {
            self.assets.sound_job = None;
            match result {
                Ok(list) => {
                    self.assets.sounds = list;
                    self.message.clear()
                }
                Err(e) => {
                    self.assets.sounds.clear();
                    self.message = e
                }
            }
        }
        if self.atlas.is_none() {
            let rx = self.assets.atlas.get_or_insert_with(|| {
                spawn(ui, |ctx| {
                    let a = icons::atlas();
                    ctx.load_texture(
                        "Tabler",
                        egui::ColorImage::from_rgba_unmultiplied(
                            [a.width() as usize, a.height() as usize],
                            a.as_raw(),
                        ),
                        Default::default(),
                    )
                })
            });
            if let Ok(t) = rx.try_recv() {
                self.atlas = Some(t);
                self.assets.atlas = None;
            }
        }
        if self.pack.is_none() && self.assets.pack.is_none() {
            self.assets.neon(ui, false)
        }
        if let Some(rx) = &self.assets.pack
            && let Ok(res) = rx.try_recv()
        {
            self.assets.pack = None;
            self.pack = Some(res.unwrap_or_else(|e| {
                self.message = e;
                vec![]
            }));
        }
        let Some((page, target, rx)) = self.assets.image.take() else {
            return;
        };
        let mut data = match rx.try_recv() {
            Err(TryRecvError::Empty) => {
                self.assets.image = Some((page, target, rx));
                return;
            }
            Err(_) => {
                self.message = "Загрузка прервана".into();
                return;
            }
            Ok(Err(e)) => {
                self.message = e;
                return;
            }
            Ok(Ok(v)) => v,
        };
        let Some(keys) = self.book.pages.get_mut(&page) else {
            return;
        };
        let mut id = format!("wall-{}", self.book.images.len());
        while self.book.images.contains_key(&id)
            || self.book.images.contains_key(&format!("{id}-0"))
        {
            id.push('_')
        }
        match target {
            Target::Icon(i, alt, original) => {
                if keys[i] != original {
                    self.message =
                        "Кнопка изменилась во время загрузки. Выбери картинку ещё раз".into();
                    return;
                }
                id.replace_range(..5, "image-");
                while self.book.images.contains_key(&id) {
                    id.push('_')
                }
                self.book.images.insert(id.clone(), data.remove(0));
                if alt {
                    keys[i].alternate = id
                } else {
                    keys[i].image = id
                }
            }
            Target::Cells(mask) => {
                self.book.images.insert(id.clone(), data.remove(0));
                let bg = self.book.backgrounds.entry(page).or_default();
                for i in 0..18 {
                    if mask & (1 << i) != 0 {
                        bg.cells.insert(i, id.clone());
                    }
                }
            }
            Target::Page(cols) => {
                for (i, v) in data.into_iter().enumerate() {
                    self.book.images.insert(format!("{id}-{i}"), v);
                }
                let bg = self.book.backgrounds.entry(page).or_default();
                if cols == 1 {
                    bg.strip = id
                } else {
                    bg.image = id
                }
            }
        }
        self.message.clear();
        self.dirty = true;
    }
}
