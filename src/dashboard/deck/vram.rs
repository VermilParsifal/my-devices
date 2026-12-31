//! OSD1 v1.0.0 only. Cache complete composited frames on first use.
//! All writes are volatile. No persistence across USB connections.
use super::render;
use image::{RgbImage, imageops};
use std::collections::VecDeque;

const PITCH: u32 = 480 * 2;
const BANKS: [(u32, u32); 2] = [(0x100000, 0x400000), (0x740000, 0xad8000)];
const SIDE: usize = 15;

const CHUNK_ROWS: u32 = 16;
#[derive(Clone, Copy)]
struct Slot {
    addr: u32,
    x: u16,
}
#[derive(Default)]
struct Entry {
    pixels: RgbImage,
}

#[derive(Default)]
pub(super) struct Cache {
    side: Vec<Slot>,
    keys: Vec<Slot>,
    entries: Vec<Entry>,
    uploads: VecDeque<Vec<u8>>,
    copies: Vec<u8>,
}
fn u16s(out: &mut Vec<u8>, words: &[u16]) {
    for word in words {
        out.extend(word.to_le_bytes());
    }
}

impl Cache {
    // Reserve whole rows for the strip first. Four 103px keys share each
    // remaining row. A frame outside this budget is streamed, never aliased.
    pub fn new(side_frames: usize, key_frames: usize) -> Self {
        let mut cache = Self::default();
        for (mut addr, end) in BANKS {
            while cache.side.len() < side_frames && addr + 85 * PITCH <= end {
                cache.side.push(Slot { addr, x: 0 });
                addr += 85 * PITCH;
            }
            while cache.keys.len() < key_frames * 15 && addr + 103 * PITCH <= end {
                for x in [0, 103, 206, 309] {
                    if cache.keys.len() < key_frames * 15 {
                        cache.keys.push(Slot { addr, x });
                    }
                }
                addr += 103 * PITCH;
            }
        }
        cache
            .entries
            .resize_with(cache.side.len() + cache.keys.len(), Entry::default);
        cache
    }
    pub fn pending(&self) -> bool {
        !self.uploads.is_empty() || !self.copies.is_empty()
    }
    pub fn take(&mut self) -> Option<(Vec<u8>, bool)> {
        if let Some(data) = self.uploads.pop_front() {
            return Some((data, false));
        }
        if self.copies.is_empty() {
            return None;
        }
        Some((std::mem::take(&mut self.copies), true))
    }
    pub fn key(&mut self, index: usize, frame: usize, display: &RgbImage) {
        let (row, col) = (index / 6, index % 6);
        let scaled = imageops::resize(display, 103, 103, imageops::FilterType::Triangle);
        self.tile(row * 5 + col, frame, imageops::rotate270(&scaled));
    }
    pub fn strip(&mut self, frame: usize, display: &RgbImage) {
        self.tile(SIDE, frame, imageops::rotate270(display));
    }
    fn tile(&mut self, tile: usize, frame: usize, img: RgbImage) {
        let (x, y) = if tile == SIDE {
            (35, 10)
        } else {
            (38 + 149 * (tile / 5) as u16, 730 - 148 * (tile % 5) as u16)
        };
        let (w, h) = img.dimensions();
        let slot = if tile == SIDE {
            self.side.get(frame).map(|s| (*s, frame))
        } else {
            let k = frame * 15 + tile;
            self.keys.get(k).map(|s| (*s, self.side.len() + k))
        };
        let Some((slot, index)) = slot else {
            // Use the transition-free staging frame for overflow.
            let slot = Slot {
                addr: 0xb00000 + PITCH * u32::from(y),
                x,
            };
            self.upload(slot, &img, (0, 0, w, h));
            self.copy(slot, x, y, w, h);
            return;
        };
        let prev = &self.entries[index].pixels;
        if prev != &img {
            let patches = if tile == SIDE && prev.dimensions() == img.dimensions() {
                // Dynamic widgets can change independently on the same GIF frame.
                let mut patches = vec![];
                for (start, end) in [(0, 135), (135, 270), (270, 406)] {
                    let crop =
                        |a: &RgbImage| imageops::crop_imm(a, start, 0, end - start, h).to_image();
                    if let Some((dx, dy, dw, dh)) = render::damage(&crop(prev), &crop(&img)) {
                        patches.push((start + dx, dy, dw, dh));
                    }
                }
                patches
            } else {
                render::damage(prev, &img).into_iter().collect()
            };
            for patch in patches {
                self.upload(slot, &img, patch);
            }
            self.entries[index].pixels = img;
        }
        self.copy(slot, x, y, w, h);
    }
    fn upload(&mut self, slot: Slot, img: &RgbImage, (x, y, w, h): (u32, u32, u32, u32)) {
        for row in (y..y + h).step_by(CHUNK_ROWS as usize) {
            let rows = (y + h - row).min(CHUNK_ROWS);
            let mut out = Vec::with_capacity((w * rows * 2) as usize + 19);
            out.push(1);
            out.extend(slot.addr.to_le_bytes());
            out.push(2);
            u16s(
                &mut out,
                &[slot.x + x as u16, row as u16, w as u16, rows as u16],
            );
            for line in row..row + rows {
                for col in x..x + w {
                    let [r, g, b] = img.get_pixel(col, line).0.map(u16::from);
                    out.extend(((r >> 3) << 11 | (g >> 2) << 5 | (b >> 3)).to_le_bytes());
                }
            }
            out.extend([1, 0, 0, 0, 0]);
            self.uploads.push_back(out);
        }
    }
    fn copy(&mut self, slot: Slot, x: u16, y: u16, w: u32, h: u32) {
        if self.copies.is_empty() {
            self.copies.push(12);
        } // VSYNC once per presentation
        self.copies.push(7);
        self.copies.extend(slot.addr.to_le_bytes());
        u16s(
            &mut self.copies,
            &[slot.x, 0, 0, 0, x, y, w as u16, h as u16],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strip_replay_and_widget_patch() {
        let mut cache = Cache::new(44, 0);
        let mut img = RgbImage::new(85, 406);
        cache.strip(0, &img);
        for _ in 0..6 {
            let (data, present) = cache.take().unwrap();
            assert!(!present);
            assert!(data.ends_with(&[1, 0, 0, 0, 0]));
        }
        let copy = cache.take().unwrap();
        assert!(copy.1);
        assert_eq!(copy.0.len(), 22);
        assert_eq!(&copy.0[..2], &[12, 7]);
        cache.strip(0, &img);
        assert_eq!(cache.take().unwrap(), copy);
        img.put_pixel(40, 150, image::Rgb([255; 3]));
        cache.strip(0, &img);
        let (patch, present) = cache.take().unwrap();
        assert!(!present && patch.len() < 1021);
        assert_eq!(cache.take().unwrap(), copy);
        assert!(!cache.pending());
    }
    #[test]
    fn bounded_cache_and_overflow() {
        let mut c = Cache::new(240, 240);
        assert!(c.side.len() < 240);
        for pair in c.side.windows(2) {
            assert!(pair[0].addr + 85 * PITCH <= pair[1].addr);
        }
        for slot in &c.side {
            assert!(
                BANKS
                    .iter()
                    .any(|&(a, b)| slot.addr >= a && slot.addr + 85 * PITCH <= b)
            );
        }
        c.strip(239, &RgbImage::new(85, 406));
        assert_eq!(
            &c.take().unwrap().0[1..5],
            &(0xb00000 + 10 * PITCH).to_le_bytes()
        );
        let mut c = Cache::new(44, 240);
        let img = RgbImage::new(85, 85);
        for _ in 0..2 {
            for i in 0..18 {
                if i % 6 != 5 {
                    c.key(i, 0, &img);
                }
            }
            let mut batch = c.take().unwrap();
            while !batch.1 {
                batch = c.take().unwrap();
            }
            assert_eq!(batch.0.len(), 1 + 15 * 21);
            assert!(!c.pending());
        }
        c.key(16, 0, &img);
        assert!(c.take().unwrap().1);
    }
    #[test]
    fn only_known_layout_uses_cache() {
        use super::super::osd::State;
        let mut feature = [0; 32];
        feature[6] = 1;
        feature[15] = 16;
        feature[17] = 4;
        assert!(State::from_feature(&feature).cache_supported);
        for i in [6, 7, 8, 15, 17] {
            let mut other = feature;
            other[i] = 0xff;
            if i == 17 {
                other[i] = 0;
            }
            assert!(!State::from_feature(&other).cache_supported);
        }
    }
}
