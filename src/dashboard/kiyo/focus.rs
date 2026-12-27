use super::{Camera, Control, kiyo_control};
use eframe::egui::Color32;
use std::time::{Duration, Instant};

// Score edges near the seated subject. Cap strong edges so a single bright
// object cannot dominate, and ignore small differences from sensor noise.
fn sharpness(frame: &[Color32], [w, h]: [usize; 2]) -> f64 {
    if w < 12 || h < 12 || frame.len() != w * h {
        return 0.0;
    }
    let y = |i: usize| {
        let c = frame[i];
        (i32::from(c.r()) + 2 * i32::from(c.g()) + i32::from(c.b())) / 4
    };
    let (mut sum, mut n) = (0u64, 0u64);
    for row in h / 3..h * 4 / 5 {
        for col in w / 3..w * 2 / 3 {
            let i = row * w + col;
            let dx = y(i + 1) - y(i - 1);
            let dy = y(i + w) - y(i - w);
            let detail = 4 * y(i) - y(i - 1) - y(i + 1) - y(i - w) - y(i + w);
            let edge = (dx * dx + dy * dy - 100).clamp(0, 3500);
            // Weight narrow edges above broad transitions that survive blur.
            sum += (edge * (8 + detail.abs().min(96)) / 32) as u64;
            n += 1;
        }
    }
    sum as f64 / n as f64
}

struct Search {
    positions: std::collections::VecDeque<i32>,
    limit: i32,
    stride: i32,
    best: i32,
    peak: f64,
}
impl Search {
    fn new(limit: i32) -> Self {
        let stride = (limit / 6).max(1);
        let mut positions = std::collections::VecDeque::new();
        for i in 0..=6 {
            let x = (i64::from(limit) * i / 6) as i32;
            if positions.back() != Some(&x) {
                positions.push_back(x);
            }
        }
        Self {
            positions,
            limit,
            stride,
            best: 0,
            peak: 0.,
        }
    }
    fn next(&mut self) -> Option<i32> {
        if self.positions.is_empty() {
            if self.stride <= (self.limit / 50).max(1) {
                return None;
            }
            self.stride /= 2;
            for x in [
                self.best - self.stride,
                self.best.saturating_add(self.stride),
            ] {
                if (0..=self.limit).contains(&x) {
                    self.positions.push_back(x);
                }
            }
        }
        self.positions.pop_front()
    }
    fn record(&mut self, x: i32, score: f64) {
        if score > self.peak {
            self.best = x;
            self.peak = score;
        }
    }
}
enum Stage {
    Baseline,
    Sample(i32),
    Settle,
    Verify,
}
pub(super) struct Scan<'a> {
    camera: &'a Camera,
    original: Control,
    search: Search,
    stage: Stage,
    baseline: f64,
    initial_score: f64,
    after: Instant,
    scores: Vec<f64>,
    finished: bool,
}
impl<'a> Scan<'a> {
    pub(super) fn new(camera: &'a Camera) -> Option<Self> {
        let original = camera.read(16).filter(|p| p.can_refocus())?;
        let limit = original.max.checked_sub(original.min)? / original.step.max(1);
        if limit < 1 {
            return None;
        }
        let mut search = Search::new(limit);
        let initial = (original.value - original.min) / original.step.max(1);
        if !search.positions.contains(&initial) {
            search.positions.push_front(initial);
        }
        Some(Self {
            camera,
            original,
            search,
            initial_score: 0.,
            stage: Stage::Baseline,
            baseline: 0.,
            after: Instant::now(),
            scores: Vec::with_capacity(3),
            finished: false,
        })
    }
    fn set(&self, value: i32, flags: i32) -> bool {
        let mut p = Control {
            value,
            flags,
            ..self.original
        };
        unsafe { kiyo_control(self.camera.0, 16, &mut p, 1) >= 0 }
    }
    fn position(&self, x: i32) -> i32 {
        self.original.min + x * self.original.step.max(1)
    }
    fn auto(&self, value: i32) -> bool {
        for _ in 0..3 {
            if self.set(value, 1) && self.camera.read(16).is_some_and(|p| p.flags == 1) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(60));
        }
        false
    }
    pub(super) fn advance(
        &mut self,
        frame: &[Color32],
        size: [usize; 2],
        time: Instant,
    ) -> Option<bool> {
        if time < self.after {
            return None;
        }
        if matches!(self.stage, Stage::Settle) {
            if !self.auto(self.position(self.search.best)) {
                return Some(false);
            }
            self.stage = Stage::Verify;
            self.after = Instant::now() + Duration::from_millis(450);
            return None;
        }
        self.scores.push(sharpness(frame, size));
        if self.scores.len() < 3 {
            return None;
        }
        self.scores.sort_by(f64::total_cmp);
        let score = self.scores[1];
        self.scores.clear();
        #[cfg(test)]
        println!(
            "lens {:?}, edge score {score:.1}",
            self.camera.read(16).map(|p| (p.value, p.flags))
        );
        match self.stage {
            Stage::Baseline => self.baseline = score,
            Stage::Sample(x) => {
                if self.position(x) == self.original.value {
                    self.initial_score = score;
                }
                self.search.record(x, score);
            }
            Stage::Verify => {
                // The driver's AUTO bit does not establish that the image is sharp.
                self.finished = self.camera.read(16).is_some_and(|p| p.flags == 1);
                return Some(
                    self.finished
                        && score >= 0.75 * self.search.peak
                        && score >= 0.85 * self.baseline,
                );
            }
            Stage::Settle => unreachable!(),
        }
        let x = if let Some(x) = self.search.next() {
            self.stage = Stage::Sample(x);
            x
        } else {
            if self.search.peak < 1.0 || self.search.peak < self.baseline * 0.8 {
                return Some(false);
            }
            // Compare a fresh measurement at the original *manual* position.
            // Auto can report a stale position even after the scene changes.
            if self.initial_score >= self.search.peak * 0.97 {
                self.search.best =
                    (self.original.value - self.original.min) / self.original.step.max(1);
            }
            self.stage = Stage::Settle;
            self.search.best
        };
        if !self.set(self.position(x), 2) {
            return Some(false);
        }
        self.after = Instant::now() + Duration::from_millis(180);
        None
    }
}
impl Drop for Scan<'_> {
    fn drop(&mut self) {
        // Also runs on cancellation, stream errors, format changes and page exit.
        if !self.finished && !matches!(self.stage, Stage::Baseline) {
            self.set(self.original.value, 2);
            self.auto(self.original.value);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_converges_and_stays_in_bounds() {
        for target in 0..=255 {
            let mut s = Search::new(255);
            while let Some(x) = s.next() {
                assert!((0..=255).contains(&x));
                s.record(x, 300. - f64::from(x.abs_diff(target)));
            }
            assert!(s.best.abs_diff(target) <= 3);
        }
    }
    #[test]
    fn edges_beat_flat_and_blurred_images() {
        let score = |scale: i32| {
            let pixels = (0..3600)
                .map(|i| Color32::from_gray((128 + scale * ((i % 60) - 30).clamp(-2, 2)) as u8))
                .collect::<Vec<_>>();
            sharpness(&pixels, [60, 60])
        };
        assert_eq!(score(0), 0.);
        assert!(score(40) > score(8));
    }
}
