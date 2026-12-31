use super::*;
use image::{RgbImage, RgbaImage, imageops};

pub(super) struct Icon {
    name: String,
    pixels: Vec<u8>,
    texture: egui::TextureHandle,
}

// This local pack includes a blank tile with the same stars and grid.
pub(super) fn isolate(src: &RgbImage, blank: &RgbImage) -> RgbaImage {
    // On dense marks (notably NVIDIA), bloom fills in the negative space.
    // Keep the hard white strokes and their antialiased edges instead.
    let dense = src.pixels().filter(|p| p[1] > 210).count() * 5 > src.len() / 3;
    if dense {
        let mask = RgbaImage::from_fn(src.width(), src.height(), |x, y| {
            let g = src[(x, y)][1];
            let a = if g > blank[(x, y)][1].saturating_add(82) {
                (u16::from(g.saturating_sub(155)) * 255 / 80).min(255) as u8
            } else {
                0
            };
            image::Rgba([255, 255, 255, a])
        });
        return outline(&mask);
    }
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
// Keep the one-pixel keyline separate from the tinted foreground.
fn outline(mask: &RgbaImage) -> RgbaImage {
    let (w, h) = mask.dimensions();
    RgbaImage::from_fn(w, h, |x, y| {
        let pixel = mask[(x, y)];
        if pixel[3] < 48
            && (y.saturating_sub(1)..=(y + 1).min(h - 1))
                .any(|j| (x.saturating_sub(1)..=(x + 1).min(w - 1)).any(|i| mask[(i, j)][3] > 150))
        {
            image::Rgba([0, 0, 0, 170])
        } else {
            pixel
        }
    })
}

// The older transparent pack already contains bloom. Reconstruct the
// high-contrast mark in memory without overwriting the user's PNG.
pub(super) fn sharp_logo(data: &[u8]) -> RgbaImage {
    let mask = RgbaImage::from_fn(85, 85, |x, y| {
        let i = (85 * y + x) as usize * 4;
        let strength = u16::from(data[i + 1]) * u16::from(data[i + 3]) / 255;
        let alpha = (strength.saturating_sub(155) * 255 / 80).min(255);
        image::Rgba([255, 255, 255, alpha as u8])
    });
    outline(&mask)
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
pub(super) fn paint(book: &Book, id: &str, img: &mut RgbImage, tint: Option<[u8; 3]>) -> bool {
    let pixels = if let Some(key) = id.strip_prefix("clear:") {
        book.masks.get(key).map(|a| a.as_ref())
    } else if tint.is_some() && book.masks.contains_key(id) {
        // Original preset mode keeps the flattened tile underneath the mask.
        book.masks.get(id).map(|a| a.as_ref())
    } else {
        book.images.get(id)
    };
    let Some(data) = pixels.filter(|v| v.len() == 85 * 85 * 4) else {
        return false;
    };
    let outlined = id.starts_with("clear:")
        || book.masks.contains_key(id)
        || id.eq_ignore_ascii_case("neon:nvidia");
    // A fully opaque import has no silhouette. Preserve its shading instead
    // of replacing the entire square with one solid color.
    let opaque = tint.is_some() && data.chunks_exact(4).all(|p| p[3] == 255);
    for (p, rgba) in img.pixels_mut().zip(data.chunks_exact(4)) {
        let a = rgba[3] as u16;
        let ink = match tint {
            Some(_) if outlined && rgba == [0, 0, 0, 170] => [0; 3],
            Some(color) if opaque => {
                let light =
                    (77 * u16::from(rgba[0]) + 150 * u16::from(rgba[1]) + 29 * u16::from(rgba[2]))
                        >> 8;
                color.map(|c| (u16::from(c) * light / 255) as u8)
            }
            Some(color) => color,
            None => [rgba[0], rgba[1], rgba[2]],
        };
        for (v, src) in p.0.iter_mut().zip(ink) {
            *v = ((*v as u16 * (255 - a) + src as u16 * a) / 255) as u8;
        }
    }
    true
}
pub(super) fn load(ctx: &Context) -> Vec<Icon> {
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
        let mut pixels = src
            .resize_exact(85, 85, imageops::FilterType::Lanczos3)
            .into_rgba8()
            .into_raw();
        if name.eq_ignore_ascii_case("nvidia") {
            pixels = sharp_logo(&pixels).into_raw();
        }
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
        let Some(pack) = &self.pack else {
            ui.spinner();
            ui.label("Загрузка значков…");
            return;
        };
        if pack.is_empty() {
            if ui.button("Импорт из Stream Dock").clicked() {
                self.assets.neon(ui, true);
                self.pack = None;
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
