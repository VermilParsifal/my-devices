//! OSD1 v1.0.0 only. Cache composited tiles and patch changed RGB565 regions.
//! All writes are volatile. No persistence across USB connections.
use super::render;
use image::{RgbImage, imageops};
use std::collections::VecDeque;

const PITCH: u32 = 480 * 2;
const BANKS: [(u32, u32); 2] = [(0x100000, 0x400000), (0x740000, 0xad8000)];
const SIDE: usize = 15;
// Canvas 0 ends at 0xC8280. Boot and idle game keep their reserved
// ranges even while the host is loading the first batch.
const PACKED_BANKS: [(u32, u32); 3] = [
    (0x0d0000, 0x400000),
    (0x530000, 0x600000),
    (0x730000, 0x1000000),
];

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
    dense: bool,
    owners: [Vec<usize>; SIDE],
    next: usize,
    lookup: Vec<[Option<usize>; SIDE]>,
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
        if key_frames > 1 && key_frames * SIDE > cache.keys.len() {
            cache = Self::packed(side_frames, key_frames);
        }
        cache
            .entries
            .resize_with(cache.side.len() + cache.keys.len(), Entry::default);
        cache
    }
    // RGB565, one client, no TRANSITION. Never borrow the visible canvas,
    // boot/game ranges, or memory beyond 16 MiB. Two bands of four keys
    // leave room for a ninth split across the two 68-column margins.
    fn packed(side_frames: usize, key_frames: usize) -> Self {
        let mut c = Self {
            dense: true,
            next: SIDE,
            lookup: vec![[None; SIDE]; key_frames],
            ..Self::default()
        };
        let mut bands = vec![];
        for (mut addr, end) in PACKED_BANKS {
            if addr == 0x730000 && side_frames > 0 {
                c.side.push(Slot { addr, x: 0 });
                addr += 85 * PITCH;
            }
            while addr + 103 * PITCH <= end {
                bands.push(addr);
                addr += 103 * PITCH;
            }
        }
        for group in bands.chunks(2) {
            for &addr in group {
                for x in [0, 103, 206, 309] {
                    c.keys.push(Slot { addr, x });
                }
            }
            if group.len() == 2 && group[1] == group[0] + 103 * PITCH {
                c.keys.push(Slot {
                    addr: group[0],
                    x: 412,
                });
            }
        }
        for (i, list) in c.owners.iter_mut().enumerate() {
            list.push(i);
            list.reserve(key_frames.min(48));
        }
        c
    }
    // A slot belongs to just one key, so another key cannot overwrite a
    // queued COPY. Compare actual RGB565-equivalent pixels, not hashes.
    fn key_slot(&mut self, tile: usize, frame: usize, img: &RgbImage) -> usize {
        let owned = &mut self.owners[tile];
        let entries = &self.entries[self.side.len()..];
        // Several GIF indices can share a tile. Keep that mapping even
        // when a dynamic overlay changes, and verify every hit exactly.
        let home = self.lookup[frame][tile];
        if let Some(i) = home {
            if entries[i].pixels == *img {
                return i;
            }
        }
        let i = if let Some(&i) = owned.iter().find(|&&i| entries[i].pixels == *img) {
            i
        } else if let Some(i) = home {
            return i;
        } else if entries[tile].pixels.is_empty() || self.next == self.keys.len() {
            // Reserve a rolling slot per button when memory is exhausted.
            tile
        } else {
            let i = self.next;
            self.next += 1;
            owned.push(i);
            i
        };
        self.lookup[frame][tile] = Some(i);
        i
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
    fn tile(&mut self, tile: usize, frame: usize, mut img: RgbImage) {
        if self.dense {
            for rgb in img.as_mut().chunks_exact_mut(3) {
                rgb[0] &= 248;
                rgb[1] &= 252;
                rgb[2] &= 248;
            }
        }
        let (x, y) = if tile == SIDE {
            (35, 10)
        } else {
            (38 + 149 * (tile / 5) as u16, 730 - 148 * (tile % 5) as u16)
        };
        let (w, h) = img.dimensions();
        let slot = if tile == SIDE {
            let frame = if self.dense { 0 } else { frame };
            self.side.get(frame).map(|s| (*s, frame))
        } else {
            let k = if self.dense {
                self.key_slot(tile, frame, &img)
            } else {
                frame * 15 + tile
            };
            self.keys.get(k).map(|s| (*s, self.side.len() + k))
        };
        let Some((slot, index)) = slot else {
            // Use the transition-free staging frame for overflow.
            let slot = Slot {
                addr: 0xb00000 + PITCH * u32::from(y),
                x,
            };
            Self::queue_upload(&mut self.uploads, slot, &img, (0, 0, w, h));
            Self::queue_copy(&mut self.copies, slot, x, y, w, h);
            return;
        };
        let prev = &self.entries[index].pixels;
        if self.dense && tile != SIDE && slot.x == 412 {
            for (offset, width) in [(0, 52), (52, 51)] {
                let part = Slot {
                    addr: slot.addr + if offset == 0 { 0 } else { 103 * PITCH },
                    x: slot.x,
                };
                if prev != &img {
                    let crop = |a: &RgbImage| imageops::crop_imm(a, offset, 0, width, h).to_image();
                    let old = if prev.is_empty() {
                        RgbImage::default()
                    } else {
                        crop(prev)
                    };
                    let new = crop(&img);
                    if let Some(rect) = render::damage(&old, &new) {
                        Self::queue_upload(&mut self.uploads, part, &new, rect);
                    }
                }
                Self::queue_copy(&mut self.copies, part, x + offset as u16, y, width, h);
            }
            if prev != &img {
                self.entries[index] = Entry { pixels: img };
            }
            return;
        }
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
                Self::queue_upload(&mut self.uploads, slot, &img, patch);
            }
            self.entries[index] = Entry { pixels: img };
        }
        Self::queue_copy(&mut self.copies, slot, x, y, w, h);
    }
    fn queue_upload(
        uploads: &mut VecDeque<Vec<u8>>,
        slot: Slot,
        img: &RgbImage,
        (x, y, w, h): (u32, u32, u32, u32),
    ) {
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
            uploads.push_back(out);
        }
    }
    fn queue_copy(copies: &mut Vec<u8>, slot: Slot, x: u16, y: u16, w: u32, h: u32) {
        if copies.is_empty() {
            copies.push(12);
        } // VSYNC once per presentation
        copies.push(7);
        copies.extend(slot.addr.to_le_bytes());
        u16s(copies, &[slot.x, 0, 0, 0, x, y, w as u16, h as u16]);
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
        let mut c = Cache::new(240, 0);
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
            assert_eq!(batch.0.len(), 1 + 16 * 21);
            assert!(!c.pending());
        }
        c.key(16, 0, &img);
        assert!(c.take().unwrap().1);
    }
    #[test]
    fn packed_regions_do_not_alias() {
        for side in [0, 44] {
            let c = Cache::new(side, 44);
            let mut ranges = Vec::new();
            for slot in c.keys.iter().chain(&c.side) {
                let (width, height) = match slot.x {
                    412 => (52, 206),
                    _ if slot.addr == 0x730000 && side != 0 => (406, 85),
                    _ => (103, 103),
                };
                assert!(slot.x + width <= 480);
                for row in 0..height {
                    let start = slot.addr + PITCH * row + 2 * u32::from(slot.x);
                    let end = start + 2 * u32::from(width);
                    assert!(
                        [
                            (0x0d0000, 0x400000),
                            (0x530000, 0x600000),
                            (0x730000, 0x1000000)
                        ]
                        .iter()
                        .any(|&(a, b)| start >= a && end <= b)
                    );
                    ranges.push((start, end));
                }
            }
            ranges.sort_unstable();
            assert!(ranges.windows(2).all(|p| p[0].1 <= p[1].0));
        }
    }
    #[test]
    fn repeated_rgb565_and_split_patch() {
        let mut c = Cache::new(44, 44);
        let mut img = RgbImage::new(103, 103);
        c.tile(8, 0, img.clone());
        while c.take().is_some() {}
        img.put_pixel(52, 102, image::Rgb([7, 3, 7]));
        c.tile(8, 1, img.clone());
        assert!(c.take().unwrap().1);
        assert_eq!(c.owners[8].len(), 1);
        img.put_pixel(52, 102, image::Rgb([255, 0, 0]));
        c.tile(8, 0, img);
        let (patch, present) = c.take().unwrap();
        assert!(!present && patch.len() < 1021);
        assert_eq!(
            u32::from_le_bytes(patch[1..5].try_into().unwrap()),
            c.keys[8].addr + 103 * PITCH
        );
        // Damage at the bottom edge can span two upload chunks.
        let (copies, present) = c.take().unwrap();
        let (copies, present) = if present {
            (copies, present)
        } else {
            assert!(copies.len() < 1021);
            c.take().unwrap()
        };
        assert!(present && copies.len() == 43);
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
