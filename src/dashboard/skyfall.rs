use super::*;
mod layout;
mod radio;
mod studio;

#[derive(Default)]
pub(super) struct Panel {
    studio: studio::Studio,
    receiver: Presence,
    sample: radio::Sample,
    pending: Option<Receiver<radio::Sample>>,
    last: Option<Instant>,
    trend: ChargeTrend,
}

// v104 sends 100 for both charging and full. Only a sustained jump from
// a recent battery reading is evidence of a possible cable connection.
#[derive(Default)]
struct ChargeTrend {
    last: Option<Instant>,
    before: Option<u8>,
    confirmations: u8,
}

impl ChargeTrend {
    fn observe(&mut self, level: Option<u8>, now: Instant) {
        if level.is_none()
            || self
                .last
                .is_some_and(|t| now.duration_since(t) > DEVICE_INTERVAL * 3)
        {
            *self = Self::default();
        }
        match level {
            None => return,
            Some(100) if self.before.is_some() => {
                self.confirmations = (self.confirmations + 1).min(3);
            }
            Some(v) => {
                self.confirmations = 0;
                self.before = (v <= 95).then_some(v);
            }
        }
        self.last = Some(now);
    }

    fn connected_from(&self) -> Option<u8> {
        self.before.filter(|_| self.confirmations == 3)
    }
}

pub(super) fn bolt(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size * 0.7, size), Sense::hover());
    let point = |x, y| rect.min + vec2(x * size, y * size);
    let a = point(0.37, 0.04);
    let b = point(0.04, 0.58);
    let c = point(0.31, 0.58);
    let d = point(0.22, 0.96);
    let e = point(0.66, 0.39);
    let f = point(0.36, 0.39);
    for points in [vec![a, b, c, f], vec![f, c, d, e]] {
        ui.painter()
            .add(egui::Shape::convex_polygon(points, SUN, Stroke::NONE));
    }
}

impl Panel {
    pub(super) fn power(&self) -> Option<crate::battery::Power> {
        use crate::battery::{Battery, Power};
        if self.trend.connected_from().is_some() {
            return Some(Power::ChargingWithoutLevel);
        }
        // Hold the last reading while confirming the jump. Never flash 100%.
        Some(Power::Level(Battery {
            percent: self.trend.before.or(self.sample.level)?,
            charging: false,
        }))
    }

    pub(super) fn presence(&self, receiver: Presence) -> Presence {
        if matches!(receiver, Presence::Receiver) && self.sample.level.is_some() {
            Presence::Connected
        } else {
            receiver
        }
    }

    pub(super) fn refresh(&mut self) {
        self.last = None;
    }

    fn accept(&mut self, next: radio::Sample) {
        if next.receiver != self.sample.receiver {
            self.trend = ChargeTrend::default();
        }
        self.trend.observe(next.level, Instant::now());
        self.sample = next;
        self.receiver = if self.sample.receiver.is_empty() {
            Presence::Absent
        } else {
            Presence::Receiver
        };
        use crate::mouse::Link;
        let state = match self.power() {
            Some(power) => Link::Active(power),
            _ if matches!(self.receiver, Presence::Receiver) => Link::Receiver,
            _ => Link::Absent,
        };
        if let Ok(mut current) = crate::panel::SKYFALL.lock() {
            *current = state;
        }
    }

    pub(super) fn poll(&mut self, ctx: &Context) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(sample) => self.accept(sample),
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(_) => self.accept(Default::default()),
            }
            self.pending = None;
        }
        if self.last.is_some_and(|t| t.elapsed() > DEVICE_INTERVAL * 3) {
            self.accept(Default::default());
        }
        if let Some(wait) = self
            .last
            .and_then(|t| DEVICE_INTERVAL.checked_sub(t.elapsed()))
        {
            ctx.request_repaint_after(wait);
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.pending = Some(rx);
        self.last = Some(Instant::now());
        let previous = self.sample.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(radio::read(&previous));
            ctx.request_repaint();
        });
    }

    pub(super) fn show(&mut self, ui: &mut Ui) -> bool {
        use crate::battery::Power;
        let text = match self.power() {
            Some(Power::ChargingWithoutLevel) => "Заряжается".into(),
            Some(Power::Level(b)) => format!("{}%", b.percent),
            _ if self.sample.receiver.is_empty() => "Нет приёмника".into(),
            _ => "Нет связи".into(),
        };
        self.studio.show(
            ui,
            text,
            self.sample.hz,
            self.sample.error,
            self.sample.level.is_some(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jump_needs_three_samples_and_unplug_restores_live_charge() {
        let mut p = Panel::default();
        use crate::battery::{Battery, Power};
        let live = |percent| {
            Power::Level(Battery {
                percent,
                charging: false,
            })
        };
        let charging = Power::ChargingWithoutLevel;
        for (level, expected) in [
            (100, live(100)),
            (63, live(63)),
            (100, live(63)),
            (63, live(63)),
            (100, live(63)),
            (100, live(63)),
            (100, charging),
            (100, charging),
            (82, live(82)),
            (81, live(81)),
            (56, live(56)),
            (100, live(56)),
            (100, live(56)),
            (100, charging),
        ] {
            let mut sample = radio::Sample::default();
            sample.level = Some(level);
            p.accept(sample);
            assert_eq!(p.power(), Some(expected));
        }
        p.accept(Default::default());
        assert!(p.power().is_none());
        assert!(matches!(p.presence(Presence::Receiver), Presence::Receiver));
    }

    #[test]
    fn no_inference_across_sleep_or_near_full() {
        let mut t = ChargeTrend::default();
        let mut now = Instant::now();
        for v in [98, 100, 100, 100, 28, 100, 100, 100] {
            t.observe(Some(v), now);
            now += DEVICE_INTERVAL;
        }
        assert_eq!(t.connected_from(), Some(28));
        now += DEVICE_INTERVAL * 4;
        for v in [100, 100, 100, 99, 100, 100, 100, 20, 100] {
            t.observe(Some(v), now);
            assert_eq!(t.connected_from(), None);
            now += DEVICE_INTERVAL;
        }
        t.observe(None, now);
        for _ in 0..3 {
            t.observe(Some(100), now);
            assert_eq!(t.connected_from(), None);
        }
    }

    #[test]
    fn narrow_and_wide_view() {
        let mut p = Panel::default();
        p.receiver = Presence::Receiver;
        p.sample.hz = Some(1000);
        p.sample.level = Some(100);
        for width in [350., 900., 350.] {
            p.trend.observe(Some(42), Instant::now());
            if width == 350. {
                for _ in 0..3 {
                    p.trend.observe(Some(100), Instant::now());
                }
            }
            let mut output = Context::default().run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 640.))),
                    ..Default::default()
                },
                |ui| {
                    assert!(!p.show(ui));
                    assert!(ui.min_rect().width() <= width + 1.);
                },
            );
            output.textures_delta.clear();
        }
    }
}
