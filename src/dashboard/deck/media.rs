use super::*;
use image::{AnimationDecoder, DynamicImage, RgbImage, imageops::FilterType};
use std::io::Cursor;

pub fn size(kind: u8) -> (u32, u32) {
    match kind {
        1 => (85, 406),
        5 => (425, 255),
        6 => (854, 480),
        _ => (85, 85),
    }
}
pub fn rect((w, h): (u32, u32), kind: u8, [x, y, zoom]: [u8; 3]) -> (u32, u32, u32, u32) {
    let (tw, th) = size(kind);
    let scale = (w as f32 / tw as f32).min(h as f32 / th as f32) * 100. / (100. + zoom as f32);
    let cw = (tw as f32 * scale).round().clamp(1., w as f32) as u32;
    let ch = (th as f32 * scale).round().clamp(1., h as f32) as u32;
    (
        (w - cw) * u32::from(x.min(100)) / 100,
        (h - ch) * u32::from(y.min(100)) / 100,
        cw,
        ch,
    )
}
pub fn crop(img: DynamicImage, kind: u8, params: [u8; 3]) -> DynamicImage {
    let (x, y, w, h) = rect((img.width(), img.height()), kind, params);
    let (tw, th) = size(kind);
    img.crop_imm(x, y, w, h)
        .resize_exact(tw, th, FilterType::Triangle)
}
pub(super) struct Movie {
    kind: u8,
    frames: Vec<(u64, RgbImage)>,
    duration: u64,
    start: Instant,
}
impl Movie {
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 5 {
            return Err("Нет изображения".into());
        }
        let kind = bytes[0];
        if !matches!(kind, 1 | 5 | 6) {
            return Err("Неизвестный размер фона".into());
        }
        let params = [bytes[1], bytes[2], bytes[3]];
        let bytes = &bytes[4..];
        if bytes.len() > 16 * 1024 * 1024 {
            return Err("Файл больше 16 МБ".into());
        }
        let mut frames = Vec::new();
        let mut duration = 0;
        if bytes.starts_with(b"GIF") {
            use image::ImageDecoder;
            let mut gif = image::codecs::gif::GifDecoder::new(Cursor::new(bytes)).map_err(err)?;
            let (w, h) = gif.dimensions();
            let pixels = u64::from(w) * u64::from(h);
            let mut limits = image::Limits::default();
            limits.max_alloc = Some(96 * 1024 * 1024);
            limits.max_image_width = Some(4096);
            limits.max_image_height = Some(4096);
            gif.set_limits(limits).map_err(err)?;
            // GIF disposal is sequential. Resize only completed RGBA frames
            // in parallel, with at most 16 MiB extra source buffers in flight.
            let workers = std::thread::available_parallelism()
                .map_or(1, usize::from)
                .min(4)
                .min((4_194_304 / pixels.max(1)) as usize);
            let workers = if kind == 6 && workers > 1 { workers } else { 0 };
            std::thread::scope(|scope| -> Result<(), String> {
                let pool: Vec<_> = (0..workers)
                    .map(|_| {
                        let (tx, rx) = std::sync::mpsc::sync_channel::<(usize, DynamicImage)>(0);
                        (
                            tx,
                            scope.spawn(move || {
                                rx.into_iter()
                                    .map(|(i, img)| (i, crop(img, kind, params).into_rgb8()))
                                    .collect::<Vec<_>>()
                            }),
                        )
                    })
                    .collect();
                for (i, f) in gif.into_frames().enumerate() {
                    if i >= 240
                        || (i + 1) as u64 * u64::from(size(kind).0 * size(kind).1) > 32_000_000
                        || (i + 1) as u64 * pixels > 120_000_000
                    {
                        return Err(
                        "GIF слишком большой. До 240 кадров, 120 Мп исходных и 32 Мп после обрезки"
                            .into(),
                    );
                    }
                    let f = f.map_err(err)?;
                    let (n, d) = f.delay().numer_denom_ms();
                    duration += u64::from(n / d.max(1)).max(20);
                    let img = DynamicImage::ImageRgba8(f.into_buffer());
                    if pool.is_empty() {
                        frames.push((duration, crop(img, kind, params).into_rgb8()));
                    } else {
                        frames.push((duration, RgbImage::default()));
                        pool[i % workers]
                            .0
                            .send((i, img))
                            .map_err(|_| "Ошибка обработки GIF")?;
                    }
                }
                for (tx, job) in pool {
                    drop(tx);
                    for (i, img) in job.join().map_err(|_| "Ошибка обработки GIF")? {
                        frames[i].1 = img;
                    }
                }
                Ok(())
            })?;
        } else {
            let mut r = image::ImageReader::new(Cursor::new(bytes))
                .with_guessed_format()
                .map_err(err)?;
            let mut limits = image::Limits::default();
            limits.max_alloc = Some(128 * 1024 * 1024);
            limits.max_image_width = Some(8192);
            limits.max_image_height = Some(8192);
            r.limits(limits);
            duration = 1000;
            frames.push((
                duration,
                crop(r.decode().map_err(err)?, kind, params).into_rgb8(),
            ));
        }
        if frames.is_empty() {
            return Err("В GIF нет кадров".into());
        }
        Ok(Self {
            kind,
            frames,
            duration,
            start: Instant::now(),
        })
    }
    pub(super) fn len(&self) -> usize {
        self.frames.len()
    }
    pub fn animated(&self) -> bool {
        self.frames.len() > 1
    }
    pub(super) fn full_panel(&self) -> bool {
        self.kind == 6
    }
    pub fn index(&self) -> usize {
        let t = self.start.elapsed().as_millis() as u64 % self.duration;
        self.frames.partition_point(|(end, _)| *end <= t)
    }
    pub fn button(&self, n: usize, i: usize) -> RgbImage {
        let (x, y) = match self.kind {
            6 => (31 + 148 * (i % 6) as u32, 49 + 149 * (i / 6) as u32),
            5 => (85 * (i % 6) as u32, 85 * (i / 6) as u32),
            _ => (0, 0),
        };
        image::imageops::crop_imm(&self.frames[n].1, x, y, 85, 85).to_image()
    }
    fn side(&self, n: usize) -> RgbImage {
        let img = &self.frames[n].1;
        if self.kind == 6 {
            image::imageops::crop_imm(img, 759, 35, 85, 406).to_image()
        } else {
            img.clone()
        }
    }
}
#[derive(Clone, Copy)]
pub(super) enum LockTarget {
    Panel,
    Buttons,
    Side,
}

impl LockTarget {
    pub(super) fn kind(self) -> u8 {
        match self {
            Self::Panel => 6,
            Self::Buttons => 5,
            Self::Side => 1,
        }
    }
}

impl Book {
    pub(super) fn lock_images(&self) -> [&String; 3] {
        [&self.lock_image, &self.lock_buttons, &self.lock_side]
    }

    pub(super) fn set_lock_image(&mut self, target: LockTarget, id: String) {
        match target {
            LockTarget::Panel => {
                self.lock_image = id;
                self.lock_buttons.clear();
                self.lock_side.clear();
            }
            LockTarget::Buttons => self.lock_buttons = id,
            LockTarget::Side => self.lock_side = id,
        }
    }

    // Each surface can override the legacy panorama independently. A missing
    // reference falls back to that panorama, then to the active page.
    pub(super) fn lock_sources(&self) -> [Option<&String>; 2] {
        let panel = self
            .movies
            .get(&self.lock_image)
            .filter(|m| m.full_panel())
            .map(|_| &self.lock_image);
        [
            (&self.lock_buttons, LockTarget::Buttons),
            (&self.lock_side, LockTarget::Side),
        ]
        .map(|(id, area)| {
            self.movies
                .get(id)
                .filter(|m| m.kind == area.kind())
                .map(|_| id)
                .or(panel)
        })
    }

    pub fn movie(&self, pos: Pos) -> Option<&Movie> {
        let bg = self.backgrounds.get(&self.profiles[pos.0].pages[pos.1])?;
        self.movies.get(&bg.side).map(Arc::as_ref)
    }
    pub fn frames(&self, pos: Pos) -> [usize; 2] {
        let Some(bg) = self.backgrounds.get(&self.profiles[pos.0].pages[pos.1]) else {
            return [0, 0];
        };
        let index = |id: &String| self.movies.get(id).map_or(0, |m| m.index());
        let a = index(&bg.image);
        [
            a,
            if bg.side == bg.image {
                a
            } else {
                index(&bg.side)
            },
        ]
    }
    pub fn animated(&self, pos: Pos) -> bool {
        self.backgrounds
            .get(&self.profiles[pos.0].pages[pos.1])
            .is_some_and(|bg| {
                [&bg.image, &bg.side]
                    .iter()
                    .any(|id| self.movies.get(*id).is_some_and(|m| m.animated()))
            })
    }
    pub fn prepare_media(&mut self) -> Result<(), String> {
        let sources = self
            .backgrounds
            .values()
            .flat_map(|bg| [&bg.side, &bg.image])
            .chain([&self.lock_image, &self.lock_buttons, &self.lock_side]);
        for id in sources {
            if id.starts_with("media-")
                && !self.movies.contains_key(id)
                && let Some(bytes) = self.images.get(id)
            {
                self.movies
                    .insert(id.clone(), Arc::new(Movie::decode(bytes)?));
            }
        }
        // The original import flattened the alpha channel. Derive masks without modifying it.
        let template = "HotSpot/StreamDock/icons/grids.neon.zenithssbm.sdIconPack/icons/80sBlankZenithssbm.png";
        let blank = std::env::var_os("APPDATA")
            .and_then(|root| render::decode(&PathBuf::from(root).join(template)).ok())
            .map(|im| im.resize_exact(85, 85, FilterType::Triangle).into_rgb8())
            .unwrap_or_else(|| RgbImage::new(85, 85));
        for (id, data) in &self.images {
            if id.eq_ignore_ascii_case("neon:nvidia") && data.len() == 85 * 85 * 4 {
                self.masks
                    .insert(id.clone(), Arc::new(neon::sharp_logo(data).into_raw()));
                continue;
            }
            if !id.starts_with("vendor") || data.len() != 85 * 85 * 3 {
                continue;
            }
            let src = RgbImage::from_raw(85, 85, data.clone()).unwrap();
            let purple = src
                .pixels()
                .filter(|p| p[0] > p[1].saturating_add(18) && p[2] > p[1].saturating_add(18))
                .count()
                > 1400;
            let blue_back = src
                .pixels()
                .filter(|p| {
                    p[0].abs_diff(98) < 15 && p[1].abs_diff(159) < 15 && p[2].abs_diff(188) < 15
                })
                .count()
                > 3000;
            // Soundpad's white glyph was flattened onto a turquoise disk.
            // Its red channel separates the speaker from both disk and corners.
            let sound = src
                .pixels()
                .filter(|p| {
                    p[0].abs_diff(49) < 16 && p[1].abs_diff(175) < 16 && p[2].abs_diff(145) < 16
                })
                .count()
                > 2200
                && self
                    .pages
                    .values()
                    .flatten()
                    .any(|k| k.image == *id && k.action == "soundpadplay");
            let mask = if sound {
                image::RgbaImage::from_fn(85, 85, |x, y| {
                    let a = (u16::from(src[(x, y)][0].saturating_sub(75)) * 255 / 170).min(255);
                    image::Rgba([255, 255, 255, a as u8])
                })
            } else if blue_back {
                image::RgbaImage::from_fn(85, 85, |x, y| {
                    let r = src[(x, y)][0];
                    image::Rgba([
                        255,
                        255,
                        255,
                        ((r.saturating_sub(106) as u16 * 255) / 149) as u8,
                    ])
                })
            } else if purple {
                neon::isolate(&src, &blank)
            } else {
                image::RgbaImage::from_fn(85, 85, |x, y| {
                    let [r, g, b] = src[(x, y)].0;
                    let a = r.max(g).max(b).saturating_sub(30).saturating_mul(2);
                    image::Rgba([r, g, b, a])
                })
            };
            self.masks.insert(id.clone(), Arc::new(mask.into_raw()));
        }
        Ok(())
    }
}
#[derive(Default)]
pub(super) struct LockPanel {
    pub open: bool,
    path: String,
    preview: Option<(Backdrop, [usize; 2], egui::TextureHandle)>,
}

impl LockPanel {
    fn show_image(&mut self, ui: &mut Ui, book: &Book, pos: Pos) {
        let view = book.background_only(pos);
        let bg = &view.backgrounds[&view.profiles[pos.0].pages[pos.1]];
        let frames = view.frames(pos);
        if self
            .preview
            .as_ref()
            .is_none_or(|(prev, n, _)| prev != bg || *n != frames)
        {
            // Show the same crops as the device, including two independent GIF clocks.
            let mut thumb = RgbImage::new(506, 267);
            for i in (0..18).filter(|i| i % 6 != 5) {
                let mut key = view.visual(pos, i);
                if let Some((_, _, n)) = &mut key.layer {
                    *n = frames[0];
                }
                let tile = render::display(&view, &key, "", true);
                image::imageops::replace(
                    &mut thumb,
                    &tile,
                    (i % 6 * 91) as i64,
                    (i / 6 * 91) as i64,
                );
            }
            let side = canvas(&view, pos, &Default::default(), frames[1]);
            let side = image::imageops::resize(&side, 56, 267, FilterType::Triangle);
            image::imageops::replace(&mut thumb, &side, 450, 0);
            let image = egui::ColorImage::from_rgb([506, 267], thumb.as_raw());
            if let Some((prev, n, texture)) = &mut self.preview {
                prev.clone_from(bg);
                *n = frames;
                texture.set(image, Default::default());
            } else {
                let texture = ui
                    .ctx()
                    .load_texture("lock-preview", image, Default::default());
                self.preview = Some((bg.clone(), frames, texture));
            }
        }
        let width = ui.available_width().min(320.);
        if let Some((_, _, texture)) = &self.preview {
            ui.image((texture.id(), vec2(width, width * 267. / 506.)));
        }
        if view.animated(pos) {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
    }
}

impl Editor {
    pub(super) fn lock_background(&mut self, ui: &mut Ui, page: &str) {
        use LockTarget::*;
        ui.label(RichText::new("При блокировке Windows · Win+L").strong());
        ui.small("Для всех профилей. Кнопки и боковой экран можно настроить отдельно.");
        let panel = &mut self.lock_panel;
        let mut change = None;
        if self.book.lock_images().iter().any(|id| !id.is_empty()) {
            panel.show_image(ui, &self.book, self.pos);
        } else {
            panel.preview = None;
            ui.small("Сейчас используется фон открытой страницы.");
        }
        ui.separator();
        ui.small("PNG, JPEG или GIF · до 16 МБ");
        ui.push_id("lock-image", |ui| assets::image_path(ui, &mut panel.path));
        ui.add_enabled_ui(!self.assets.busy(), |ui| {
            for (area, label, hint) in [
                (Buttons, "15 кнопок…", "425 × 255 · 5∶3"),
                (Side, "Боковой экран…", "85 × 406"),
                (Panel, "Вся панель…", "854 × 480"),
            ] {
                ui.horizontal_wrapped(|ui| {
                    if ui.button(label).clicked()
                        && let Some(path) = assets::pick_path(&mut panel.path)
                    {
                        self.assets
                            .choose(ui, String::new(), assets::Target::Lock(area), path);
                    }
                    ui.small(hint);
                });
            }
            if let Some(bg) = self.book.backgrounds.get(page)
                && (bg.image != self.book.lock_image
                    || !self.book.lock_buttons.is_empty()
                    || !self.book.lock_side.is_empty())
                && self
                    .book
                    .movies
                    .get(&bg.image)
                    .is_some_and(|m| m.full_panel())
                && ui.button("Взять панораму этой страницы").clicked()
            {
                change = Some((Panel, bg.image.clone()));
            }
            if !self.book.lock_buttons.is_empty() || !self.book.lock_side.is_empty() {
                ui.small("«Вся панель» заменит оба отдельных фона.");
                ui.horizontal_wrapped(|ui| {
                    if !self.book.lock_buttons.is_empty() && ui.button("Сбросить кнопки").clicked()
                    {
                        change = Some((Buttons, String::new()));
                    }
                    if !self.book.lock_side.is_empty() && ui.button("Сбросить экран").clicked()
                    {
                        change = Some((Side, String::new()));
                    }
                });
            }
            if self.book.lock_images().iter().any(|id| !id.is_empty())
                && ui.button("Вернуть фон текущей страницы").clicked()
            {
                change = Some((Panel, String::new()));
            }
        });
        if let Some((area, image)) = change {
            self.book.set_lock_image(area, image);
            self.book.prune_media();
            self.dirty = true;
            self.message.clear();
        }
        ui.small("Нажми «Сохранить профиль», чтобы оставить фон после перезапуска.");
    }
}

pub fn canvas(book: &Book, pos: Pos, values: &[String; 18], frame: usize) -> RgbImage {
    let mut full = book
        .movie(pos)
        .map(|m| m.side(frame))
        .unwrap_or_else(|| RgbImage::new(85, 406));
    for (i, y) in [(5, 14), (11, 163), (17, 312)] {
        let k = book.visual(pos, i);
        if k == Key::default() {
            continue;
        }
        let base = image::imageops::crop_imm(&full, 0, y, 85, 85).to_image();
        let tile = render::display_on(book, &k, &values[i], true, Some(base));
        image::imageops::replace(&mut full, &tile, 0, i64::from(y));
    }
    full
}

pub fn preview(full: &RgbImage, row: usize) -> RgbImage {
    let start = row as u32 * 406 / 3;
    let end = (row as u32 + 1) * 406 / 3;
    image::imageops::resize(
        &image::imageops::crop_imm(full, 0, start, 85, end - start).to_image(),
        85,
        85,
        FilterType::Triangle,
    )
}

#[cfg(test)]
pub(super) fn demo(kind: u8) -> Vec<u8> {
    let mut data = vec![kind, 50, 50, 0];
    {
        let mut enc = image::codecs::gif::GifEncoder::new(&mut data);
        for rgb in [[8, 80, 120, 255], [90, 20, 120, 255], [10, 100, 60, 255]] {
            let img = image::RgbaImage::from_pixel(170, 96, image::Rgba(rgb));
            enc.encode_frame(image::Frame::from_parts(
                img,
                0,
                0,
                image::Delay::from_numer_denom_ms(1200, 1),
            ))
            .unwrap();
        }
    }
    data
}
#[test]
fn locked_panel_preserves_only_the_gif_and_its_clock() {
    let mut book = blank();
    let pos = (0, 0);
    for (i, key) in book.pages.get_mut("0").unwrap().iter_mut().enumerate() {
        key.action = if i % 6 == 5 { "cpu" } else { "next" }.into();
        key.title = "secret".into();
        key.image = "colorff0000".into();
    }
    let bg = book.backgrounds.entry("0".into()).or_default();
    bg.image = "media-full".into();
    bg.side = bg.image.clone();
    book.images.insert(bg.image.clone(), demo(6));
    book.prepare_media().unwrap();
    let view = book.background_only(pos);
    let movie = &book.movies["media-full"];
    assert!(Arc::ptr_eq(movie, &view.movies["media-full"]));
    assert!(view.keys(pos).iter().all(|k| *k == Key::default()));
    let stale = std::array::from_fn(|_| "99%".to_owned());
    for frame in 0..movie.len() {
        assert_eq!(canvas(&view, pos, &stale, frame), movie.side(frame));
        for i in (0..18).filter(|i| i % 6 != 5) {
            let mut key = view.visual(pos, i);
            key.layer.as_mut().unwrap().2 = frame;
            assert_eq!(
                render::display(&view, &key, "", true),
                movie.button(frame, i)
            );
        }
    }
    assert_eq!(book.keys(pos)[0].title, "secret");
    assert_eq!(book.keys(pos)[5].action, "cpu");
}

#[test]
fn locked_static_page_preserves_cell_and_page_backgrounds_without_clock() {
    let mut book = blank();
    book.add(Some(0));
    let pos = (0, 1);
    let id = book.profiles[0].pages[1].clone();
    let bg = book.backgrounds.entry(id).or_default();
    bg.color = [12, 34, 56];
    bg.strip = "clock".into();
    bg.cells.insert(0, "wall-cell".into());
    book.images
        .insert("wall-cell".into(), vec![42; 85 * 85 * 3]);
    let view = book.background_only(pos);
    for i in 0..18 {
        let k = view.visual(pos, i);
        assert!(k.action.is_empty());
        let rgb = if i == 0 { [42; 3] } else { [12, 34, 56] };
        assert!(
            render::display(&view, &k, "", true)
                .pixels()
                .all(|p| p.0 == rgb)
        );
    }
    assert_eq!(book.visual(pos, 5).action, "clock_h");
}

#[test]
fn independent_animated_layers_survive_profile_reload() {
    let mut b = blank();
    let bg = b.backgrounds.entry("0".into()).or_default();
    bg.image = "media-buttons".into();
    bg.side = "media-screen".into();
    bg.buttons_only = true;
    b.images.insert(bg.image.clone(), demo(5));
    b.images.insert(bg.side.clone(), demo(1));
    b.pages.get_mut("0").unwrap()[5].action = "cpu".into();
    let mut book: Book = serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap();
    book.prepare_media().unwrap();
    assert!(book.animated((0, 0)));
    assert_eq!(
        book.movies["media-buttons"].frames[0].1.dimensions(),
        (425, 255)
    );
    let mut vals = std::array::from_fn(|_| String::new());
    vals[5] = "77%".into();
    let full = canvas(&book, (0, 0), &vals, 0);
    assert_eq!(full.dimensions(), (85, 406));
    for y in [0, 15, 125, 288, 405] {
        assert_eq!(full[(0, y)], full[(0, 0)]);
    }
    assert_ne!(full[(0, 0)], canvas(&book, (0, 0), &vals, 1)[(0, 0)]);
    assert_eq!(book.visual((0, 0), 5).action, "cpu");
    book.backgrounds.get_mut("0").unwrap().strip = "hidden".into();
    assert!(
        canvas(&book, (0, 0), &vals, 0)
            .pixels()
            .all(|p| *p == full[(0, 0)])
    );
    assert_eq!(book.keys((0, 0))[5].action, "cpu");
}
#[test]
fn full_panel_decode_preserves_order_delays_and_pixels() {
    let data = demo(6);
    let movie = Movie::decode(&data).unwrap();
    let source = image::codecs::gif::GifDecoder::new(Cursor::new(&data[4..])).unwrap();
    assert_eq!(movie.frames.len(), 3);
    assert_eq!(movie.duration, 3600);
    for (i, frame) in source.into_frames().enumerate() {
        let rgba = DynamicImage::ImageRgba8(frame.unwrap().into_buffer());
        assert_eq!(movie.frames[i].0, (i + 1) as u64 * 1200);
        assert_eq!(movie.frames[i].1, crop(rgba, 6, [50, 50, 0]).into_rgb8());
    }
    assert!(Movie::decode(&data[..data.len() / 2]).is_err());
}

#[test]
fn crop_bounds_and_panel_coordinates() {
    assert_eq!(rect((100, 50), 0, [100, 0, 0]), (50, 0, 50, 50));
    assert_eq!(rect((100, 50), 0, [0, 100, 100]), (0, 25, 25, 25));
    let movie = Movie::decode(&demo(6)).unwrap();
    assert_eq!(movie.side(0).dimensions(), (85, 406));
    for i in (0..18).filter(|i| i % 6 != 5) {
        assert_ne!(movie.button(0, i), movie.button(2, i));
    }
    assert!(Movie::decode(&[6, 50, 50, 0, 0]).is_err());
}

pub(super) struct Batch {
    pages: std::collections::BTreeSet<String>,
    buttons: bool,
    side: bool,
}
impl Default for Batch {
    fn default() -> Self {
        Self {
            pages: Default::default(),
            buttons: true,
            side: true,
        }
    }
}
impl Batch {
    fn copy(&self, book: &mut Book, id: &str) {
        let source = book.backgrounds.get(id).cloned().unwrap_or_default();
        for dest in &self.pages {
            if dest == id || !book.pages.contains_key(dest) {
                continue;
            }
            let bg = book.backgrounds.entry(dest.clone()).or_default();
            if self.buttons {
                bg.image.clone_from(&source.image);
                bg.color = source.color;
                bg.buttons_only = true;
                bg.hide_cells = source.hide_cells;
            }
            if self.side {
                bg.side.clone_from(&source.side);
                if bg.strip.starts_with("wall-") {
                    bg.strip.clear();
                }
                if source.strip.starts_with("wall-") {
                    bg.strip.clone_from(&source.strip);
                }
            }
        }
    }
    pub fn ui(&mut self, ui: &mut Ui, book: &mut Book, id: &str, dirty: &mut bool) {
        ui.collapsing("На страницы…", |ui| {
            self.pages.remove(id);
            ui.small("Скопировать фон открытой страницы");
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.buttons, "Кнопок");
                ui.checkbox(&mut self.side, "Полосы");
            });
            ui.horizontal_wrapped(|ui| {
                if ui.button("Выбрать все").clicked() {
                    self.pages.extend(
                        book.profiles
                            .iter()
                            .flat_map(|p| p.pages.iter())
                            .filter(|s| *s != id)
                            .cloned(),
                    );
                }
                if ui.button("Снять выбор").clicked() {
                    self.pages.clear();
                }
            });
            for (pi, profile) in book.profiles.iter().enumerate() {
                let targets = || profile.pages.iter().filter(|s| *s != id);
                if targets().next().is_none() {
                    continue;
                }
                ui.push_id(pi, |ui| {
                    let mut all = targets().all(|s| self.pages.contains(s));
                    let count = targets().filter(|s| self.pages.contains(*s)).count();
                    let title = format!("{} · {}", profile.name, count);
                    let partial = count > 0 && !all;
                    if ui
                        .add(egui::Checkbox::new(&mut all, title).indeterminate(partial))
                        .changed()
                    {
                        for page in targets() {
                            self.select(page, all)
                        }
                    }
                    ui.collapsing("Страницы", |ui| {
                        let mut start = 0;
                        while start < profile.pages.len() {
                            let range = book.group((pi, start));
                            let first = &profile.pages[start];
                            start = range.end;
                            ui.push_id(first, |ui| {
                                if let Some(name) = book.groups.get(first) {
                                    if range.len() == 1 && first == id {
                                        ui.weak(format!("{name} •"));
                                        return;
                                    }
                                    let mut selected = range
                                        .clone()
                                        .filter(|i| profile.pages[*i] != id)
                                        .all(|i| self.pages.contains(&profile.pages[i]));
                                    if ui.checkbox(&mut selected, name).changed() {
                                        for i in range.clone() {
                                            if profile.pages[i] != id {
                                                self.select(&profile.pages[i], selected)
                                            }
                                        }
                                    }
                                }
                                ui.horizontal_wrapped(|ui| {
                                    for (n, i) in range.enumerate() {
                                        let page = &profile.pages[i];
                                        let selected = self.pages.contains(page);
                                        if page == id {
                                            ui.weak(format!("{} •", n + 1));
                                        } else if ui
                                            .selectable_label(selected, format!(" {} ", n + 1))
                                            .clicked()
                                        {
                                            self.select(page, !selected)
                                        }
                                    }
                                });
                            });
                        }
                    });
                });
            }
            ui.small(
                "Назначения и виджеты сохранятся. Проверь результат перед сохранением профиля.",
            );
            if ui
                .add_enabled(
                    (self.buttons || self.side) && !self.pages.is_empty(),
                    egui::Button::new(format!("Применить · {}", self.pages.len())),
                )
                .clicked()
            {
                self.copy(book, id);
                self.pages.clear();
                *dirty = true;
            }
        });
    }
    fn select(&mut self, id: &str, selected: bool) {
        if selected {
            self.pages.insert(id.into());
        } else {
            self.pages.remove(id);
        }
    }
}
#[test]
fn batch_shares_media_without_replacing_assignments() {
    let mut b = blank();
    b.add(Some(0));
    b.add(None);
    let a = b.profiles[0].pages[1].clone();
    let c = b.profiles[1].pages[0].clone();
    let src = b.backgrounds.entry("0".into()).or_default();
    src.image = "media-shared".into();
    src.side = src.image.clone();
    b.backgrounds.entry(a.clone()).or_default().strip = "clock".into();
    b.pages.get_mut(&c).unwrap()[5].action = "cpu".into();
    let mut batch = Batch::default();
    batch.select(&a, true);
    batch.select(&c, true);
    batch.side = false;
    batch.copy(&mut b, "0");
    assert!(b.backgrounds[&a].side.is_empty());
    batch.side = true;
    batch.copy(&mut b, "0");
    assert_eq!(b.backgrounds[&a].strip, "clock");
    assert_eq!(b.backgrounds[&c].side, "media-shared");
    assert_eq!(b.backgrounds[&a].image, "media-shared");
    assert_eq!(b.pages[&c][5].action, "cpu");
}
