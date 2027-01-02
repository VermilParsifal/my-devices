use super::{
    Key,
    audio::{self, Output},
};
use std::time::{Duration, Instant};

pub fn handles(action: &str) -> bool {
    matches!(action, "output_prev" | "output_apply" | "output_next")
}

// Match the four render endpoints, ignoring a Windows USB instance prefix.
// Exact model matches avoid Steam, other HDMI displays and Bluetooth hands-free.
fn model(name: &str) -> Option<usize> {
    let name = audio::normalized(name);
    if name.ends_with("(hator hyperpunk 3)") {
        Some(0)
    } else if name.ends_with("(realtek(r) audio)") {
        Some(1)
    } else if name.ends_with("(redmi buds 8 active)")
        && !name.contains("hands-free")
        && !name.contains("головной телефон")
    {
        Some(2)
    } else if name == "haier tv (nvidia high definition audio)" {
        Some(3)
    } else {
        None
    }
}
fn available(list: &[Output]) -> Vec<(usize, &str)> {
    (0..4)
        .filter_map(|n| {
            let mut found = list.iter().filter(|v| model(&v.1.name) == Some(n));
            let first = found.next()?;
            found.next().is_none().then_some((n, first.0.as_str()))
        })
        .collect()
}

#[derive(Default)]
pub struct Picker {
    current: String,
    pending: Option<(String, Instant)>,
    flash: Option<(String, Instant)>,
}
impl Picker {
    fn sync(&mut self, current: &str, list: &[(usize, &str)]) {
        if self.current != current {
            self.current = current.into();
            self.pending = None;
            self.flash = None;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|(id, _)| !list.iter().any(|v| v.1 == id))
        {
            self.pending = None;
        }
    }
    fn step(&mut self, choices: &[(usize, &str)], next: bool, now: Instant) -> Result<(), String> {
        self.flash = None;
        let n = choices.len();
        if n == 0 {
            return Err("Нет доступных аудиовыходов".into());
        }
        let selected = self.selected();
        let i = match choices.iter().position(|v| v.1 == selected) {
            Some(i) if next => (i + 1) % n,
            Some(i) => (i + n - 1) % n,
            None if next => 0,
            None => n - 1,
        };
        self.pending = Some((choices[i].1.into(), now + Duration::from_secs(5)));
        Ok(())
    }
    fn confirm(&mut self, id: String, now: Instant) {
        self.pending = None;
        self.current = id.clone();
        self.flash = Some((id, now + Duration::from_secs(1)));
    }
    fn selected(&self) -> &String {
        self.pending.as_ref().map_or(&self.current, |(id, _)| id)
    }
    pub fn expire(&mut self, now: Instant) -> bool {
        let expired = |v: &(String, Instant)| now >= v.1;
        if self.pending.as_ref().is_some_and(expired) {
            self.pending = None;
            return true;
        }
        if self.flash.as_ref().is_some_and(expired) {
            self.flash = None;
            return true;
        }
        false
    }
    pub fn press(&mut self, action: &str) -> Result<(), String> {
        let now = Instant::now();
        self.expire(now);
        let (current, list) = audio::snapshot(false, false);
        let choices = available(&list);
        let candidate = self.pending.clone();
        self.sync(&current, &choices);
        if action != "output_apply" {
            return self.step(&choices, action == "output_next", now);
        }
        if candidate != self.pending {
            return Err("Выход изменился. Выбери устройство заново.".into());
        }
        let target = self.selected().clone();
        if !choices.iter().any(|v| v.1 == target) {
            return Err("Сначала выбери доступный выход стрелками".into());
        }
        if target != current {
            let mut key = Key {
                action: "set".into(),
                value: target.clone(),
                ..Default::default()
            };
            key.options.exact = true;
            audio::toggle(&key)?;
            if audio::snapshot(false, false).0 != target {
                return Err("Windows не подтвердила смену выхода".into());
            }
        }
        self.confirm(target, Instant::now());
        Ok(())
    }
    pub fn face(
        &mut self,
        snapshot: &(String, Vec<Output>),
        buds: crate::redmi::State,
        now: Instant,
    ) -> String {
        let choices = available(&snapshot.1);
        self.expire(now);
        self.sync(&snapshot.0, &choices);
        let id = self.selected();
        let icon = match choices.iter().find(|v| v.1 == id).map(|v| v.0) {
            Some(0) => "tabler:headphones",
            Some(1) => "tabler:device-speaker",
            Some(2) => match buds.active_buds() {
                [Some(_), None] => "buds-left",
                [None, Some(_)] => "buds-right",
                _ => "buds-pair",
            },
            Some(3) => "tabler:device-tv",
            _ => "tabler:volume",
        };
        if self.flash.as_ref().is_some_and(|v| &v.0 == id) {
            format!("!{icon}")
        } else {
            icon.into()
        }
    }
}

const ICONS: [&str; 5] = [
    "wave-left",
    "wave-right",
    "buds-left",
    "buds-right",
    "buds-pair",
];
pub fn custom(id: &str) -> bool {
    ICONS.contains(&id)
}

fn shape(id: &str, x: f32, y: f32) -> bool {
    if id.starts_with("wave-") {
        let x = if id == "wave-right" { 85. - x } else { x };
        let dy = (y - 42.5).abs();
        return ((x - 12. - dy).abs() < 3. && dy < 14.)
            || [8., 16., 25., 13., 6.]
                .iter()
                .enumerate()
                .any(|(i, h)| (x - 35. - i as f32 * 9.).hypot((dy - h).max(0.)) < 2.35);
    }
    let bud = |cx: f32, right: bool, scale: f32| {
        let x = (x - cx) / scale * if right { -1. } else { 1. };
        let y = (y - 32.) / scale;
        let head = (x / 14.).powi(2) + (y / 13.).powi(2) <= 1.;
        let grille = ((x - 7.) / 3.).powi(2) + (y / 7.).powi(2) <= 1.;
        let stem = (x + 8.).hypot(y - y.clamp(0., 26.)) < 5.;
        (head || stem) && !grille
    };
    if id == "buds-pair" {
        bud(26., false, 1.) || bud(59., true, 1.)
    } else {
        bud(42.5, id == "buds-right", 1.23)
    }
}

pub fn paint(id: &str, img: &mut image::RgbImage, ink: [u8; 3]) {
    static MASKS: std::sync::OnceLock<[image::GrayImage; 5]> = std::sync::OnceLock::new();
    let masks = MASKS.get_or_init(|| {
        ICONS.map(|name| {
            let hi = image::GrayImage::from_fn(340, 340, |x, y| {
                image::Luma([
                    if shape(name, (x as f32 + 0.5) / 4., (y as f32 + 0.5) / 4.) {
                        255
                    } else {
                        0
                    },
                ])
            });
            image::imageops::resize(&hi, 85, 85, image::imageops::FilterType::Triangle)
        })
    });
    let mask = &masks[ICONS.iter().position(|v| *v == id).unwrap()];
    for (p, m) in img.pixels_mut().zip(mask.pixels()) {
        let a = m[0] as u16;
        for (v, c) in p.0.iter_mut().zip(ink) {
            *v = ((*v as u16 * (255 - a) + c as u16 * a) / 255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snapshot() -> (String, Vec<Output>) {
        (
            "a".into(),
            [
                "Наушники (HATOR HYPERPUNK 3)",
                "Динамики (Realtek(R) Audio)",
                "Наушники (REDMI Buds 8 Active)",
                "HAIER TV (NVIDIA High Definition Audio)",
                "Динамики (Steam Streaming Speakers)",
                "Головной телефон (REDMI Buds 8 Active Hands-Free)",
            ]
            .into_iter()
            .zip(["a", "b", "c", "d", "e", "f"])
            .map(|(name, id)| {
                (
                    id.into(),
                    audio::Identity {
                        name: name.into(),
                        ..Default::default()
                    },
                )
            })
            .collect(),
        )
    }
    #[test]
    fn selection_skips_missing_and_tracks_windows() {
        let mut snap = snapshot();
        let mut p = Picker::default();
        let now = Instant::now();
        assert_eq!(p.face(&snap, Default::default(), now), "tabler:headphones");
        let list = available(&snap.1);
        assert_eq!(list, [(0, "a"), (1, "b"), (2, "c"), (3, "d")]);
        p.step(&list, false, now).unwrap();
        assert_eq!(p.face(&snap, Default::default(), now), "tabler:device-tv");
        assert_eq!(p.current, "a");
        snap.1.remove(3);
        assert_eq!(p.face(&snap, Default::default(), now), "tabler:headphones");
        p.step(&available(&snap.1), false, now).unwrap();
        let b = crate::battery::Battery {
            percent: 75,
            charging: false,
        };
        let mut state = crate::redmi::State {
            connected: true,
            levels: [Some(b), Some(b), None],
            ..Default::default()
        };
        assert_eq!(p.face(&snap, state, now), "buds-pair");
        state.levels[0].as_mut().unwrap().charging = true;
        assert_eq!(p.face(&snap, state, now), "buds-right");
        state.levels.swap(0, 1);
        assert_eq!(p.face(&snap, state, now), "buds-left");
        snap.0 = "b".into();
        assert_eq!(p.face(&snap, state, now), "tabler:device-speaker");
        p.confirm("b".into(), now);
        assert_eq!(
            p.face(&snap, state, now + Duration::from_millis(999)),
            "!tabler:device-speaker"
        );
        assert_eq!(
            p.face(&snap, state, now + Duration::from_secs(1)),
            "tabler:device-speaker"
        );
        assert!(p.step(&[], true, now).is_err());
    }
    #[test]
    fn five_seconds_from_last_arrow_then_follow_windows() {
        let snap = snapshot();
        let list = available(&snap.1);
        let mut p = Picker::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        p.face(&snap, Default::default(), start);
        p.step(&list, true, start).unwrap();
        p.step(&list, true, at(4000)).unwrap();
        assert_eq!(p.face(&snap, Default::default(), at(8999)), "buds-pair");
        assert!(p.expire(at(9000)));
        assert_eq!(p.selected(), "a");
        assert_eq!(
            p.face(&snap, Default::default(), at(9000)),
            "tabler:headphones"
        );
        assert!(!p.expire(at(9001)));
        p.step(&list, false, at(9100)).unwrap();
        p.confirm("d".into(), at(9400));
        assert!(!p.expire(at(10399)));
        assert!(p.expire(at(10400)));
        assert_eq!(p.selected(), "d");
        assert!(!p.expire(at(14100)));
    }
    #[test]
    fn tiles_preserve_background_and_show_confirmation() {
        use super::super::{Book, render};
        let book = Book::default();
        let tile = |action: &str, value: &str| {
            let key = Key {
                underlay: "color123456".into(),
                action: action.into(),
                ..Default::default()
            };
            let img = render::tile(&book, &key, value);
            assert_eq!(img.get_pixel(0, 0).0, [18, 52, 86]);
            assert!(img.pixels().any(|p| p.0 != [18, 52, 86]));
            img
        };
        assert_ne!(tile("output_prev", ""), tile("output_next", ""));
        let mut faces = std::collections::HashSet::new();
        for id in [
            "tabler:headphones",
            "tabler:device-speaker",
            "tabler:device-tv",
            "buds-left",
            "buds-right",
            "buds-pair",
        ] {
            assert!(faces.insert(tile("output_apply", id).into_raw()));
            assert!(
                tile("output_apply", &format!("!{id}"))
                    .pixels()
                    .any(|p| p.0 == [179, 70, 255])
            );
        }
    }
    #[test]
    #[ignore = "live Windows render devices"]
    fn live_list() {
        let (current, list) = audio::snapshot(false, false);
        for (i, id) in available(&list) {
            println!(
                "{} {}",
                i + 1,
                if id == current {
                    "default"
                } else {
                    "available"
                }
            );
        }
    }
}
