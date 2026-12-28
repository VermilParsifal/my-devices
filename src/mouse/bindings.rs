//! Pulsar 2610. Representation in UI order, with separate physical slots.
use super::*;
use serde::{Deserialize, Serialize};
pub type Slot = [u8; 4];
pub type Keys = [Slot; 6];
type Report = [u8; 520];
const ORDER: [usize; 6] = [0, 1, 2, 4, 3, 5];
pub const LEFT: Slot = [17, 1, 0, 0];
pub const DPI_CYCLE: Slot = [0x41, 0, 0, 0];
// G61 Cfg.ini K8_1 = 08 AC, encoded by OemDrv as 0x0450.
const RATE_CYCLE: Slot = [0x50, 4, 0, 0];
pub const ACTIONS: &[(&str, Slot)] = &[
    ("Левый клик", LEFT),
    ("Правый клик", [17, 2, 0, 0]),
    ("Средний клик", [17, 4, 0, 0]),
    ("Вперёд", [17, 16, 0, 0]),
    ("Назад", [17, 8, 0, 0]),
    ("Тройной клик", [49, 1, 50, 3]),
    ("DPI выше", [65, 1, 0, 0]),
    ("DPI ниже", [65, 2, 0, 0]),
    ("DPI по кругу", DPI_CYCLE),
    ("Громче", [34, 64, 0, 0]),
    ("Тише", [34, 128, 0, 0]),
    ("Вкл. / выкл. звук", [34, 16, 0, 0]),
    ("Пауза / пуск", [34, 8, 0, 0]),
    ("Следующий трек", [34, 1, 0, 0]),
    ("Предыдущий трек", [34, 2, 0, 0]),
    ("Отключить", [80, 1, 0, 0]),
];
pub const F5: Slot = [33, 0, 62, 0];
pub const LIMIT: usize = 84;
#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
pub struct Step {
    pub mouse: bool,
    pub key: u8,
    pub hold: u8,
    pub delay: u8,
}
impl Default for Step {
    fn default() -> Self {
        Self {
            mouse: false,
            key: 62,
            hold: 45,
            delay: 50,
        }
    }
}
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Layout {
    pub keys: Keys,
    pub sequences: [Vec<Step>; 6],
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            keys: std::array::from_fn(|i| if i == 5 { F5 } else { ACTIONS[i].1 }),
            sequences: Default::default(),
        }
    }
}
pub(super) fn decode(report: &Report) -> Option<Keys> {
    let keys = ORDER.map(|i| report[8 + i * 4..12 + i * 4].try_into().unwrap());
    (keys != [[0; 4]; 6]).then_some(keys)
}
fn encode(mut report: Report, keys: Keys) -> Report {
    report[3] = 80;
    // The six editable buttons and both underside switches share a report.
    // Restore missing slots independently, preserving any nonzero assignments.
    for (offset, key) in [(32, DPI_CYCLE), (36, RATE_CYCLE)] {
        if report[offset..offset + 4] == [0; 4] {
            report[offset..offset + 4].copy_from_slice(&key);
        }
    }
    for (i, key) in ORDER.into_iter().zip(keys) {
        report[8 + i * 4..12 + i * 4].copy_from_slice(&key)
    }
    report[88] = 165;
    report
}
pub fn valid_key(k: u8) -> bool {
    matches!(k,4..=44|58..=69|73..=82|104..=115)
}
fn sequence(id: u8, steps: &[Step]) -> Result<Report> {
    if !(1..=LIMIT).contains(&steps.len()) {
        return Err("В макросе должно быть от 1 до 84 шагов".into());
    }
    let mut out = [0; 520];
    out[..3].copy_from_slice(&[8, 48, 2]);
    out[8] = id;
    out[10] = (steps.len() * 2) as u8;
    for (chunk, s) in out[11..].chunks_exact_mut(6).zip(steps) {
        if s.delay == 0
            || s.hold == 0
            || !(if s.mouse {
                matches!(s.key, 1 | 2 | 4 | 8 | 16)
            } else {
                valid_key(s.key)
            })
        {
            return Err("Недопустимый шаг макроса".into());
        }
        let cmd = if s.mouse { 16 } else { 80 };
        chunk.copy_from_slice(&[cmd, s.hold, s.key, cmd | 128, s.delay, s.key]);
    }
    Ok(out)
}
pub fn macro_id(i: usize) -> u8 {
    (6 - i) as u8
}
impl Layout {
    pub(super) fn reports(&self) -> Result<Vec<Report>> {
        if !self.keys.contains(&LEFT) {
            return Err("Оставь левый клик хотя бы на одной кнопке".into());
        }
        let mut frames = vec![];
        for (i, &slot) in self.keys.iter().enumerate() {
            match slot {
                [33, m, k, 0] if m < 16 && valid_key(k) => {}
                [112, id, 1, n] if n > 0 && id == macro_id(i) => {
                    frames.push(sequence(id, &self.sequences[i])?)
                }
                s if ACTIONS.iter().any(|a| a.1 == s) => {}
                _ => return Err(format!("Проверь назначение кнопки {}", i + 1)),
            }
        }
        Ok(frames)
    }
    pub fn local(index: usize, save: Option<&Self>) -> Result<Self> {
        let path = (if index == 0 {
            preferences()?
        } else {
            storage::bindings_dir()?
        })
        .join(format!("buttons-{index}.json"));
        if let Some(layout) = save {
            let bytes = serde_json::to_vec_pretty(layout).map_err(|e| e.to_string())?;
            fs::write(&path, bytes).map_err(|e| e.to_string())?;
        }
        serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())
    }
}

pub(super) fn apply(layout: &Layout, expected: Option<Keys>) -> Result<String> {
    let r = Receiver::connect()?;
    apply_to(&r, layout, expected)
}
pub(super) fn apply_to(r: &Receiver, layout: &Layout, expected: Option<Keys>) -> Result<String> {
    let frames = layout.reports()?;
    let before = r.bank()?;
    let raw = r.request::<520>(0x22)?;
    if decode(&raw) != expected || raw != r.request::<520>(0x22)? {
        return Err("Назначения изменились. Обнови данные.".into());
    }
    if !matches!(raw[3], 0 | 80) || !matches!(raw[88], 0 | 165) {
        return Err(FORMAT.into());
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    File::create_new(backups()?.join(format!("buttons-{stamp}.bin")))
        .and_then(|mut f| f.write_all(&raw))
        .map_err(|e| e.to_string())?;
    r.linked()?;
    for packet in frames
        .iter()
        .chain(std::iter::once(&encode(raw, layout.keys)))
    {
        send(&r.block, packet).map_err(|_| "Передача прервалась. Возможна частичная запись.")?;
        thread::sleep(Duration::from_millis(500));
    }
    if before != r.bank()? {
        return Err("После отправки изменился блок настроек. Проверь DPI и частоту.".into());
    }
    r.linked()?;
    let result = r.buttons()?;
    match result {
        None => Ok("Отправлено. Приёмник не подтвердил назначения. Проверь кнопки вручную.".into()),
        Some(k) if k != layout.keys => {
            Err("Прочитанные назначения отличаются от отправленных".into())
        }
        Some(_) if !frames.is_empty() => {
            Ok("Назначения совпали. Содержимое макросов не проверено.".into())
        }
        _ => Ok("Назначения подтверждены".into()),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blank_receiver_keeps_underside_dpi_switch() {
        let mut blank = [0; 520];
        blank[..2].copy_from_slice(&[8, 34]);
        let packet = encode(blank, Layout::default().keys);
        assert_eq!(&packet[28..36], &[33, 0, 62, 0, 0x41, 0, 0, 0]);
        assert_eq!(&packet[36..40], &[0x50, 4, 0, 0]);
        assert_eq!(packet[40..88], blank[40..88]);
        let mut partial = packet;
        partial[36..40].fill(0);
        assert_eq!(encode(partial, Layout::default().keys), packet);
    }
    #[test]
    fn order_and_preservation() {
        let mut raw = [0; 520];
        raw[..2].copy_from_slice(&[8, 34]);
        assert!(decode(&raw).is_none());
        raw[32..88].fill(7);
        let keys = Layout::default().keys;
        let out = encode(raw, keys);
        assert_eq!(&out[20..32], &[17, 8, 0, 0, 17, 16, 0, 0, 33, 0, 62, 0]);
        assert_eq!(&out[32..88], &raw[32..88]);
        assert_eq!(decode(&out), Some(keys));
    }
    #[test]
    fn macro_bytes_and_guards() {
        let mut l = Layout::default();
        l.keys[4] = [112, 2, 1, 3];
        assert!(l.reports().is_err());
        l.sequences[4] = vec![
            Step::default(),
            Step {
                mouse: true,
                key: 2,
                ..Default::default()
            },
        ];
        assert_eq!(
            &l.reports().unwrap()[0][8..23],
            &[2, 0, 4, 80, 45, 62, 208, 50, 62, 16, 45, 2, 144, 50, 2]
        );
        l.sequences[4].resize(85, Step::default());
        assert!(l.reports().is_err());
        l.keys[4] = F5;
        l.keys[0] = F5;
        assert!(l.reports().is_err());
    }
}
