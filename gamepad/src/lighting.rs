//! Ultimate 2 Wireless config reports. Layout: https://github.com/MiguelSanzBr/8bitdo-ultimate2-linux/blob/main/docs/PROTOCOL.md
mod port;
use serde::{Deserialize, Serialize};
use std::{thread, time::Duration};

const SIZE: usize = 1592;
const ON: u32 = 0x20200911;
type Packet = [u8; 64];
type Record = [u8; SIZE];
pub type Rgb = [u8; 3];
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub struct Preset {
    pub dynamic: [Rgb; 2],
    pub fire: [Rgb; 2],
    pub speed: u8,
    pub pixels: [Rgb; 24],
}
impl Default for Preset {
    fn default() -> Self {
        Self {
            dynamic: [[70, 179, 255], [0, 0, 0]],
            fire: [[255, 144, 54], [120, 32, 0]],
            speed: 7,
            pixels: [[64, 190, 255]; 24],
        }
    }
}
#[derive(Clone)]
pub struct Snapshot {
    raw: Record,
    pub theme: u8,
}
fn word(bytes: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([bytes[i], bytes[i + 1]])
}
fn flag(bytes: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap())
}
fn blocks(slot: usize) -> [(usize, usize); 3] {
    [
        (1208 + 12 * slot, 12),
        (1244 + 16 * slot, 16),
        (1292 + 100 * slot, 100),
    ]
}
impl Snapshot {
    pub fn active(&self) -> usize {
        word(&self.raw, 18) as usize
    }
    pub fn enabled(&self, s: usize) -> bool {
        s < 3 && flag(&self.raw, 4 * s) == ON
    }
    pub fn name(&self, s: usize) -> String {
        if !self.enabled(s) {
            return "Не активирован".into();
        }
        let chars: Vec<_> = self.raw[20 + s * 32..52 + s * 32]
            .chunks_exact(2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
            .take_while(|&c| c != 0)
            .collect();
        String::from_utf16_lossy(&chars)
    }
    pub fn preset(&self, s: usize) -> Preset {
        let mut p = Preset::default();
        let [(d, _), (f, _), (c, _)] = blocks(s);
        let rgb = |i: usize| [self.raw[i + 2], self.raw[i + 1], self.raw[i]];
        if flag(&self.raw, d) == ON {
            p.dynamic = [rgb(d + 4), rgb(d + 8)]
        }
        if flag(&self.raw, f) == ON {
            p.fire = [rgb(f + 4), rgb(f + 8)];
            p.speed = self.raw[f + 12].clamp(1, 15)
        }
        if flag(&self.raw, c) == ON {
            p.pixels = std::array::from_fn(|i| rgb(c + 4 + 4 * i))
        }
        p
    }
}
fn crc(data: &[u8]) -> u16 {
    let mut v = 0xffffu16;
    for &b in data {
        v ^= b as u16;
        for _ in 0..8 {
            v = (v >> 1) ^ if v & 1 != 0 { 0xa001 } else { 0 }
        }
    }
    v
}
fn frame(cmd: u16, sub: u16, offset: usize, n: usize, data: &[u8]) -> Packet {
    let mut b = [0; 64];
    b[..2].copy_from_slice(&[0x81, 4]);
    b[2..4].copy_from_slice(&cmd.to_le_bytes());
    b[4..6].copy_from_slice(&sub.to_le_bytes());
    if n > 0 {
        b[6] = n as u8;
        b[10..14].copy_from_slice(&(SIZE as u32).to_le_bytes());
        b[14..18].copy_from_slice(&(offset as u32).to_le_bytes());
        b[18..18 + data.len()].copy_from_slice(data);
        let sum = crc(&b[18..18 + n]);
        b[8..10].copy_from_slice(&sum.to_le_bytes());
    }
    b
}
trait Link {
    fn exchange(&mut self, b: Packet) -> Result<Packet, String>;
}
fn theme(dev: &mut impl Link) -> Result<u8, String> {
    let r = dev.exchange(frame(0x41, 0, 0, 0, &[]))?;
    if word(&r, 6) != 1 || !(2..=5).contains(&r[18]) {
        return Err("Неизвестный режим подсветки".into());
    }
    Ok(r[18])
}
fn read(dev: &mut impl Link) -> Result<Snapshot, String> {
    let mut raw = [0; SIZE];
    for (i, b) in raw.chunks_mut(45).enumerate() {
        let req = frame(2, 0, i * 45, b.len(), &[]);
        let r = dev.exchange(req)?;
        if r[14..18] != req[14..18] || word(&r, 6) as usize != b.len() {
            return Err("Неполный ответ профиля".into());
        }
        b.copy_from_slice(&r[18..18 + b.len()]);
    }
    if word(&raw, 16) != 3
        || word(&raw, 18) > 3
        || (0..3).any(|s| !matches!(flag(&raw, s * 4), ON | 0 | 0xffffffff | 0x20190000))
    {
        return Err("Неизвестный формат профилей XInput".into());
    }
    Ok(Snapshot {
        raw,
        theme: theme(dev)?,
    })
}

fn plan(
    before: &Snapshot,
    slot: usize,
    p: &Preset,
) -> Result<(Record, Vec<std::ops::Range<usize>>), String> {
    if !before.enabled(slot) {
        return Err("Сначала создай и включи профиль в Ultimate Software V2".into());
    }
    if !(1..=15).contains(&p.speed) {
        return Err("Скорость должна быть от 1 до 15".into());
    }
    let mut next = before.raw;
    let mut spans = vec![];
    for (k, (o, len)) in blocks(slot).into_iter().enumerate() {
        let colors: &[Rgb] = match k {
            0 => &p.dynamic,
            1 => &p.fire,
            _ => &p.pixels,
        };
        let block = &mut next[o..o + len];
        block[..4].copy_from_slice(&ON.to_le_bytes());
        for (i, &[r, g, b]) in colors.iter().enumerate() {
            block[4 + i * 4..8 + i * 4].copy_from_slice(&[b, g, r, 0])
        }
        if k == 1 {
            block[12] = p.speed
        }
        if block != &before.raw[o..o + len] {
            spans.push(o..o + len)
        }
    }
    Ok((next, spans))
}

fn save(dev: &mut impl Link, old: &Snapshot, slot: usize, p: &Preset) -> Result<Snapshot, String> {
    let fresh = read(dev)?;
    if fresh.raw != old.raw {
        return Err("Профиль изменился. Нажми «Прочитать» и проверь слот.".into());
    }
    let (next, spans) = plan(&fresh, slot, p)?;
    if spans.is_empty() {
        return Ok(fresh);
    }
    // Only issue partial writes within the selected LED blocks. Never write the
    // profile header, checksums, active slot, mappings or macro storage.
    let result = (|| -> Result<(), String> {
        dev.exchange(frame(7, 0, 0, 0, &[]))?;
        for range in spans {
            for (i, chunk) in next[range.clone()].chunks(45).enumerate() {
                let req = frame(1, 0, range.start + i * 45, chunk.len(), chunk);
                let r = dev.exchange(req)?;
                // This model acknowledges the accepted length. Only one request
                // is outstanding and the full record is checked after commit.
                if word(&r, 6) as usize != chunk.len() {
                    return Err("Запись RGB не подтверждена".into());
                }
            }
        }
        thread::sleep(Duration::from_millis(100));
        dev.exchange(frame(6, 0x123, 0, 0, &[]))?;
        Ok(())
    })();
    let resume = dev.exchange(frame(7, 1, 0, 0, &[]));
    if resume.is_err() {
        return Err(
            "Не удалось возобновить ввод. Переподключи геймпад и проверь настройки.".into(),
        );
    }
    result?;
    let after = read(dev)?;
    if after.raw != next || after.theme != fresh.theme {
        return Err("Проверка после записи не прошла. Прочитай профиль заново.".into());
    }
    Ok(after)
}
pub enum Request {
    Read,
    Save(Box<Snapshot>, usize, Preset),
    Theme(u8),
}
pub fn run(job: Request) -> Result<Snapshot, String> {
    let mut dev = port::Port::open()?;
    match job {
        Request::Read => read(&mut dev),
        Request::Save(old, slot, p) => save(&mut dev, &old, slot, &p),
        Request::Theme(t @ 2..=5) => {
            let mut snap = read(&mut dev)?;
            if snap.theme != t {
                dev.exchange(frame(0x40, t as u16, 0, 0, &[]))?;
                snap.theme = theme(&mut dev)?;
                if snap.theme != t {
                    return Err("Геймпад не подтвердил эффект".into());
                }
            }
            Ok(snap)
        }
        _ => Err("Неизвестный эффект".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Mock {
        raw: Record,
        writes: Vec<(usize, usize)>,
        paused: bool,
        commits: u8,
        fail: bool,
        corrupt: bool,
    }
    impl Mock {
        fn new() -> Self {
            let mut raw = [0xa5; SIZE];
            for i in 0..3 {
                raw[4 * i..4 * i + 4].copy_from_slice(&ON.to_le_bytes());
            }
            raw[16..20].copy_from_slice(&[3, 0, 3, 0]);
            Self {
                raw,
                writes: vec![],
                paused: false,
                commits: 0,
                fail: false,
                corrupt: false,
            }
        }
    }
    impl Link for Mock {
        fn exchange(&mut self, p: Packet) -> Result<Packet, String> {
            let mut r = p;
            let off = word(&p, 14) as usize;
            let n = word(&p, 6) as usize;
            assert!(n <= 45);
            match word(&p, 2) {
                2 => r[18..18 + n].copy_from_slice(&self.raw[off..off + n]),
                0x41 => {
                    r[6] = 1;
                    r[18] = 2;
                }
                7 => self.paused = p[4] == 0,
                1 => {
                    assert!(self.paused);
                    assert_eq!(word(&p, 10), 1592);
                    assert_eq!(word(&p, 8), crc(&p[18..18 + n]));
                    if self.fail {
                        return Err("offline".into());
                    }
                    self.raw[off..off + n].copy_from_slice(&p[18..18 + n]);
                    self.writes.push((off, n));
                }
                6 => {
                    assert!(self.paused);
                    assert_eq!(word(&p, 4), 0x123);
                    self.commits += 1;
                    if self.corrupt {
                        self.raw[224] ^= 1;
                    }
                }
                _ => panic!("unexpected command"),
            }
            Ok(r)
        }
    }
    #[test]
    fn only_selected_led_blocks_are_sent() {
        assert_eq!(crc(b"123456789"), 0x4b37);
        for s in 0..3 {
            let mut dev = Mock::new();
            let orig = read(&mut dev).unwrap();
            let mut p = Preset::default();
            p.pixels[23] = [11, 22, 33];
            let saved = save(&mut dev, &orig, s, &p).unwrap();
            let a = 1208 + 12 * s;
            let b = 1244 + 16 * s;
            let c = 1292 + 100 * s;
            assert_eq!(
                dev.writes,
                [(a, 12), (b, 16), (c, 45), (c + 45, 45), (c + 90, 10)]
            );
            assert_eq!(&dev.raw[c + 96..c + 100], &[33, 22, 11, 0]);
            assert_eq!(&dev.raw[b + 13..b + 16], &[0xa5; 3]);
            assert_eq!(saved.preset(s), p);
            assert!(!dev.paused);
            dev.writes.clear();
            save(&mut dev, &saved, s, &p).unwrap();
            assert!(dev.writes.is_empty());
            assert_eq!(dev.commits, 1);
            p.speed = 12;
            save(&mut dev, &saved, s, &p).unwrap();
            assert_eq!(dev.writes, [(b, 16)]);
        }
    }
    #[test]
    fn rejects_uninitialized_and_stale_profiles() {
        let mut dev = Mock::new();
        dev.raw[4..8].fill(0xff);
        let orig = read(&mut dev).unwrap();
        assert!(save(&mut dev, &orig, 1, &Preset::default()).is_err());
        dev.raw[224] ^= 1;
        assert!(save(&mut dev, &orig, 0, &Preset::default()).is_err());
        assert!(dev.writes.is_empty() && !dev.paused && dev.commits == 0);
    }
    #[test]
    fn restores_input_on_error_and_checks_unrelated_settings() {
        let mut dev = Mock::new();
        let orig = read(&mut dev).unwrap();
        dev.fail = true;
        assert!(save(&mut dev, &orig, 0, &Preset::default()).is_err());
        assert!(!dev.paused && dev.commits == 0);
        dev.fail = false;
        dev.corrupt = true;
        assert!(save(&mut dev, &orig, 0, &Preset::default()).is_err());
        assert!(!dev.paused && dev.commits == 1);
    }
    #[test]
    #[ignore = "read only: requires connected Ultimate 2 Wireless in XInput"]
    fn live_rgb_read() {
        let snap = run(Request::Read).unwrap();
        println!(
            "theme {}, slot {}, enabled {:?}",
            snap.theme,
            snap.active(),
            [0, 1, 2].map(|s| snap.enabled(s))
        );
        for s in 0..3 {
            if snap.enabled(s) {
                let p = snap.preset(s);
                assert!(plan(&snap, s, &p).unwrap().1.is_empty());
            }
        }
    }
}
