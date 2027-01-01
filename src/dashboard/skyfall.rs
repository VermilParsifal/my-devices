use super::*;
mod radio;

#[derive(Default)]
pub(super) struct Panel {
    receiver: Presence,
    sample: radio::Sample,
    pending: Option<Receiver<radio::Sample>>,
    last: Option<Instant>,
    external: bool,
}

fn power_hint(level: Option<u8>, external: bool) -> &'static str {
    match level {
        Some(100) if external => "Вероятно, подключено питание",
        Some(100) => "Полный заряд или внешнее питание",
        Some(_) => "Вероятно, от аккумулятора",
        None => "Нет данных",
    }
}

impl Panel {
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
        // On an external charger the receiver immediately reports 100%.
        // Keep a hint only for a large jump during continuous observation.
        self.external =
            next.level == Some(100) && (self.external || matches!(self.level(), Some(0..=95)));
        self.sample = next;
    }

    pub(super) fn poll(&mut self, ctx: &Context, receiver: Presence) {
        self.receiver = receiver;
        if !matches!(receiver, Presence::Receiver) {
            *self = Self {
                receiver,
                ..Default::default()
            };
            return;
        }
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
                    ui.label(power_hint(level, self.external));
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
    fn distinguishes_unknown_full_and_sudden_jump() {
        let mut p = Panel::default();
        for (level, hint) in [
            (100, false),
            (85, false),
            (100, true),
            (100, true),
            (87, false),
        ] {
            let mut sample = radio::Sample::default();
            sample.level = Some(level);
            p.accept(sample);
            assert_eq!(p.external, hint);
            assert!(matches!(
                p.presence(Presence::Receiver),
                Presence::Connected
            ));
        }
        p.accept(Default::default());
        assert_eq!(p.level(), None);
        assert!(matches!(p.presence(Presence::Receiver), Presence::Receiver));
    }

    #[test]
    fn narrow_and_wide_view() {
        let mut p = Panel::default();
        p.receiver = Presence::Receiver;
        p.sample.hz = Some(1000);
        p.sample.level = Some(100);
        for width in [350., 900.] {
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
