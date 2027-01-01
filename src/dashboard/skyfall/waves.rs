//! The firmware's volatile 0F buffer uses rows, unlike the key bindings.
use super::layout::{ROWS, index};
use serde::{Deserialize, Serialize};
pub type Color = [u8; 3];
#[derive(Default)]
pub struct Display {
    pub frame: Option<Frame>,
    pub timeout: Option<u16>,
    pub paused: bool,
    pub edit: Option<Effects>,
    pub latency_ms: Option<f64>,
}
pub type Monitor = std::sync::Arc<std::sync::Mutex<Display>>;
pub type Frame = [Color; 126];
pub type Point = [f32; 2];

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub enum Kind {
    #[default]
    Breath,
    Ripple,
    Shadow,
    Flood,
}
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub enum Source {
    #[default]
    Fixed,
    Palette,
    Random,
}
#[derive(Default)]
pub struct Pulses {
    pub items: Vec<(usize, f64, Color)>,
    pub base: Option<Color>,
    cursor: usize,
}
impl Pulses {
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    fn completed(&self, fx: &Effects, now: f64) -> usize {
        let lifetime = fx.lifetime() as f64;
        self.items.partition_point(|&(_, t, _)| now - t >= lifetime)
    }
    pub fn expire(&mut self, fx: &Effects, now: f64) {
        let n = self.completed(fx, now);
        if n > 0 {
            if fx.kind == Kind::Flood {
                self.base = Some(self.items[n - 1].2);
            }
            self.items.drain(..n);
        }
    }
    pub fn push(&mut self, fx: &Effects, pos: usize, now: f64) {
        if fx.kind == Kind::Breath {
            return;
        }
        let s = fx.style();
        let color = match s.source {
            Source::Fixed => s.color,
            Source::Palette => {
                let c = s.colors[self.cursor % s.colors.len()];
                self.cursor = self.cursor.wrapping_add(1);
                c
            }
            Source::Random => {
                use std::hash::{BuildHasher, RandomState};
                // Pick one saturated hue per press, independent of render cadence.
                let hue = (RandomState::new().hash_one(now.to_bits()) % 1530) as usize;
                let t = (hue % 255) as u8;
                [
                    [255, t, 0],
                    [255 - t, 255, 0],
                    [0, 255, t],
                    [0, 255 - t, 255],
                    [t, 0, 255],
                    [255, 0, 255 - t],
                ][hue / 255]
            }
        };
        if self.items.len() >= 128 {
            let (_, _, old) = self.items.remove(0);
            if fx.kind == Kind::Flood {
                self.base = Some(old);
            }
        }
        self.items.push((pos, now, color));
    }
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    pub source: Source,
    pub colors: Vec<Color>,
    pub background: Color,
    pub dark: bool,
    pub color: Color,
    pub radius: u8,
    pub full: bool,
    pub speed: u8,
    pub attack: u16,
    pub decay: u16,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            source: Source::Fixed,
            colors: vec![[30, 204, 240], [240, 30, 202], [255, 175, 24]],
            background: [8, 12, 32],
            dark: true,
            color: [30, 204, 240],
            radius: 2,
            full: false,
            speed: 6,
            attack: 300,
            decay: 1100,
        }
    }
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Effects {
    pub kind: Kind,
    #[serde(default = "full_brightness")]
    brightness: [u8; 4],
    pub palette: Vec<Color>,
    pub period: u8,
    pub ripple: Style,
    pub shadow: Style,
    #[serde(default = "flood_style")]
    pub flood: Style,
}
fn full_brightness() -> [u8; 4] {
    [100; 4]
}
fn flood_style() -> Style {
    Style {
        source: Source::Palette,
        full: true,
        speed: 12,
        ..Default::default()
    }
}
impl Default for Effects {
    fn default() -> Self {
        Self {
            kind: Kind::Breath,
            brightness: full_brightness(),
            palette: vec![[30, 204, 240], [200, 50, 255], [255, 155, 12]],
            period: 30,
            ripple: Style {
                full: true,
                ..Default::default()
            },
            shadow: Style::default(),
            flood: flood_style(),
        }
    }
}
pub fn pixel(h: u8) -> usize {
    let i = index(h);
    i % 6 * 21 + i / 6
}
pub fn keys() -> impl Iterator<Item = u8> {
    ROWS.iter()
        .flat_map(|row| row.iter().copied())
        .filter(|h| !matches!(h, 152..=154))
}
fn mix(a: Color, b: Color, t: f32) -> Color {
    std::array::from_fn(|i| {
        (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t.clamp(0., 1.)).round() as u8
    })
}
impl Effects {
    fn slot(&self) -> usize {
        match self.kind {
            Kind::Breath => 0,
            Kind::Ripple => 1,
            Kind::Shadow => 2,
            Kind::Flood => 3,
        }
    }
    pub fn brightness_mut(&mut self) -> &mut u8 {
        let i = self.slot();
        &mut self.brightness[i]
    }
    pub fn dim(&self, color: Color) -> Color {
        let level = self.brightness[self.slot()] as u16;
        color.map(|v| ((v as u16 * level + 50) / 100) as u8)
    }
    pub fn valid(&self) -> bool {
        self.brightness.iter().all(|&v| v <= 100)
            && (2..=12).contains(&self.palette.len())
            && (12..=100).contains(&self.period)
            && self.flood.source != Source::Fixed
            && [&self.ripple, &self.shadow, &self.flood].iter().all(|v| {
                (2..=12).contains(&v.colors.len())
                    && (1..=15).contains(&v.radius)
                    && (2..=16).contains(&v.speed)
                    && (100..=3000).contains(&v.attack)
                    && (150..=6000).contains(&v.decay)
            })
    }
    pub fn style(&self) -> &Style {
        if self.kind == Kind::Flood {
            &self.flood
        } else if self.kind == Kind::Ripple {
            &self.ripple
        } else {
            &self.shadow
        }
    }
    pub fn lifetime(&self) -> f32 {
        let s = self.style();
        if self.kind == Kind::Flood {
            25. / s.speed as f32
        } else if self.kind == Kind::Ripple {
            (if s.full { 26. } else { s.radius as f32 + 2. }) / s.speed as f32
        } else {
            (s.attack + s.decay) as f32 / 1000.
        }
    }
    pub fn render(&self, points: &[Point; 126], time: f64, hits: &Pulses) -> Frame {
        if self.kind == Kind::Breath {
            let phase = time * 10. / self.period as f64;
            let color = self.palette[phase as usize % self.palette.len()];
            return [self.dim(mix(
                [0; 3],
                color,
                (phase.fract() * std::f64::consts::PI).sin().powi(2) as f32,
            )); 126];
        }
        let s = self.style();
        // A flood may finish during the receiver handshake after expire().
        // Use the render timestamp for both the background and active fronts.
        let (finished, active) = hits.items.split_at(hits.completed(self, time));
        let bg = finished
            .last()
            .filter(|_| self.kind == Kind::Flood)
            .map(|hit| hit.2)
            .or(hits.base)
            .unwrap_or(if s.dark { [0; 3] } else { s.background });
        let mut frame = [bg; 126];
        for h in keys() {
            let i = pixel(h);
            let [x, y] = points[i];
            let mut strength = 0f32;
            let mut color = s.color;
            for &(origin, start, chosen) in active {
                let age = (time - start) as f32;
                if age < 0. {
                    continue;
                }
                let [a, b] = points[origin];
                let d = (x - a).hypot(y - b);
                if self.kind == Kind::Flood {
                    let front = age * s.speed as f32 - d;
                    if front >= 0. {
                        frame[i] = mix(frame[i], chosen, front + 0.5);
                    }
                    continue;
                }
                if !s.full && d > s.radius as f32 + 0.5 {
                    continue;
                }
                let t = if self.kind == Kind::Ripple {
                    1. - (d - age * s.speed as f32).abs() / 1.65
                } else {
                    let ms = age * 1000.;
                    (ms / s.attack as f32).min(1. - (ms - s.attack as f32) / s.decay as f32)
                };
                if t >= strength {
                    strength = t;
                    color = chosen;
                }
            }
            if self.kind != Kind::Flood {
                frame[i] = mix(bg, color, strength);
            }
        }
        if self.brightness[self.slot()] != 100 {
            for c in &mut frame {
                *c = self.dim(*c);
            }
        }
        frame
    }
}
