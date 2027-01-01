use super::*;
mod layout;
mod radio;
mod studio;
mod waves;

#[derive(Default)]
pub(super) struct Panel {
    studio: studio::Studio,
    receiver: Presence,
    sample: radio::Sample,
    pending: Option<Receiver<radio::Sample>>,
    last: Option<Instant>,
    trend: ChargeTrend,
    low: std::cell::OnceCell<Option<LowBattery>>,
}

// Keep evidence of a flat battery across radio loss and app restarts.
// Never use the marker as a live reading when only the receiver is online.
const LOW_LIMIT: u8 = 5;
const LOW_WINDOW: Duration = Duration::from_secs(8 * 3600);

#[derive(serde::Serialize, serde::Deserialize)]
struct LowBattery {
    receiver: String,
    level: u8,
    at: std::time::SystemTime,
}

impl LowBattery {
    fn recent(&self, receiver: &str, now: std::time::SystemTime) -> Option<u8> {
        (self.level <= LOW_LIMIT
            && !receiver.is_empty()
            && self.receiver == receiver
            && now
                .duration_since(self.at)
                .is_ok_and(|age| age < LOW_WINDOW))
        .then_some(self.level)
    }
}

fn low_path() -> Option<std::path::PathBuf> {
    if cfg!(test) {
        return None;
    }
    Some(
        std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("my-devices/Skyfall/low-battery.json"),
    )
}

fn read_low() -> Option<LowBattery> {
    serde_json::from_slice(&std::fs::read(low_path()?).ok()?).ok()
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
    fn observe(&mut self, level: Option<u8>, now: Instant, recent_low: Option<u8>) {
        if level.is_none()
            || self
                .last
                .is_some_and(|t| now.duration_since(t) > DEVICE_INTERVAL * 3)
        {
            *self = Self::default();
        }
        if level == Some(100) && self.before.is_none() {
            self.before = recent_low;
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
        if self.sample.wired() { return None; }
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
        let now = std::time::SystemTime::now();
        let low = self.low.get_or_init(read_low);
        let previous = low.as_ref().and_then(|v| v.recent(&next.receiver, now));
        if let Some(v) = next.level.filter(|&v| v < 100 && !next.receiver.is_empty()) {
            let level = (v <= LOW_LIMIT).then_some(v);
            if level != previous || (level.is_none() && low.is_some()) {
                let marker = level.map(|level| LowBattery {
                    receiver: next.receiver.clone(),
                    level,
                    at: now,
                });
                if let Some(path) = low_path() {
                    if let Some(m) = &marker {
                        if let Ok(bytes) = serde_json::to_vec(m) {
                            let _ = std::fs::create_dir_all(path.parent().unwrap());
                            let _ = std::fs::write(path, bytes);
                        }
                    } else {
                        let _ = std::fs::remove_file(path);
                    }
                }
                self.low.take();
                let _ = self.low.set(marker);
            }
        }
        self.trend.observe(next.level, Instant::now(), previous);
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
        self.studio.startup(ctx);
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
            _ if self.sample.wired() => "USB".into(),
            _ if self.sample.receiver.is_empty() => "Нет приёмника".into(),
            _ => "Нет связи".into(),
        };
        self.studio.show(
            ui,
            text,
            self.sample.hz,
            self.sample.error,
            self.sample.level.is_some() || (self.sample.wired() && self.sample.error.is_none()),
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
            t.observe(Some(v), now, None);
            now += DEVICE_INTERVAL;
        }
        assert_eq!(t.connected_from(), Some(28));
        now += DEVICE_INTERVAL * 4;
        for v in [100, 100, 100, 99, 100, 100, 100, 20, 100] {
            t.observe(Some(v), now, None);
            assert_eq!(t.connected_from(), None);
            now += DEVICE_INTERVAL;
        }
        t.observe(None, now, None);
        for _ in 0..3 {
            t.observe(Some(100), now, None);
            assert_eq!(t.connected_from(), None);
        }
    }

    #[test]
    fn flat_battery_then_power_after_radio_loss_and_restart() {
        use crate::battery::Power;
        let sample = |level| radio::Sample {
            level,
            receiver: "receiver-A".into(),
            ..Default::default()
        };
        let mut panel = Panel::default();
        panel.accept(sample(Some(1)));
        panel.accept(sample(None));
        assert_eq!(panel.power(), None);
        let saved = serde_json::to_vec(panel.low.get().unwrap()).unwrap();
        let mut restarted = Panel::default();
        assert!(
            restarted
                .low
                .set(serde_json::from_slice(&saved).unwrap())
                .is_ok()
        );
        for p in [&mut panel, &mut restarted] {
            for _ in 0..3 {
                p.accept(sample(Some(100)));
            }
            assert_eq!(p.power(), Some(Power::ChargingWithoutLevel));
            p.accept(sample(Some(17)));
            assert!(p.low.get().unwrap().is_none());
            p.accept(sample(None));
            for _ in 0..3 {
                p.accept(sample(Some(100)));
            }
            assert!(matches!(p.power(), Some(Power::Level(_))));
        }
    }

    #[test]
    fn low_marker_expires_and_is_receiver_specific() {
        let at = std::time::SystemTime::now();
        let marker = LowBattery {
            receiver: "A".into(),
            level: 0,
            at,
        };
        assert_eq!(marker.recent("A", at), Some(0));
        assert_eq!(marker.recent("B", at), None);
        assert_eq!(marker.recent("A", at + LOW_WINDOW), None);
        assert_eq!(marker.recent("A", at - Duration::from_secs(1)), None);
    }

    #[test]
    fn narrow_and_wide_view() {
        let mut p = Panel::default();
        p.receiver = Presence::Receiver;
        p.sample.hz = Some(1000);
        p.sample.level = Some(100);
        for width in [350., 900., 350.] {
            p.trend.observe(Some(42), Instant::now(), None);
            if width == 350. {
                for _ in 0..3 {
                    p.trend.observe(Some(100), Instant::now(), None);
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
