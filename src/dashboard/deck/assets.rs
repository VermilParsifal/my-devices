use super::*;
use std::sync::mpsc::{self, Receiver, TryRecvError};

pub(super) fn image_path(ui: &mut Ui, field: &mut String) {
    let path = ui.add(
        egui::TextEdit::singleline(field)
            .desired_width(ui.available_width() - 6.)
            .hint_text("Вставь путь или перетащи файл"),
    );
    if path.contains_pointer()
        && let Some(p) = ui.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_owned()))
    {
        *field = p.display().to_string();
    }
}

pub(super) fn pick_path(field: &mut String) -> Option<String> {
    if field.trim().is_empty() {
        icons::browse()
    } else {
        Some(std::mem::take(field))
    }
}
pub(super) enum Target {
    Icon(usize, bool, Key),
    Cells(u32),
    Page(u32),
    Side,
    Lock(media::LockTarget),
}
type Loaded = (Vec<Vec<u8>>, Option<Arc<media::Movie>>);
type ImageJob = (String, Target, Receiver<Result<Loaded, String>>);
#[derive(Default)]
pub(super) struct Jobs {
    pub image: Option<ImageJob>,
    crop: Option<Crop>,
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
    pub fn busy(&self) -> bool {
        self.image.is_some() || self.crop.is_some()
    }
    pub fn cancel(&mut self) {
        self.image = None;
        self.crop = None;
    }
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
    pub fn choose(&mut self, ui: &Ui, page: String, target: Target, path: String) {
        let rx = spawn(ui, move |ctx| {
            let file = Path::new(path.trim().trim_matches('"'));
            if fs::metadata(file).map_err(err)?.len() > 16 * 1024 * 1024 {
                return Err("Файл больше 16 МБ".into());
            }
            let data = fs::read(file).map_err(err)?;
            let img = first(&data)?;
            let dims = (img.width(), img.height());
            let thumb = img.thumbnail(760, 600).into_rgba8();
            let tex = ctx.load_texture(
                "crop",
                egui::ColorImage::from_rgba_unmultiplied(
                    [thumb.width() as usize, thumb.height() as usize],
                    thumb.as_raw(),
                ),
                Default::default(),
            );
            Ok((data, dims, tex))
        });
        self.crop = Some(Crop {
            page,
            target,
            rx,
            preview: None,
            params: [50, 50, 0],
        });
    }
    pub(super) fn apply(
        &mut self,
        ui: &Ui,
        page: String,
        target: Target,
        mut data: Vec<u8>,
        params: [u8; 3],
    ) {
        let kind = target.kind();
        let icon = matches!(target, Target::Icon(..));
        let rx = spawn(ui, move |_| {
            if kind != 0 {
                data.splice(0..0, [kind, params[0], params[1], params[2]]);
                let movie = media::Movie::decode(&data)?;
                return Ok((vec![data], Some(Arc::new(movie))));
            }
            let img = media::crop(first(&data)?, 0, params);
            Ok((
                vec![if icon {
                    img.into_rgba8().into_raw()
                } else {
                    img.into_rgb8().into_raw()
                }],
                None,
            ))
        });
        self.image = Some((page, target, rx));
    }
}
fn first(data: &[u8]) -> Result<image::DynamicImage, String> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .map_err(err)?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    reader.limits(limits);
    reader.decode().map_err(err)
}
impl Target {
    fn kind(&self) -> u8 {
        match self {
            Self::Side => 1,
            Self::Lock(area) => area.kind(),
            Self::Page(n) => *n as u8,
            _ => 0,
        }
    }
}
type Preview = (Vec<u8>, (u32, u32), egui::TextureHandle);
struct Crop {
    page: String,
    target: Target,
    rx: Receiver<Result<Preview, String>>,
    preview: Option<Preview>,
    params: [u8; 3],
}
impl Editor {
    fn crop_dialog(&mut self, ui: &Ui) {
        let Some(mut job) = self.assets.crop.take() else {
            return;
        };
        if job.preview.is_none() {
            match job.rx.try_recv() {
                Ok(Ok(p)) => job.preview = Some(p),
                Ok(Err(e)) => {
                    self.message = e;
                    return;
                }
                Err(TryRecvError::Empty) => {
                    self.assets.crop = Some(job);
                    ui.ctx().request_repaint();
                    return;
                }
                Err(_) => {
                    self.message = "Не удалось открыть файл".into();
                    return;
                }
            }
        }
        let (bytes, dims, tex) = job.preview.as_ref().unwrap();
        let kind = job.target.kind();
        let (w, h) = media::size(kind);
        let mut open = true;
        let mut apply = false;
        let mut cancel = false;
        egui::Window::new("Кадрирование")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ui.ctx(), |ui| {
                ui.set_width(360.);
                ui.label(format!("{} × {}  →  {w} × {h} пикс.", dims.0, dims.1));
                if bytes.starts_with(b"GIF") {
                    ui.small(if kind == 0 {
                        "Для отдельной ячейки используется первый кадр."
                    } else {
                        "Область первого кадра применяется ко всей анимации."
                    });
                }
                let (x, y, cw, ch) = media::rect(*dims, kind, job.params);
                let ratio = vec2(1. / dims.0 as f32, 1. / dims.1 as f32);
                let uv = Rect::from_min_max(
                    pos2(x as f32 * ratio.x, y as f32 * ratio.y),
                    pos2((x + cw) as f32 * ratio.x, (y + ch) as f32 * ratio.y),
                );
                let scale = (354. / w as f32).min(288. / h as f32);
                ui.vertical_centered(|ui| {
                    let r = ui.add(
                        egui::Image::new((tex.id(), vec2(w as f32, h as f32) * scale))
                            .uv(uv)
                            .sense(Sense::drag()),
                    );
                    if r.dragged() {
                        let delta = ui.input(|i| i.pointer.delta());
                        for (axis, d, full, cropped, length) in [
                            (0, delta.x, dims.0, cw, r.rect.width()),
                            (1, delta.y, dims.1, ch, r.rect.height()),
                        ] {
                            if full > cropped {
                                job.params[axis] = (job.params[axis] as f32
                                    - 100. * d * cropped as f32
                                        / (length * (full - cropped) as f32))
                                    .round()
                                    .clamp(0., 100.)
                                    as u8;
                            }
                        }
                    }
                });
                ui.add(egui::Slider::new(&mut job.params[2], 0..=250).text("Приближение"));
                ui.add(egui::Slider::new(&mut job.params[0], 0..=100).text("По горизонтали"));
                ui.add(egui::Slider::new(&mut job.params[1], 0..=100).text("По вертикали"));
                ui.horizontal(|ui| {
                    apply = ui.button("Применить").clicked();
                    if ui.button("По центру").clicked() {
                        job.params = [50, 50, 0];
                    }
                    cancel = ui.button("Отмена").clicked();
                });
            });
        if apply {
            self.assets
                .apply(ui, job.page, job.target, job.preview.unwrap().0, job.params)
        } else if open && !cancel {
            self.assets.crop = Some(job)
        }
    }
    pub(super) fn poll_assets(&mut self, ui: &Ui) {
        self.crop_dialog(ui);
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
        let (mut data, movie) = match rx.try_recv() {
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
        if !matches!(target, Target::Lock(_)) && !self.book.pages.contains_key(&page) {
            return;
        }
        let mut id = format!("wall-{}", self.book.images.len());
        while self.book.images.contains_key(&id)
            || self.book.images.contains_key(&format!("{id}-0"))
        {
            id.push('_')
        }
        match target {
            Target::Icon(i, alt, original) => {
                let keys = self.book.pages.get_mut(&page).unwrap();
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
                bg.hide_cells = false;
                for i in 0..18 {
                    if mask & (1 << i) != 0 {
                        bg.cells.insert(i, id.clone());
                    }
                }
            }
            Target::Side | Target::Page(_) | Target::Lock(_) => {
                let kind = target.kind();
                static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                id = format!(
                    "media-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                );
                while self.book.images.contains_key(&id) {
                    id.push('_')
                }
                self.book.images.insert(id.clone(), data.remove(0));
                self.book.movies.insert(id.clone(), movie.unwrap());
                if let Target::Lock(area) = target {
                    self.book.set_lock_image(area, id);
                } else {
                    let bg = self.book.backgrounds.entry(page).or_default();
                    if kind != 1 {
                        bg.hide_cells = !bg.cells.is_empty();
                        bg.buttons_only = true;
                        bg.image = id.clone();
                    }
                    if kind != 5 {
                        if bg.strip.starts_with("wall-") {
                            bg.strip.clear();
                        }
                        bg.side = id;
                    }
                }
            }
        }
        self.book.prune_media();
        self.textures = Default::default();
        self.message.clear();
        self.dirty = true;
    }
}

impl Book {
    // Release decoded animations only after their last use, including Win+L.
    pub(super) fn prune_media(&mut self) {
        self.movies.retain(|id, _| {
            id == &self.lock_image
                || id == &self.lock_buttons
                || id == &self.lock_side
                || self
                    .backgrounds
                    .values()
                    .any(|b| &b.image == id || &b.side == id)
        });
        self.images
            .retain(|id, _| !id.starts_with("media-") || self.movies.contains_key(id));
    }
}
