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

// Positions are in driver steps. Estimate where the lens was when the frame
// was exposed, rather than assigning its score to the newest USB command.
struct Search {
    limit: i32,
    start: i32,
    position: i32,
    velocity: i32,
    direction: i32,
    reversed: bool,
    returning: bool,
    best: i32,
    peak: f64,
    falling: u8,
    history: std::collections::VecDeque<(Instant, i32)>,
    recent: std::collections::VecDeque<(i32, f64)>,
}
impl Search {
    fn new(limit: i32, start: i32) -> Self {
        Self {
            limit,
            start,
            position: start,
            velocity: 0,
            direction: if start >= limit / 2 { -1 } else { 1 },
            reversed: false,
            returning: false,
            best: start,
            peak: 0.,
            falling: 0,
            history: Default::default(),
            recent: Default::default(),
        }
    }
    fn sample(&mut self, time: Instant, score: f64) {
        let latency = Duration::from_millis(95);
        while self.history.len() > 1 && time.saturating_duration_since(self.history[1].0) >= latency
        {
            self.history.pop_front();
        }
        let x = self.history.front().map_or(self.start, |p| p.1);
        self.recent.push_back((x, score));
        if self.recent.len() < 3 {
            return;
        }
        let mut scores = [self.recent[0].1, self.recent[1].1, self.recent[2].1];
        scores.sort_by(f64::total_cmp);
        let score = scores[1];
        let x = self.recent[1].0;
        self.recent.pop_front();
        if score > self.peak {
            self.peak = score;
            self.best = x;
        }
        if score < self.peak * 0.84 && (x - self.best) * self.direction >= 9 {
            self.falling += 1;
        } else {
            self.falling = 0;
        }
        let edge = if self.direction > 0 { self.limit } else { 0 };
        if self.falling >= 2 || x == edge {
            // If the first direction took us away from the subject, cross
            // the starting point once. Never zigzag across the full range.
            if !self.reversed && ((self.best - self.start).abs() < 15 || self.falling < 2) {
                self.direction = -self.direction;
                self.reversed = true;
                self.falling = 0;
            } else {
                self.returning = true;
            }
        }
    }
    fn step(&mut self) -> Option<i32> {
        let target = if self.returning {
            self.best
        } else if self.direction > 0 {
            self.limit
        } else {
            0
        };
        let remaining = target - self.position;
        if remaining == 0 && self.returning {
            return None;
        }
        let speed = if self.returning {
            3
        } else if self.position.abs_diff(self.start) < 18 {
            2
        } else {
            5
        };
        let desired = remaining.signum()
            * speed.min(match remaining.abs() {
                0 => 0,
                1..=3 => 1,
                4..=8 => 2,
                _ => 5,
            });
        self.velocity += (desired - self.velocity).clamp(-1, 1);
        let delta = if self.velocity.signum() == remaining.signum() {
            self.velocity.abs().min(remaining.abs()) * remaining.signum()
        } else {
            self.velocity
        };
        self.position = self.position.saturating_add(delta).clamp(0, self.limit);
        Some(self.position)
    }
}
enum Stage {
    Baseline,
    Start,
    Moving,
    Settle,
    Verify,
    Recheck,
}
pub(super) struct Scan<'a> {
    camera: &'a Camera,
    original: Control,
    search: Search,
    stage: Stage,
    baseline: f64,
    started: Instant,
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
        let initial = (original.value - original.min) / original.step.max(1);
        let search = Search::new(limit, initial);
        Some(Self {
            camera,
            original,
            search,
            started: Instant::now(),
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
        if self.started.elapsed() > Duration::from_secs(11) {
            return Some(false);
        }
        if matches!(self.stage, Stage::Moving) {
            if !self.search.returning {
                let score = sharpness(frame, size);
                self.search.sample(time, score);
            }
            let prev = self.search.position;
            if let Some(x) = self.search.step() {
                if prev != x {
                    if !self.set(self.position(x), 2) {
                        return Some(false);
                    }
                    self.search.history.push_back((Instant::now(), x));
                }
            } else {
                if self.search.peak < 1.0 || self.search.peak < self.baseline * 0.8 {
                    return Some(false);
                }
                self.stage = Stage::Settle;
                self.after = Instant::now() + Duration::from_millis(180);
            }
            return None;
        }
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
            Stage::Baseline => {
                self.baseline = score;
                self.stage = Stage::Start;
                if !self.set(self.original.value, 2) {
                    return Some(false);
                }
                self.after = Instant::now() + Duration::from_millis(150);
            }
            Stage::Start => {
                self.search.peak = score;
                self.search
                    .history
                    .push_back((self.started, self.search.start));
                self.stage = Stage::Moving;
            }
            Stage::Verify | Stage::Recheck => {
                self.finished = self.camera.read(16).is_some_and(|p| p.flags == 1);
                #[cfg(test)]
                println!(
                    "peak {:.1} at {}, elapsed {:?}",
                    self.search.peak,
                    self.search.best,
                    self.started.elapsed()
                );
                let sharp = score >= self.search.peak * 0.75 && score >= self.baseline * 0.85;
                if self.finished && !sharp && matches!(self.stage, Stage::Verify) {
                    // Let the camera settle without a second lens sweep.
                    self.stage = Stage::Recheck;
                    self.after = Instant::now() + Duration::from_millis(350);
                    return None;
                }
                return Some(self.finished && sharp);
            }
            Stage::Moving | Stage::Settle => unreachable!(),
        }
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
        for start in [0, 75, 128, 216, 255] {
            for target in 0..=255 {
                let mut s = Search::new(255, start);
                let mut now = Instant::now();
                let mut previous = start;
                let mut physical = start;
                let mut samples = std::collections::VecDeque::new();
                s.history.push_back((now, start));
                for _ in 0..240 {
                    now += Duration::from_millis(33);
                    if samples.len() >= 3 {
                        physical = samples.pop_front().unwrap();
                    }
                    if !s.returning {
                        let d = f64::from(physical.abs_diff(target));
                        s.sample(now, 1. + 500. / (1. + d * d / 400.));
                    }
                    let Some(x) = s.step() else { break };
                    assert!((0..=255).contains(&x));
                    assert!(x.abs_diff(previous) <= 5);
                    s.history.push_back((now, x));
                    samples.push_back(x);
                    previous = x;
                }
                assert!(
                    s.returning && s.position.abs_diff(target) <= 5,
                    "start {start} target {target} got {}",
                    s.position
                );
            }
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
