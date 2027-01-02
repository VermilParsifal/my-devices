use super::*;
use image::{RgbImage, codecs::jpeg::JpegEncoder, imageops};
use std::ptr::null_mut;
use windows_sys::{
    Win32::{Foundation::RECT, Graphics::Gdi::*},
    core::w,
};
pub(super) fn decode(file: &Path) -> Result<image::DynamicImage, String> {
    if fs::metadata(file).map_err(err)?.len() > 16 * 1024 * 1024 {
        return Err("Файл больше 16 МБ".into());
    }
    let mut r = image::ImageReader::open(file)
        .map_err(err)?
        .with_guessed_format()
        .map_err(err)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    r.limits(limits);
    r.decode().map_err(err)
}
fn caption(img: &mut RgbImage, label: &str, top: i32, bottom: i32, size: i32, color: [u8; 3]) {
    if label.is_empty() {
        return;
    }
    let wide = label
        .chars()
        .take(64)
        .collect::<String>()
        .encode_utf16()
        .collect::<Vec<_>>();
    // Render into a top-down DIB to support Cyrillic without shipping a font.
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return;
        }
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as _;
        info.bmiHeader.biWidth = 85;
        info.bmiHeader.biHeight = -85;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut ptr = null_mut();
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut ptr, null_mut(), 0);
        if bmp.is_null() {
            DeleteDC(dc);
            return;
        }
        let prev = SelectObject(dc, bmp);
        let pixels = std::slice::from_raw_parts_mut(ptr as *mut u8, 85 * 85 * 4);
        for (src, dst) in img.pixels().zip(pixels.chunks_exact_mut(4)) {
            let [r, g, b] = src.0;
            dst.copy_from_slice(&[b, g, r, 0])
        }
        let font = CreateFontW(-size, 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 4, 0, w!("Segoe UI"));
        let old = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        let [r, g, b] = color;
        SetTextColor(dc, u32::from_le_bytes([r, g, b, 0]));
        let mut rect = RECT {
            left: 1,
            right: 84,
            top,
            bottom,
        };
        DrawTextW(
            dc,
            wide.as_ptr(),
            wide.len() as i32,
            &mut rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        GdiFlush();
        for (dst, src) in img.pixels_mut().zip(pixels.chunks_exact(4)) {
            dst.0 = [src[2], src[1], src[0]]
        }
        SelectObject(dc, old);
        SelectObject(dc, prev);
        DeleteObject(font);
        DeleteObject(bmp);
        DeleteDC(dc);
    }
}
pub fn tile(book: &Book, k: &Key, value: &str) -> RgbImage {
    display(book, k, value, true)
}
pub fn display(book: &Book, k: &Key, value: &str, continuous: bool) -> RgbImage {
    let base = k
        .layer
        .as_ref()
        .and_then(|(id, i, n)| book.movies.get(id).map(|m| m.button(*n, *i)));
    display_on(book, k, value, continuous, base)
}
pub(super) fn display_on(
    book: &Book,
    k: &Key,
    value: &str,
    continuous: bool,
    base: Option<RgbImage>,
) -> RgbImage {
    if matches!(k.action.as_str(), "cursor_center" | "cursor_tv" | "display_toggle") {
        let mut face = k.clone();
        face.image = if k.action == "display_toggle" {
            if value == "one" { "screen-one" } else { "screen-many" }
        } else if k.action == "cursor_center" {
            "cursor-center"
        } else {
            "tv-lock"
        }
        .into();
        face.action.clear();
        face.icon_color = match value {
            "locked" => Some([255, 35, 46]),
            "free" => Some([36, 255, 113]),
            _ => k.icon_color,
        };
        return display_on(book, &face, "", continuous, base);
    }
    if audio_picker::handles(&k.action) {
        let mut face = k.clone();
        face.action.clear();
        let id = match k.action.as_str() {
            "output_prev" => "wave-left",
            "output_next" => "wave-right",
            _ => value.strip_prefix('!').unwrap_or(value),
        };
        face.image = if id.is_empty() { "tabler:volume" } else { id }.into();
        if value.starts_with('!') {
            face.icon_color = Some([179, 70, 255]);
        }
        return display_on(book, &face, "", continuous, base);
    }
    if matches!(k.action.as_str(), "toggle" | "mute") {
        let mute = k.action == "mute";
        let mut face = k.clone();
        face.action.clear();
        if value == "B" {
            face.icon_color = k.alternate_color;
            face.image = if k.alternate.is_empty() {
                if mute {
                    "tabler:volume-off"
                } else {
                    "tabler:headphones"
                }
                .into()
            } else {
                k.alternate.clone()
            };
        } else if face.image.is_empty() {
            face.image = "tabler:volume".into();
        }
        return display_on(book, &face, "", continuous, base);
    }
    let ink = if stats::dynamic(&k.action) {
        k.widget_color.unwrap_or([255; 3])
    } else {
        [255; 3]
    };
    let caption = |img: &mut RgbImage, label: &str, top, bottom, size| {
        caption(img, label, top, bottom, size, ink)
    };
    let source = if glyphs::custom(&k.image)
        || k.image.starts_with("tabler:")
        || k.image.starts_with("clear:")
        || book
            .images
            .get(&k.image)
            .is_some_and(|v| v.len() == 85 * 85 * 4)
    {
        &k.underlay
    } else {
        &k.image
    };
    let bg = book
        .images
        .get(source)
        .and_then(|b| RgbImage::from_raw(85, 85, b.clone()));
    let bg = bg.or_else(|| {
        let color = u32::from_str_radix(source.strip_prefix("color")?, 16)
            .ok()?
            .to_be_bytes();
        Some(RgbImage::from_pixel(
            85,
            85,
            image::Rgb([color[1], color[2], color[3]]),
        ))
    });
    let has = bg.is_some()
        && source == &k.image
        && !k.image.starts_with("wall-")
        && !k.image.starts_with("color");
    let overlay = base.is_some();
    let bg = bg.or(base);
    let mut img = bg.unwrap_or_else(|| {
        RgbImage::from_pixel(
            85,
            85,
            image::Rgb(
                if k.action.is_empty() && k.title.is_empty()
                    || k.image.starts_with("clear:")
                    || stats::dynamic(&k.action)
                {
                    [0, 0, 0]
                } else {
                    [20, 53, 71]
                },
            ),
        )
    });
    if let Some(row) = k
        .image
        .strip_prefix("clock-")
        .and_then(|n| n.parse::<u32>().ok())
        .filter(|n| *n < 3)
    {
        if !overlay && !continuous {
            // Match the black gutters in BAT-only mode.
            img.as_mut().fill(0);
        } else if !overlay {
            // Render a single vertical gradient in the strip's shared coordinates.
            for (x, y, px) in img.enumerate_pixels_mut() {
                let v = (85 * row + y) as u8;
                *px = image::Rgb(if x < 3 || x > 81 {
                    [220 - v / 2, 68 + v / 2, 230]
                } else {
                    [34 - v / 10, 14 + v / 12, 55 + v / 8]
                });
            }
        }
        let text = if value.is_empty() {
            ["HH", "MM", "ДД.ММ"][row as usize]
        } else {
            value
        };
        if row == 2 {
            caption(&mut img, text, 0, 85, 24)
        } else {
            caption(&mut img, text, 0, 85, 56)
        }
        return img;
    }
    let has = neon::paint(book, &k.image, &mut img, k.icon_color)
        || icons::paint(&k.image, &mut img, k.icon_color)
        || has;
    let text = if k.action == "soundpadplay" && k.options.show_name && k.title.is_empty() {
        if k.options.sound_title.is_empty() {
            k.value.clone()
        } else {
            k.options.sound_title.clone()
        }
    } else if has {
        k.title.clone()
    } else {
        k.text()
    };
    let styled = k.options.gauge.is_some() && monitor::supports(&k.action);
    if !styled
        && k.image.starts_with("vendor")
        && !value.is_empty()
        && k.title.is_empty()
        && matches!(k.action.as_str(), "cpu" | "memory" | "Cpu_Clock")
    {
        if k.action == "Cpu_Clock" {
            let mhz = value
                .parse::<f64>()
                .map(|x| format!("{:.0}", x * 1000.))
                .unwrap_or_else(|_| value.to_owned());
            caption(&mut img, &mhz, 14, 43, 18);
            caption(&mut img, "MHz", 42, 68, 17);
        } else {
            caption(&mut img, value, 19, 53, 19);
        }
    } else if !value.is_empty() {
        let tag = if k.title.is_empty() {
            match k.action.as_str() {
                "Cpu_Clock" => "ГГц",
                "temperature" => "CPU °C",
                "Cpu_Package_Power" => "CPU",
                "PhysicalDisk" => "Занято",
                "Gpu_Temperature" => "GPU °C",
                "Gpu_Core_Clock" => "GPU МГц",
                "Gpu_Memory_Clock" => "VRAM МГц",
                "Gpu_Memory_Utility" => "VRAM",
                "NetWork" => "МБ/с",
                "free_ram" => "ГиБ своб.",
                "uptime" => "ПК · ч:м",
                "rx" => "↓ МБ/с",
                "tx" => "↑ МБ/с",
                _ => k.label(),
            }
        } else {
            &k.title
        };
        if has {
            for p in img.pixels_mut() {
                for c in &mut p.0 {
                    *c /= 3
                }
            }
        }
        if styled {
            monitor::paint(&mut img, k, value);
        }
        caption(&mut img, tag, 4, 34, 16);
        caption(&mut img, value, 33, 78, 23)
    } else if has && !text.is_empty() {
        if !overlay && k.underlay.is_empty() && !k.image.starts_with("clear:") {
            for p in img.pixels_mut().skip(85 * 63) {
                for c in &mut p.0 {
                    *c /= 3
                }
            }
        }
        caption(&mut img, &text, 63, 85, 14)
    } else {
        caption(
            &mut img,
            &text,
            0,
            85,
            if text.chars().count() > 6 { 13 } else { 20 },
        )
    }
    img
}
#[cfg(test)]
pub fn strip(book: &Book, pos: Pos, values: &[String; 18]) -> Vec<RgbImage> {
    strip_frame(book, pos, values, 0)
}
pub fn strip_edges(book: &Book, pos: Pos) -> &'static [u16] {
    if book.movie(pos).is_some_and(|m| m.animated()) {
        &hid::GIF_EDGES
    } else {
        &hid::STRIP_EDGES
    }
}
pub fn strip_frame(book: &Book, pos: Pos, values: &[String; 18], frame: usize) -> Vec<RgbImage> {
    let full = if book.movie(pos).is_some()
        || !book
            .backgrounds
            .get(&book.profiles[pos.0].pages[pos.1])
            .is_some_and(|b| !b.strip.is_empty())
    {
        media::canvas(book, pos, values, frame)
    } else {
        let mut img = RgbImage::new(85, 255);
        for i in [5, 11, 17] {
            let tile = display(book, &book.visual(pos, i), &values[i], true);
            imageops::replace(&mut img, &tile, 0, (i / 6 * 85) as i64);
        }
        imageops::resize(&img, 85, 406, imageops::FilterType::Triangle)
    };
    // Resize once across all seams. After rotation each row becomes native X.
    strip_edges(book, pos)
        .windows(2)
        .map(|pair| {
            let y = u32::from(pair[0]);
            imageops::rotate270(&*imageops::crop_imm(
                &full,
                0,
                y,
                85,
                u32::from(pair[1]) - y,
            ))
        })
        .collect()
}
#[test]
fn stock_strip_covers_all_406_pixels_in_row_order() {
    let mut book = blank();
    let page = book.profiles[0].pages[0].clone();
    book.backgrounds.entry(page).or_default().strip = "picture".into();
    for (row, gray) in [20, 100, 220].into_iter().enumerate() {
        book.images
            .insert(format!("picture-{row}"), vec![gray; 85 * 85 * 3]);
    }
    let data = strip(&book, (0, 0), &Default::default());
    assert_eq!(data.len(), 4);
    let mut img = RgbImage::new(406, 85);
    let mut x = 0;
    for (i, piece) in data.iter().enumerate() {
        assert_eq!(
            piece.dimensions(),
            (u32::from(hid::STRIP_EDGES[i + 1] - hid::STRIP_EDGES[i]), 85)
        );
        imageops::replace(&mut img, piece, x, 0);
        x += i64::from(piece.width());
    }
    assert_eq!(x, 406);
    for (x, gray) in [(0, 20), (148, 100), (405, 220)] {
        assert!(img.get_pixel(x, 42)[0].abs_diff(gray) < 3);
    }
}
pub fn encode(img: &RgbImage) -> Vec<u8> {
    jpeg(&imageops::rotate270(img))
}
pub fn jpeg(img: &RgbImage) -> Vec<u8> {
    let mut bytes = vec![];
    JpegEncoder::new_with_quality(&mut bytes, 90)
        .encode_image(img)
        .expect("85px RGB to Vec");
    bytes
}

// Keep JPEG block boundaries fixed across frames, including the last partial block.
pub fn damage(old: &RgbImage, new: &RgbImage) -> Option<(u32, u32, u32, u32)> {
    let (w, h) = new.dimensions();
    if old.dimensions() != new.dimensions() {
        return Some((0, 0, w, h));
    }
    if old == new {
        return None;
    }
    let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
    for (i, (a, b)) in old
        .as_raw()
        .chunks_exact(3)
        .zip(new.as_raw().chunks_exact(3))
        .enumerate()
    {
        if a == b {
            continue;
        }
        let (x, y) = (i as u32 % w, i as u32 / w);
        left = left.min(x);
        top = top.min(y);
        right = right.max(x);
        bottom = bottom.max(y);
    }
    // Avoid sending a sliver at the non-aligned edge of a tile.
    left = (left & !7).min(w.saturating_sub(16) & !7);
    top = (top & !7).min(h.saturating_sub(16) & !7);
    Some((
        left,
        top,
        ((right | 7) + 1).max(left + 16).min(w) - left,
        ((bottom | 7) + 1).max(top + 16).min(h) - top,
    ))
}
#[test]
fn changes_stay_inside_tile() {
    let a = RgbImage::new(85, 85);
    assert_eq!(damage(&a, &a), None);
    let mut b = a.clone();
    b.put_pixel(84, 29, image::Rgb([1, 2, 3]));
    assert_eq!(damage(&a, &b), Some((64, 24, 21, 16)));
    b.put_pixel(7, 0, image::Rgb([3, 1, 2]));
    assert_eq!(damage(&a, &b), Some((0, 0, 85, 32)));
}

#[test]
fn gif_strip_aligned_and_bounded() {
    let edges = hid::GIF_EDGES;
    assert_eq!(edges[0], 0);
    assert_eq!(edges.last(), Some(&406));
    for w in edges.windows(2) {
        assert_eq!(w[0] % 8, 0);
        assert!((16..=102).contains(&(w[1] - w[0])));
    }
}
