use super::*;
use std::sync::OnceLock;

pub fn browse() -> Option<String> {
    browse_file(false)
}
pub fn browse_file(spl: bool) -> Option<String> {
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    let mut path = vec![0u16; 32768];
    let filter: Vec<_> = if spl {
        "Soundpad\0*.spl\0\0"
    } else {
        "PNG, JPEG, GIF\0*.png;*.jpg;*.jpeg;*.gif\0\0"
    }
    .encode_utf16()
    .collect();
    unsafe {
        let mut dialog: OPENFILENAMEW = std::mem::zeroed();
        dialog.lStructSize = std::mem::size_of_val(&dialog) as _;
        dialog.hwndOwner = windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
        dialog.lpstrFilter = filter.as_ptr();
        dialog.lpstrFile = path.as_mut_ptr();
        dialog.nMaxFile = path.len() as _;
        dialog.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER;
        if GetOpenFileNameW(&mut dialog) == 0 {
            return None;
        }
    }
    Some(String::from_utf16_lossy(
        &path[..path.iter().position(|v| *v == 0)?],
    ))
}

pub(super) fn atlas() -> &'static image::RgbaImage {
    static DATA: OnceLock<image::RgbaImage> = OnceLock::new();
    DATA.get_or_init(|| {
        image::load_from_memory(include_bytes!("tabler.png"))
            .expect("Tabler")
            .into_rgba8()
    })
}
pub fn paint(id: &str, img: &mut image::RgbImage, color: Option<[u8; 3]>) -> bool {
    if audio_picker::custom(id) {
        audio_picker::paint(id, img, color.unwrap_or([255; 3]));
        return true;
    }
    let Some(n) = id.strip_prefix("tabler:").and_then(|s| {
        include_str!("tabler.txt")
            .split_whitespace()
            .position(|v| v == s)
    }) else {
        return false;
    };
    let src = atlas();
    let ink = color.unwrap_or([255; 3]);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let a = src.get_pixel(x + (n % 10) as u32 * 85, y + (n / 10) as u32 * 85)[3] as u16;
        for (v, c) in p.0.iter_mut().zip(ink) {
            *v = ((*v as u16 * (255 - a) + u16::from(c) * a) / 255) as u8;
        }
    }
    true
}
impl Editor {
    pub(super) fn icon_grid(&mut self, ui: &mut Ui, height: f32) {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.neon, false, "Tabler");
            ui.selectable_value(&mut self.neon, true, "Неон");
        });
        if self.neon {
            self.neon_grid(ui, height);
            return;
        }
        let Some(tex) = self.atlas.as_ref().map(|t| t.id()) else {
            ui.spinner();
            return;
        };
        let query = self.query.trim().to_lowercase();

        egui::ScrollArea::vertical()
            .id_salt("icon_grid")
            .max_height(height)
            .min_scrolled_height(height)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (i, name) in include_str!("tabler.txt").split_whitespace().enumerate() {
                        if !name.contains(&query) {
                            continue;
                        }
                        let size = vec2(0.1, 85. / atlas().height() as f32);
                        let uv = Rect::from_min_size(
                            pos2((i % 10) as f32 * size.x, (i / 10) as f32 * size.y),
                            size,
                        );
                        let img = egui::Image::new((tex, Vec2::splat(43.))).uv(uv);
                        if ui
                            .add(egui::Button::image(img))
                            .on_hover_text(name)
                            .clicked()
                        {
                            if self.covered(self.idx) {
                                self.message = "Сначала верни виджеты".into();
                                continue;
                            }
                            let id = &self.book.profiles[self.pos.0].pages[self.pos.1];
                            let k = &mut self.book.pages.get_mut(id).unwrap()[self.idx];
                            let image = format!("tabler:{name}");
                            if matches!(k.action.as_str(), "toggle" | "mute") && self.second {
                                k.alternate = image
                            } else {
                                k.image = image
                            }
                            self.dirty = true;
                            self.selection = 0;
                        }
                    }
                });
            });
    }
}
