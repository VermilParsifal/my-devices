//! Ultimate 2 Wireless config reports. Layout: https://github.com/MiguelSanzBr/8bitdo-ultimate2-linux/blob/main/docs/PROTOCOL.md
mod port;
mod profiles;
pub use profiles::Profile;
use serde::{Deserialize, Serialize};
use std::{thread, time::Duration};

const SIZE: usize = 1592;
const ON: u32 = 0x20200911;
type Packet = [u8; 64];
type Record = [u8; SIZE];
pub type Rgb = [u8; 3];
fn full_brightness() -> u8 {
    100
}
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub struct Preset {
    pub dynamic: [Rgb; 2],
    pub fire: [Rgb; 2],
    pub speed: u8,
    pub pixels: [Rgb; 24],
    #[serde(default = "full_brightness")]
    pub brightness: u8,
    // A legacy RGB-only preset must never reset either physical motor.
    #[serde(default)]
    pub motors: [Option<u8>; 2],
}
impl Default for Preset {
    fn default() -> Self {
        Self {
            dynamic: [[70, 179, 255], [0, 0, 0]],
            fire: [[255, 144, 54], [120, 32, 0]],
            speed: 7,
            pixels: [[64, 190, 255]; 24],
            brightness: 100,
            motors: [None; 2],
        }
    }
}
impl Preset {
    pub fn dim(&self, rgb: Rgb) -> Rgb {
        rgb.map(|v| ((u16::from(v) * u16::from(self.brightness.min(100)) + 50) / 100) as u8)
    }
    pub fn effective(&self) -> Self {
        Self {
            brightness: 100,
            dynamic: self.dynamic.map(|c| self.dim(c)),
            fire: self.fire.map(|c| self.dim(c)),
            pixels: self.pixels.map(|c| self.dim(c)),
            ..*self
        }
    }
    pub fn inherit_motors(&mut self, source: &Self) {
        for (level, original) in self.motors.iter_mut().zip(source.motors) {
            *level = level.or(original);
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
    // Bytes 18..20 follow the physical profile button even during a transfer.
    fn matches_settings(&self, other: &Record) -> bool {
        self.raw[..18] == other[..18] && self.raw[20..] == other[20..]
    }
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
        let base = 116 + s * 12;
        if flag(&self.raw, base) == ON {
            for (k, level) in p.motors.iter_mut().enumerate() {
                let v = f32::from_bits(flag(&self.raw, base + 4 + k * 4));
                if (0.0..=1.0).contains(&v) {
                    *level = Some((v * 100.).round() as u8);
                }
            }
        }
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
    // Some firmware reports an additional theme (e.g. 6). Preserve the
    // opaque value for verification without sending it as a command.
    if word(&r, 6) != 1 {
        return Err("Неполный ответ о режиме подсветки".into());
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
        return Err("Сначала создай или включи профиль в выбранном слоте".into());
    }
    if !(1..=15).contains(&p.speed) {
        return Err("Скорость должна быть от 1 до 15".into());
    }
    if p.brightness > 100 || p.motors.iter().flatten().any(|&v| v > 100) {
        return Err("Яркость и сила вибрации должны быть от 0 до 100%".into());
    }
    let p = p.effective();
    let current = before.preset(slot);
    let mut next = before.raw;
    let mut spans = vec![];
    let base = 116 + slot * 12;
    for (k, level) in p.motors.iter().enumerate() {
        if let Some(v) = level {
            // Never quantize the other motor when editing a rounded percentage.
            if *level == current.motors[k] {
                continue;
            }
            if current.motors[k].is_none() {
                return Err("Геймпад не вернул настройки вибрации этого слота".into());
            }
            let at = base + 4 + k * 4;
            next[at..at + 4].copy_from_slice(&(*v as f32 / 100.).to_le_bytes());
            spans.push(at..at + 4);
        }
    }
    for (k, (o, len)) in blocks(slot).into_iter().enumerate() {
        if match k {
            0 => p.dynamic == current.dynamic,
            1 => p.fire == current.fire && p.speed == current.speed,
            _ => p.pixels == current.pixels,
        } {
            continue;
        }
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
    if !fresh.matches_settings(&old.raw) {
        return Err("Профиль изменился. Нажми «Прочитать» и проверь слот.".into());
    }
    let (next, spans) = plan(&fresh, slot, p)?;
    apply(dev, &fresh, next, spans)
}

fn apply(
    dev: &mut impl Link,
    fresh: &Snapshot,
    next: Record,
    spans: Vec<std::ops::Range<usize>>,
) -> Result<Snapshot, String> {
    if spans.is_empty() {
        return Ok(fresh.clone());
    }
    commit(dev, |dev| {
        for range in spans {
            for (i, chunk) in next[range.clone()].chunks(45).enumerate() {
                let req = frame(1, 0, range.start + i * 45, chunk.len(), chunk);
                let r = dev.exchange(req)?;
                // This model acknowledges the accepted length. Only one request
                // is outstanding and the full record is checked after commit.
                if word(&r, 6) as usize != chunk.len() {
                    return Err("Запись настроек не подтверждена".into());
                }
            }
        }
        Ok(())
    })?;
    let after = read(dev)?;
    if !after.matches_settings(&next) || after.theme != fresh.theme {
        return Err("Проверка после записи не прошла. Прочитай профиль заново.".into());
    }
    Ok(after)
}
fn commit<D: Link>(
    dev: &mut D,
    write: impl FnOnce(&mut D) -> Result<(), String>,
) -> Result<(), String> {
    let result = (|| -> Result<(), String> {
        dev.exchange(frame(7, 0, 0, 0, &[]))?;
        write(dev)?;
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
    result
}
pub enum Request {
    Read,
    Save(Box<Snapshot>, usize, Preset),
    Create(Box<Snapshot>, usize, Profile),
    Theme(u8),
}
pub fn active_motors() -> Result<Option<(usize, [u8; 2])>, String> {
    let _receiver = crate::RECEIVER_IO.lock().unwrap_or_else(|e| e.into_inner());
    let mut dev = port::Port::open()?;
    let mut snapshot = Snapshot {
        raw: [0; SIZE],
        theme: 0,
    };
    for (off, n) in [(0, 20), (116, 36)] {
        let req = frame(2, 0, off, n, &[]);
        let r = dev.exchange(req)?;
        if word(&r, 6) as usize != n || r[14..18] != req[14..18] {
            return Err("Неполный ответ профиля".into());
        }
        snapshot.raw[off..off + n].copy_from_slice(&r[18..18 + n]);
        if !snapshot.enabled(snapshot.active()) {
            return Ok(None);
        }
    }
    let slot = snapshot.active();
    Ok(Some((
        slot,
        snapshot.preset(slot).motors.map(|v| v.unwrap_or(60)),
    )))
}
pub fn run(job: Request) -> Result<Snapshot, String> {
    let _receiver = crate::RECEIVER_IO.lock().unwrap_or_else(|e| e.into_inner());
    let mut dev = port::Port::open()?;
    match job {
        Request::Read => read(&mut dev),
        Request::Save(old, slot, p) => save(&mut dev, &old, slot, &p),
        Request::Create(old, slot, profile) => profiles::create(&mut dev, &old, slot, profile),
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
        steps: Vec<u8>,
        bad_steps: bool,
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
                steps: vec![0; 3 * 16384],
                bad_steps: false,
            }
        }
    }
    impl Link for Mock {
        fn exchange(&mut self, p: Packet) -> Result<Packet, String> {
            let mut r = p;
            let off = word(&p, 14) as usize;
            let n = word(&p, 6) as usize;
            assert!(n <= 45 || word(&p, 2) == 0x104);
            match word(&p, 2) {
                cmd @ (0x102..=0x104) => {
                    assert_eq!(p[5], 3);
                    let s = p[4] as usize;
                    assert!(s < 3);
                    let i = s * 16384 + off;
                    if cmd == 0x102 {
                        assert!(n <= 32);
                        r[18..18 + n].copy_from_slice(&self.steps[i..i + n]);
                        if self.bad_steps && s == 2 {
                            r[18] ^= 1
                        }
                    } else {
                        assert!(self.paused);
                        assert_eq!(s, 2);
                        if cmd == 0x104 {
                            assert_eq!(n, 4096);
                            assert_eq!(off % 4096, 0);
                            self.steps[i..i + 4096].fill(0xff);
                        } else {
                            assert_eq!(n, 32);
                            assert_eq!(word(&p, 8), crc(&p[18..50]));
                            self.steps[i..i + n].copy_from_slice(&p[18..18 + n]);
                        }
                    }
                }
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
    fn creates_only_empty_slot_and_checks_name_and_defaults() {
        let mut dev = Mock::new();
        dev.raw[4..8].fill(0xff);
        let old = read(&mut dev).unwrap();
        let new = |name: &str| Profile::New {
            name: name.into(),
            source: None,
        };
        for name in ["  ", "123456789012345😀", "a\0b"] {
            assert!(profiles::create(&mut dev, &old, 1, new(name)).is_err());
        }
        assert!(profiles::create(&mut dev, &old, 0, new("A")).is_err());
        dev.raw[224] ^= 1;
        assert!(profiles::create(&mut dev, &old, 1, new("A")).is_err());
        dev.raw[224] ^= 1;
        assert!(dev.writes.is_empty());
        let after = profiles::create(&mut dev, &old, 1, new("Игра 2")).unwrap();
        assert_eq!(after.name(1), "Игра 2");
        assert_eq!(after.active(), 3);
        assert_eq!(dev.writes.last(), Some(&(4, 4)));
        assert_eq!(&dev.raw[164..168], &[17, 128, 17, 128]);
        assert_eq!(flag(&dev.raw, 320), 0x2000);
        assert_eq!(after.preset(1).pixels, [[126, 50, 0]; 24]);
        let allowed = [
            4..8,
            52..84,
            128..140,
            160..168,
            184..192,
            208..216,
            316..408,
            716..932,
            1156..1164,
            1184..1196,
            1220..1232,
            1260..1276,
            1392..1492,
        ];
        for i in 0..SIZE {
            if !allowed.iter().any(|r| r.contains(&i)) {
                assert_eq!(dev.raw[i], old.raw[i]);
            }
        }
    }
    #[test]
    fn disabled_profile_only_changes_flag() {
        let mut dev = Mock::new();
        dev.raw[..4].copy_from_slice(&0x20190000u32.to_le_bytes());
        let old = read(&mut dev).unwrap();
        assert!(profiles::create(
            &mut dev,
            &old,
            0,
            Profile::New {
                name: "test".into(),
                source: None
            }
        )
        .is_err());
        let after = profiles::create(&mut dev, &old, 0, Profile::Enable).unwrap();
        assert!(after.enabled(0));
        assert_eq!(dev.writes, [(0, 4)]);
        assert_eq!(&after.raw[4..], &old.raw[4..]);
    }
    #[test]
    fn copies_profile_with_separate_macro_data_before_enabling() {
        let mut dev = Mock::new();
        dev.raw[8..12].fill(0);
        dev.raw[500..504].copy_from_slice(&ON.to_le_bytes());
        dev.raw[504] = 2;
        for i in 0..2 {
            let pos = 508 + 52 * i;
            dev.raw[pos + 34..pos + 36].copy_from_slice(&5u16.to_le_bytes());
            dev.raw[pos + 36..pos + 38].copy_from_slice(&(i as u16 * 4096).to_le_bytes());
            dev.steps[i * 4096..i * 4096 + 50].fill(77 + i as u8);
        }
        let old = read(&mut dev).unwrap();
        let copy = || Profile::New {
            name: "Копия".into(),
            source: Some(0),
        };
        dev.bad_steps = true;
        assert!(profiles::create(&mut dev, &old, 2, copy()).is_err());
        assert_eq!(dev.raw, old.raw);
        assert!(!dev.paused);
        dev.bad_steps = false;
        let after = profiles::create(&mut dev, &old, 2, copy()).unwrap();
        assert_eq!(after.name(2), "Копия");
        assert_eq!(&after.raw[932..1148], &old.raw[500..716]);
        assert_eq!(&after.raw[408..500], &old.raw[224..316]);
        assert_eq!(&dev.steps[32768..32818], &[77; 50]);
        assert_eq!(&dev.steps[36864..36914], &[78; 50]);
        assert_eq!(dev.writes.last(), Some(&(8, 4)));
    }
    #[test]
    fn only_selected_led_blocks_are_sent() {
        assert_eq!(crc(b"123456789"), 0x4b37);
        for s in 0..3 {
            let mut dev = Mock::new();
            for (offset, _) in blocks(s) {
                dev.raw[offset..offset + 4].copy_from_slice(&ON.to_le_bytes());
            }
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
    fn each_motor_writes_only_its_own_float_in_each_slot() {
        for slot in 0..3 {
            let mut dev = Mock::new();
            let base = 116 + slot * 12;
            dev.raw[base..base + 4].copy_from_slice(&ON.to_le_bytes());
            for offset in [base + 4, base + 8] {
                dev.raw[offset..offset + 4].copy_from_slice(&0.204f32.to_le_bytes());
            }
            let old = read(&mut dev).unwrap();
            let mut draft = old.preset(slot);
            assert_eq!(draft.motors, [Some(20); 2]);
            assert!(plan(&old, slot, &draft).unwrap().1.is_empty());
            for motor in 0..2 {
                let at = base + 4 + 4 * motor;
                let value = [0, 100][motor];
                draft.motors[motor] = Some(value);
                let (next, ranges) = plan(&old, slot, &draft).unwrap();
                assert_eq!(ranges.len(), 1);
                assert_eq!(ranges[0], at..at + 4);
                let mut expected = old.raw;
                expected[at..at + 4].copy_from_slice(&(value as f32 / 100.).to_le_bytes());
                assert_eq!(next, expected);
                draft.motors[motor] = Some(20);
            }
            draft.motors = [Some(23), Some(94)];
            let after = save(&mut dev, &old, slot, &draft).unwrap();
            assert_eq!(dev.writes, [(base + 4, 4), (base + 8, 4)]);
            assert_eq!(after.preset(slot), draft);
        }
    }
    #[test]
    fn brightness_preserves_original_colors_and_legacy_motor_settings() {
        let mut dev = Mock::new();
        let p = Preset::default();
        let mut legacy = serde_json::to_value(p).unwrap();
        for key in ["brightness", "motors"] {
            legacy.as_object_mut().unwrap().remove(key);
        }
        let mut draft: Preset = serde_json::from_value(legacy).unwrap();
        assert_eq!(draft, p);
        dev.raw[116..120].copy_from_slice(&ON.to_le_bytes());
        dev.raw[120..124].copy_from_slice(&0.2f32.to_le_bytes());
        dev.raw[124..128].copy_from_slice(&0.6f32.to_le_bytes());
        let old = read(&mut dev).unwrap();
        draft.inherit_motors(&old.preset(0));
        assert_eq!(draft.motors, [Some(20), Some(60)]);
        draft.brightness = 50;
        assert_eq!(draft.dim([255, 0, 8]), [128, 0, 4]);
        draft.brightness = 0;
        let after = save(&mut dev, &old, 0, &draft).unwrap();
        assert_eq!(after.preset(0), draft.effective());
        assert_eq!(&after.raw[..1208], &old.raw[..1208]);
        assert_eq!(after.preset(0).pixels, [[0; 3]; 24]);
        let mut restored: Preset =
            serde_json::from_slice(&serde_json::to_vec(&draft).unwrap()).unwrap();
        restored.brightness = 100;
        assert_eq!(restored.effective().pixels, p.pixels);
        assert_eq!(restored.effective().dynamic, p.dynamic);
        assert_eq!(restored.effective().fire, p.fire);
    }
    #[test]
    fn restores_input_on_error_and_checks_unrelated_settings() {
        let mut dev = Mock::new();
        dev.raw[1208..1212].copy_from_slice(&ON.to_le_bytes());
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
        println!("Active motor settings: {:?}", active_motors().unwrap());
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
