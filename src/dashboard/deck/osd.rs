//! OSD1 v1, Open-Stream-Deck/Firmware-AjazzAKP153R d8bd108.
//! Only volatile display, luminance and key reports. No update commands.
use image::{RgbImage, imageops};
use std::io::{self, Write};

pub fn version(r: &[u8; 32]) -> io::Result<String> {
    if &r[..6] != b"\x03OSD1\x01" || r[9..15] != [224, 1, 86, 3, 16, 15] {
        return Err(io::Error::other("Несовместимый дисплей OSD1"));
    }
    Ok(format!("OSD1 · {}.{}.{}", r[6], r[7], r[8]))
}

pub fn send(w: &mut impl Write, data: &[u8]) -> io::Result<()> {
    for (i, chunk) in data.chunks(1021).enumerate() {
        let mut packet = [0; 1024];
        packet[0] = 2;
        let len = chunk.len() as u16 | if i == 0 { 0x8000 } else { 0 };
        packet[1..3].copy_from_slice(&len.to_le_bytes());
        packet[3..3 + chunk.len()].copy_from_slice(chunk);
        if w.write(&packet)? != packet.len() {
            return Err(io::ErrorKind::WriteZero.into());
        }
    }
    Ok(())
}

pub fn blit(i: usize, img: &RgbImage, joined: bool) -> Vec<u8> {
    // Native orientation is 90 degrees counterclockwise (layout.json).
    let row = i as u16 / 6;
    let col = i as u16 % 6;
    let (x, y, w, h) = if col != 5 {
        (38 + 149 * row, 730 - 148 * col, 103, 103)
    } else if joined {
        (
            35 + 406 * row / 3,
            10,
            406 * (row + 1) / 3 - 406 * row / 3,
            85,
        )
    } else {
        (38 + 149 * row, 10, 103, 85)
    };
    let mut buf = vec![2];
    for n in [x, y, w, h] {
        buf.extend(n.to_le_bytes());
    }
    let scaled = imageops::resize(img, h.into(), w.into(), imageops::FilterType::Triangle);
    for pixel in imageops::rotate270(&scaled).pixels() {
        let [r, g, b] = pixel.0.map(u16::from);
        buf.extend(((r >> 3) << 11 | (g >> 2) << 5 | (b >> 3)).to_le_bytes());
    }
    buf
}
#[derive(Default)]
pub struct State {
    pub cache_supported: bool,
    held: u16,
    pub released: u32,
    pending: u16,
    errors: Option<u8>,
    pub deadline: Option<std::time::Instant>,
    pub fence: u32,
}
impl State {
    pub fn from_feature(feature: &[u8; 32]) -> Self {
        // Version 1.0.0 has the verified SDRAM layout and VSYNC capability.
        Self {
            cache_supported: feature[6..9] == [1, 0, 0]
                && feature[15] == 16
                && feature[17] & 4 != 0,
            ..Default::default()
        }
    }

    pub fn append_fence(&mut self, data: &mut Vec<u8>) {
        self.fence = self.fence.wrapping_add(1);
        self.deadline
            .get_or_insert_with(|| std::time::Instant::now() + std::time::Duration::from_secs(3));
        data.push(9);
        data.extend(self.fence.to_le_bytes());
    }
    pub fn take(&mut self) -> Option<usize> {
        let k = self.pending.trailing_zeros() as usize;
        if k >= 15 {
            return None;
        }
        self.pending &= self.pending - 1;
        Some(k + k / 5)
    }
    pub fn process(&mut self, r: &[u8]) -> io::Result<Option<usize>> {
        if r.len() != 19 || r[0] != 1 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if self.fence == u32::from_le_bytes(r[4..8].try_into().unwrap()) {
            self.deadline = None;
        }
        if self.errors.replace(r[8]).is_some_and(|v| v != r[8]) {
            return Err(io::Error::other("Ошибка потока OSD1"));
        }
        let keys = u16::from_le_bytes([r[1], r[2]]) & 0x7fff;
        for i in 0..15 {
            if (self.held & !keys) & (1 << i) != 0 {
                self.released |= 1 << (i + i / 5);
            }
        }
        self.pending |= keys & !self.held;
        self.held = keys;
        Ok(self.take())
    }
}
