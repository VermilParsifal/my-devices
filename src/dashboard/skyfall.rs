use super::*;
mod radio;

#[derive(Default)]
pub(super) struct Panel {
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
        let before = self.trend.connected_from();
        Some(crate::battery::Power::Level(crate::battery::Battery {
            percent: before.or(self.level())?,
            charging: before.is_some(),
        }))
    }

    pub(super) fn level(&self) -> Option<u8> {
        self.sample.level
    }

    pub(super) fn presence(&self, receiver: Presence) -> Presence {
        if matches!(receiver, Presence::Receiver) && self.level().is_some() {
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
            Some(crate::battery::Power::Level(b)) => Link::Active(b),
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
        let back = ui
            .horizontal_wrapped(|ui| {
                let back = ui.button("← Устройства").clicked();
                title(ui, "HATOR Skyfall 100 Wireless");
                if ui
                    .add_enabled(self.pending.is_none(), egui::Button::new("Обновить"))
                    .clicked()
                {
                    self.refresh();
                    ui.ctx().request_repaint();
                }
                back
            })
            .inner;
        ui.add_space(GUTTER);
        let (label, color) = match self.presence(self.receiver) {
            Presence::Connected => ("Подключена · 2,4 ГГц", READY),
            Presence::Receiver if self.pending.is_some() => ("Чтение данных…", MUTED),
            Presence::Receiver => ("Приёмник подключён, клавиатура не отвечает", SUN),
            Presence::Absent => ("Приёмник не подключён", MUTED),
            _ => ("Поиск приёмника…", MUTED),
        };
        ui.colored_label(color, label);
        if let Some(error) = self.sample.error {
            ui.colored_label(SUN, error);
        }
        ui.add_space(GUTTER);
        let cols = if ui.available_width() >= 640. { 2 } else { 1 };
        grid(ui, 2, cols, |ui, i, width| {
            panel().show(ui, |ui| {
                ui.set_min_width((width - 28.).max(0.));
                ui.set_min_height(128.);
                if i == 0 {
                    if let Some(before) = self.trend.connected_from() {
                        ui.horizontal(|ui| {
                            bolt(ui, 22.);
                            ui.label(RichText::new("Вероятно, заряжается").strong().color(SUN));
                        });
                        ui.add_space(6.);
                        ui.colored_label(MUTED, "До подключения");
                        ui.label(RichText::new(format!("{before}%")).size(30.).strong());
                        ui.label("Текущий заряд неизвестен");
                        return;
                    }
                    ui.colored_label(MUTED, "Заряд клавиатуры");
                    let level = self.level();
                    let text = level.map_or_else(|| "—".into(), |v| format!("{v}%"));
                    let color = if matches!(level, Some(0..=15)) {
                        SUN
                    } else {
                        TEXT
                    };
                    ui.label(RichText::new(text).size(30.).strong().color(color));
                    if let Some(v) = level {
                        ui.add(
                            egui::ProgressBar::new(f32::from(v) / 100.)
                                .desired_height(6.)
                                .fill(if v <= 15 { SUN } else { READY }),
                        );
                    }
                    ui.add_space(6.);
                    ui.label(match level {
                        Some(100) => "Полный заряд или внешнее питание",
                        Some(_) => "Вероятно, от аккумулятора",
                        None => "Нет данных",
                    });
                } else {
                    ui.colored_label(MUTED, "USB-опрос приёмника");
                    let text = self
                        .sample
                        .hz
                        .map_or_else(|| "—".into(), |hz| format!("{hz} Гц"));
                    ui.label(RichText::new(text).size(30.).strong().color(TEXT));
                    if let Some(hz) = self.sample.hz {
                        ui.label(format!("Интервал {} мс", 1000 / hz));
                    }
                    ui.colored_label(MUTED, "Частота радиоканала неизвестна.");
                }
            });
        });
        ui.add_space(6.);
        ui.colored_label(MUTED, "Статус зарядки приблизительный. При подключении блока питания приёмник сразу показывает 100%. Фактический заряд можно проверить после отключения кабеля.");
        back
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jump_needs_three_samples_and_unplug_restores_live_charge() {
        let mut p = Panel::default();
        for (level, before) in [
            (100, None),
            (88, None),
            (100, None),
            (88, None),
            (100, None),
            (100, None),
            (100, Some(88)),
            (100, Some(88)),
            (89, None),
        ] {
            let mut sample = radio::Sample::default();
            sample.level = Some(level);
            p.accept(sample);
            assert_eq!(p.trend.connected_from(), before);
            assert_eq!(
                p.power(),
                Some(crate::battery::Power::Level(crate::battery::Battery {
                    percent: before.unwrap_or(level),
                    charging: before.is_some(),
                }))
            );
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
