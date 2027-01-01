//! The firmware's volatile 0F buffer uses rows, unlike the key bindings.
use super::layout::{ROWS, index};
use serde::{Deserialize, Serialize};
pub type Color = [u8; 3];
#[derive(Default)]
pub struct Display {
    pub frame: Option<Frame>,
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
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Style {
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
    pub palette: Vec<Color>,
    pub period: u8,
    pub ripple: Style,
    pub shadow: Style,
}
impl Default for Effects {
    fn default() -> Self {
        Self {
            kind: Kind::Breath,
            palette: vec![[30, 204, 240], [200, 50, 255], [255, 155, 12]],
            period: 30,
            ripple: Style {
                full: true,
                ..Default::default()
            },
            shadow: Style::default(),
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
    pub fn valid(&self) -> bool {
        (2..=12).contains(&self.palette.len())
            && (12..=100).contains(&self.period)
            && [&self.ripple, &self.shadow].iter().all(|v| {
                (1..=15).contains(&v.radius)
                    && (2..=16).contains(&v.speed)
                    && (100..=3000).contains(&v.attack)
                    && (150..=6000).contains(&v.decay)
            })
    }
    pub fn style(&self) -> &Style {
        if self.kind == Kind::Ripple {
            &self.ripple
        } else {
            &self.shadow
        }
    }
    pub fn lifetime(&self) -> f32 {
        let s = self.style();
        if self.kind == Kind::Ripple {
            (if s.full { 26. } else { s.radius as f32 + 2. }) / s.speed as f32
        } else {
            (s.attack + s.decay) as f32 / 1000.
        }
    }
    pub fn render(&self, points: &[Point; 126], time: f64, hits: &[(usize, f64)]) -> Frame {
        if self.kind == Kind::Breath {
            let phase = time * 10. / self.period as f64;
            let color = self.palette[phase as usize % self.palette.len()];
            return [mix(
                [0; 3],
                color,
                (phase.fract() * std::f64::consts::PI).sin().powi(2) as f32,
            ); 126];
        }
        let s = self.style();
        let bg = if s.dark { [0; 3] } else { s.background };
        let mut frame = [bg; 126];
        for h in keys() {
            let i = pixel(h);
            let [x, y] = points[i];
            let mut strength = 0f32;
            for &(origin, start) in hits {
                let age = (time - start) as f32;
                if age < 0. || age > self.lifetime() {
                    continue;
                }
                let [a, b] = points[origin];
                let d = (x - a).hypot(y - b);
                if !s.full && d > s.radius as f32 + 0.5 {
                    continue;
                }
                let t = if self.kind == Kind::Ripple {
                    1. - (d - age * s.speed as f32).abs() / 1.65
                } else {
                    let ms = age * 1000.;
                    (ms / s.attack as f32).min(1. - (ms - s.attack as f32) / s.decay as f32)
                };
                strength = strength.max(t);
            }
            frame[i] = mix(bg, s.color, strength)
        }
        frame
    }
}
