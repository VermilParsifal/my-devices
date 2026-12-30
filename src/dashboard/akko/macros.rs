//! Hardware macro cells, not a global keyboard recorder.
use super::protocol::Result;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Step {
    pub code: u8,
    pub down: bool,
    pub delay: u16,
}

#[derive(Clone, PartialEq, Debug)]
pub(super) struct Sequence {
    pub repeat: u16,
    pub steps: Vec<Step>,
}

impl Sequence {
    pub fn decode(raw: &[u8]) -> Result<Self> {
        if raw.len() != 256 {
            return Err("Размер ячейки макроса".into());
        }
        let mut seq = Self {
            repeat: u16::from_le_bytes([raw[0], raw[1]]).max(1),
            steps: Vec::new(),
        };
        let mut i = 2;
        while i + 4 <= raw.len() {
            if raw[i..i + 4] == [0; 4] {
                if seq.encode()? != raw {
                    break;
                }
                return Ok(seq);
            }
            let code = raw[i];
            // Firmware 2.12 reads fixed-size records. A compressed delay
            // passes readback but can leave the first key repeating.
            if !matches!(raw[i + 1], 0 | 128) {
                break;
            }
            let down = raw[i + 1] == 128;
            let delay = u16::from_le_bytes([raw[i + 2], raw[i + 3]]);
            i += 4;
            seq.steps.push(Step { code, down, delay });
        }
        Err("Неизвестный формат макроса. Ячейка защищена от изменений.".into())
    }
    pub fn encode(&self) -> Result<Vec<u8>> {
        if self.steps.is_empty() {
            return Ok(vec![0; 256]);
        }
        if !(1..=999).contains(&self.repeat) {
            return Err("Допустимо 1–999 повторов".into());
        }
        let mut out = self.repeat.to_le_bytes().to_vec();
        let mut held = [false; 256];
        for &Step { code, down, delay } in &self.steps {
            if !matches!(code,4..=115|224..=231|240..=244) || held[code as usize] == down {
                return Err("Проверь порядок нажатий и отпусканий клавиш".into());
            }
            held[code as usize] = down;
            let flag = if down { 128 } else { 0 };
            out.extend([code, flag]);
            out.extend(delay.to_le_bytes());
        }
        if held.contains(&true) {
            return Err("Добавь отпускание для каждой нажатой клавиши".into());
        }
        if out.len() > 252 {
            return Err("Макрос не помещается в 256 байт".into());
        }
        out.resize(256, 0);
        Ok(out)
    }
}

#[test]
fn macro_roundtrip() {
    let mut s = Sequence {
        repeat: 2,
        steps: vec![],
    };
    for delay in [0, 1, 127, 128, 65535] {
        for down in [true, false] {
            s.steps.push(Step {
                code: 4,
                down,
                delay,
            });
        }
    }
    let raw = s.encode().unwrap();
    assert_eq!(&raw[..10], &[2, 0, 4, 128, 0, 0, 4, 0, 0, 0]);
    assert_eq!(Sequence::decode(&raw).unwrap(), s);
    s.steps.pop();
    assert!(s.encode().is_err());
    s.steps = vec![
        Step {
            code: 4,
            down: true,
            delay: 1,
        },
        Step {
            code: 4,
            down: false,
            delay: 1,
        },
    ]
    .repeat(32);
    assert!(s.encode().is_err());
    assert!(Sequence::decode(&[255; 256]).is_err());
}

#[test]
fn fixed_width_digits() {
    let seq = Sequence {
        repeat: 1,
        steps: [32, 36]
            .into_iter()
            .flat_map(|code| {
                [true, false].map(|down| Step {
                    code,
                    down,
                    delay: if down { 40 } else { 70 },
                })
            })
            .collect(),
    };
    let raw = seq.encode().unwrap();
    assert_eq!(
        &raw[..18],
        &[
            1, 0, 32, 128, 40, 0, 32, 0, 70, 0, 36, 128, 40, 0, 36, 0, 70, 0
        ]
    );
    assert_eq!(Sequence::decode(&raw).unwrap(), seq);
    let mut compressed = vec![0; 256];
    compressed[..6].copy_from_slice(&[1, 0, 32, 173, 32, 40]);
    assert!(Sequence::decode(&compressed).is_err());
}
