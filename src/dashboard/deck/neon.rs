use super::*;
use image::{RgbImage, RgbaImage, imageops};

pub(super) struct Icon {
    name: String,
    pixels: Vec<u8>,
    texture: egui::TextureHandle,
}

// This local pack includes a blank tile with the same stars and grid.
fn isolate(src: &RgbImage, blank: &RgbImage) -> RgbaImage {
    // The green channel separates the white strokes from the purple haze.
    // Rebuild the halo from those strokes so it cannot carry the grid.
    let lines = image::GrayImage::from_fn(src.width(), src.height(), |x, y| {
        let green = src[(x, y)][1];
        if green <= blank[(x, y)][1].saturating_add(82) {
            return image::Luma([0]);
        }
        image::Luma([((green.saturating_sub(102) as u16 * 255) / 128).min(255) as u8])
    });
    let halo = imageops::blur(&lines, 4.);
    RgbaImage::from_fn(src.width(), src.height(), |x, y| {
        let a = lines[(x, y)][0] as u16;
        let h = halo[(x, y)][0] as u16 * (255 - a) / 255;
        let total = a + h;
        if total == 0 {
            return image::Rgba([0; 4]);
        }
        let color = |v: u16| ((255 * a + v * h) / total) as u8;
        image::Rgba([color(227), color(90), 255, total as u8])
    })
}
pub(super) fn import() -> Result<usize, String> {
    let src = PathBuf::from(std::env::var_os("APPDATA").ok_or("Нет APPDATA")?)
        .join("HotSpot/StreamDock/icons/grids.neon.zenithssbm.sdIconPack/icons");
    let dst = dir().join("Neon");
    let blank = render::decode(&src.join("80sBlankZenithssbm.png"))?.into_rgb8();
    fs::create_dir_all(&dst).map_err(err)?;
    let mut count = 0;
    for entry in fs::read_dir(src).map_err(err)? {
        let path = entry.map_err(err)?.path();
        let Some(name) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_prefix("80s"))
            .and_then(|n| {
                n.strip_suffix("Zenithssbm.png")
                    .or_else(|| n.strip_suffix("Zenithsbbm.png"))
            })
        else {
            continue;
        };
        if name == "Blank" {
            continue;
        }
        let output = dst.join(format!("{name}.png"));
        if !output.exists() {
            let img = render::decode(&path)?.into_rgb8();
            if img.dimensions() != blank.dimensions() {
                continue;
            }
            isolate(&img, &blank).save(output).map_err(err)?;
        }
        count += 1;
    }
    Ok(count)
}
pub(super) fn paint(book: &Book, id: &str, img: &mut RgbImage) -> bool {
    if !id.starts_with("neon:") {
        return false;
    }
    let Some(data) = book.images.get(id).filter(|v| v.len() == 85 * 85 * 4) else {
        return false;
    };
    for (p, rgba) in img.pixels_mut().zip(data.chunks_exact(4)) {
        let a = rgba[3] as u16;
        for (v, &src) in p.0.iter_mut().zip(rgba) {
            *v = ((*v as u16 * (255 - a) + src as u16 * a) / 255) as u8;
        }
    }
    true
}
fn load(ctx: &Context) -> Vec<Icon> {
    let mut icons = vec![];
    for entry in fs::read_dir(dir().join("Neon"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let path = entry.path();
        if !path.extension().is_some_and(|e| e == "png") {
            continue;
        }
        let Ok(src) = render::decode(&path) else {
            continue;
        };
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let pixels = src
            .resize_exact(85, 85, imageops::FilterType::Lanczos3)
            .into_rgba8()
            .into_raw();
        let texture = ctx.load_texture(
            &name,
            egui::ColorImage::from_rgba_unmultiplied([85, 85], &pixels),
            Default::default(),
        );
        icons.push(Icon {
            name,
            pixels,
            texture,
        });
    }
    icons.sort_by_key(|i| i.name.to_lowercase());
    icons
}
impl Editor {
    pub(super) fn neon_grid(&mut self, ui: &mut Ui, height: f32) {
        let covered = self.covered(self.idx);
        let pack = self.pack.get_or_insert_with(|| load(ui.ctx()));
        if pack.is_empty() {
            if ui.button("Импорт из Stream Dock").clicked() {
                match import() {
                    Ok(n) => {
                        self.message = format!("Импортировано {n}");
                        self.pack = None;
                    }
                    Err(e) => self.message = format!("Не удалось загрузить Grids Neon. {e}"),
                }
            }
            return;
        }
        let query = self.query.trim().to_lowercase();
        egui::ScrollArea::vertical()
            .id_salt("neon")
            .max_height(height)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for icon in pack
                        .iter()
                        .filter(|i| i.name.to_lowercase().contains(&query))
                    {
                        let img = egui::Image::new((icon.texture.id(), Vec2::splat(43.)));
                        if ui
                            .add(egui::Button::image(img))
                            .on_hover_text(&icon.name)
                            .clicked()
                        {
                            if covered {
                                self.message = "Сначала верни виджеты".into();
                                continue;
                            }
                            let page = &self.book.profiles[self.pos.0].pages[self.pos.1];
                            let k = &mut self.book.pages.get_mut(page).unwrap()[self.idx];
                            let id = format!("neon:{}", icon.name);
                            self.book
                                .images
                                .entry(id.clone())
                                .or_insert_with(|| icon.pixels.clone());
                            if self.second && matches!(k.action.as_str(), "toggle" | "mute") {
                                k.alternate = id
                            } else {
                                k.image = id
                            }
                            self.dirty = true;
                        }
                    }
                });
            });
    }
}
#[test]
fn matching_grid_is_clear() {
    let blank = RgbImage::from_pixel(2, 1, image::Rgb([4, 8, 16]));
    assert_eq!(isolate(&blank, &blank)[(0, 0)][3], 0);
    let mut src = blank.clone();
    src.put_pixel(1, 0, image::Rgb([255; 3]));
    let result = isolate(&src, &blank);

    assert!(result[(1, 0)][3] > 240);
}
