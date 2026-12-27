use super::*;
use std::ops::Range;

const DISABLED: u32 = 0x20190000;
pub enum Profile {
    New { name: String, source: Option<usize> },
    Enable,
}

impl Snapshot {
    pub fn disabled(&self, s: usize) -> bool {
        s < 3 && flag(&self.raw, s * 4) == DISABLED
    }
}

// The record is an array per property, not three contiguous profiles.
// Publish the slot flag last so incomplete transfers do not activate it.
const FIELDS: [(usize, usize); 12] = [
    (20, 32),
    (116, 12),
    (152, 8),
    (176, 8),
    (200, 8),
    (224, 92),
    (500, 216),
    (1148, 8),
    (1172, 12),
    (1208, 12),
    (1244, 16),
    (1292, 100),
];
fn field(base: usize, size: usize, s: usize) -> Range<usize> {
    base + size * s..base + size * (s + 1)
}
fn put(raw: &mut Record, i: usize, value: u32) {
    raw[i..i + 4].copy_from_slice(&value.to_le_bytes())
}

fn defaults(raw: &mut Record, s: usize) {
    for (base, size) in FIELDS.into_iter().skip(1) {
        let span = field(base, size, s);
        raw[span.clone()].fill(0);
        put(raw, span.start, ON);
    }
    let rumble = 116 + s * 12;
    for i in [4, 8] {
        put(raw, rumble + i, 1f32.to_bits())
    }
    for (base, limits) in [
        (152, [17, 128, 17, 128]),
        (176, [0, 255, 0, 255]),
        (1148, [1, 100, 1, 100]),
    ] {
        let i = base + s * 8 + 4;
        raw[i..i + 4].copy_from_slice(&limits)
    }
    // A/B/X/Y, bumpers, triggers, stick clicks, View/Menu, Star/Home, D-pad.
    // Extra buttons remain unassigned in the hardware profile.
    for (k, code) in [
        0x2000, 0x1000, 0x10, 0x20, 0x400, 0x800, 0x4000, 0x8000, 2, 4, 8, 1, 0x10000, 0x20000,
        0x200, 0x100, 0x80, 0x40,
    ]
    .into_iter()
    .enumerate()
    {
        put(raw, 228 + s * 92 + k * 4, code);
    }
    for k in 0..4 {
        raw[500 + 216 * s + 8 + 52 * k + 32] = 3;
    }
    let imu = 1172 + s * 12;
    put(raw, imu, DISABLED);
    raw[imu + 9..imu + 11].copy_from_slice(&[10, 40]);
    let [(d, _), (f, _), (c, _)] = blocks(s);
    put(raw, d + 4, 0x260032);
    put(raw, d + 8, 0x084e50);
    put(raw, f + 4, 0xcc6200);
    put(raw, f + 8, 0xcc0000);
    raw[f + 12] = 7;
    for k in 0..24 {
        put(raw, c + 4 + k * 4, 0x7e3200);
    }
}

fn prepare(
    old: &Snapshot,
    s: usize,
    profile: &Profile,
) -> Result<(Record, Vec<Range<usize>>), String> {
    if s >= 3 || old.enabled(s) || old.active() == s {
        return Err("Выбери свободный слот".into());
    }
    let mut next = old.raw;
    let mut spans = Vec::new();
    match profile {
        Profile::Enable if old.disabled(s) => {}
        Profile::New { name, source } if matches!(flag(&old.raw, s * 4), 0 | 0xffffffff) => {
            let name = name.trim();
            if name.is_empty()
                || name.encode_utf16().count() > 16
                || name.chars().any(char::is_control)
            {
                return Err("Введи имя профиля длиной до 16 символов UTF-16".into());
            }
            if let Some(src) = *source {
                if !old.enabled(src) {
                    return Err("Исходный профиль недоступен".into());
                }
                for (base, size) in FIELDS {
                    next[field(base, size, s)].copy_from_slice(&old.raw[field(base, size, src)]);
                }
            } else {
                defaults(&mut next, s)
            }
            let buf = &mut next[field(20, 32, s)];
            buf.fill(0);
            for (bytes, ch) in buf.chunks_exact_mut(2).zip(name.encode_utf16()) {
                bytes.copy_from_slice(&ch.to_be_bytes());
            }
            for (base, size) in FIELDS {
                let span = field(base, size, s);
                if next[span.clone()] != old.raw[span.clone()] {
                    spans.push(span)
                }
            }
        }
        _ => return Err("Состояние слота изменилось. Прочитай профили заново.".into()),
    }
    put(&mut next, s * 4, ON);
    spans.push(s * 4..s * 4 + 4);
    Ok((next, spans))
}

// Macro steps are stored outside the 1592-byte config. Only address the
// Windows bank (3) of the empty destination, never another mode's flash.
fn macro_packet(cmd: u16, s: usize, offset: usize, total: usize, n: usize, data: &[u8]) -> Packet {
    let mut packet = frame(cmd, 0x300 | s as u16, offset, n, data);
    packet[10..14].copy_from_slice(&(total as u32).to_le_bytes());
    packet[14..18].copy_from_slice(&(offset as u32).to_le_bytes());
    packet
}
fn steps(dev: &mut impl Link, s: usize, k: usize, len: usize) -> Result<Vec<u8>, String> {
    let mut bytes = vec![0; len];
    for (i, part) in bytes.chunks_mut(32).enumerate() {
        let r = dev.exchange(macro_packet(
            0x102,
            s,
            k * 4096 + i * 32,
            len,
            part.len(),
            &[],
        ))?;
        if word(&r, 6) as usize != part.len() {
            return Err("Не удалось прочитать макрос".into());
        }
        part.copy_from_slice(&r[18..18 + part.len()]);
    }
    Ok(bytes)
}
fn copy_macros(dev: &mut impl Link, old: &Snapshot, src: usize, s: usize) -> Result<(), String> {
    let base = 500 + 216 * src;
    if flag(&old.raw, base) != ON {
        return Ok(());
    }
    let count = old.raw[base + 4] as usize;
    if count > 4 {
        return Err("Неизвестный формат макросов".into());
    }
    let mut macros = Vec::new();
    for k in 0..count {
        let record = base + 8 + 52 * k;
        let n = word(&old.raw, record + 34) as usize;
        if n > 200 || word(&old.raw, record + 36) as usize != 4096 * k {
            return Err("Некорректная длина или адрес макроса".into());
        }
        macros.push(steps(dev, src, k, n * 10)?);
    }
    for (k, bytes) in macros.iter().enumerate() {
        if bytes.is_empty() {
            continue;
        }
        let base = 4096 * k;
        let mut data = bytes.clone();
        data.resize(data.len().next_multiple_of(32), 0xff);
        commit(dev, |dev| {
            let mut erase = macro_packet(0x104, s, base, 0, 0, &[]);
            erase[6..10].copy_from_slice(&4096u32.to_le_bytes());
            dev.exchange(erase)?;
            for (i, chunk) in data.chunks_exact(32).enumerate() {
                let r = dev.exchange(macro_packet(
                    0x103,
                    s,
                    base + i * 32,
                    base + data.len(),
                    32,
                    chunk,
                ))?;
                if word(&r, 6) != 32 {
                    return Err("Запись макроса не подтверждена".into());
                }
            }
            Ok(())
        })?;
        if steps(dev, s, k, bytes.len())? != *bytes {
            return Err("Ошибка проверки копии макроса".into());
        }
    }
    Ok(())
}

pub(super) fn create(
    dev: &mut impl Link,
    old: &Snapshot,
    s: usize,
    profile: Profile,
) -> Result<Snapshot, String> {
    let fresh = read(dev)?;
    if !fresh.matches_settings(&old.raw) {
        return Err("Данные изменились. Нажми «Прочитать» ещё раз.".into());
    }
    let (next, spans) = prepare(&fresh, s, &profile)?;
    if let Profile::New {
        source: Some(src), ..
    } = profile
    {
        copy_macros(dev, &fresh, src, s)?;
        if !read(dev)?.matches_settings(&fresh.raw) {
            return Err("Профиль изменился при копировании".into());
        }
    }
    apply(dev, &fresh, next, spans)
}
