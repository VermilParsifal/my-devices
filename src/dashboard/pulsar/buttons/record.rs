use super::*;

#[derive(Default)]
pub(super) struct Recorder {
    steps: Vec<Step>,
    held: Option<(bool, u8, f64)>,
    last: Option<f64>,
    paused: bool,
    clipped: bool,
    skipped: bool,
}

fn usage(k: egui::Key) -> Option<u8> {
    use egui::Key::*;
    match k {
        Escape => None,
        PageUp => Some(75),
        PageDown => Some(78),
        ArrowRight => Some(79),
        ArrowLeft => Some(80),
        ArrowDown => Some(81),
        ArrowUp => Some(82),
        _ => (4..=115).find(|&id| b::valid_key(id) && key_name(id) == k.name()),
    }
}

impl Recorder {
    fn ms(&mut self, seconds: f64) -> u8 {
        let v = (seconds * 1000.).round();
        self.clipped |= v > 255.;
        v.clamp(1., 255.) as u8
    }
    fn input(&mut self, mouse: bool, key: u8, down: bool, t: f64) {
        if self.paused {
            return;
        }
        if down {
            if self.held.is_some() {
                self.skipped = true;
                return;
            }
            if let Some(end) = self.last.take() {
                let delay = self.ms(t - end);
                if let Some(step) = self.steps.last_mut() {
                    step.delay = delay
                }
            }
            self.held = Some((mouse, key, t));
        } else if let Some((m, k, start)) = self.held
            && (mouse, key) == (m, k)
        {
            self.held = None;
            let hold = self.ms(t - start);
            self.steps.push(Step {
                mouse,
                key,
                hold,
                delay: 50,
            });
            self.last = Some(t);
            if self.steps.len() == b::LIMIT {
                self.stop()
            }
        }
    }
    pub(super) fn stop(&mut self) {
        self.skipped |= self.held.take().is_some();
        self.last = None;
        self.paused = true
    }
    fn poll(&mut self, ui: &Ui, zone: Rect) {
        ui.input(|input| {
            if !input.focused {
                self.stop();
                return;
            }
            for event in &input.events {
                match *event {
                    egui::Event::WindowFocused(false) => self.stop(),
                    egui::Event::Key {
                        physical_key,
                        key,
                        pressed,
                        repeat: false,
                        modifiers,
                        ..
                    } => {
                        if pressed
                            && (modifiers.ctrl
                                || modifiers.shift
                                || modifiers.alt
                                || modifiers.command)
                        {
                            self.skipped = true;
                            continue;
                        }
                        if let Some(id) = usage(physical_key.unwrap_or(key)) {
                            self.input(false, id, pressed, input.time)
                        } else if pressed {
                            self.skipped = true
                        }
                    }
                    egui::Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        ..
                    } if !pressed || zone.contains(pos) => {
                        use egui::PointerButton::*;
                        let id = match button {
                            Primary => 1,
                            Secondary => 2,
                            Middle => 4,
                            Extra1 => 8,
                            Extra2 => 16,
                        };
                        self.input(true, id, pressed, input.time);
                    }
                    _ => {}
                }
            }
        });
    }
    pub(super) fn show(&mut self, ctx: &Context, steps: &mut Vec<Step>) -> bool {
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("pulsar-capture")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.).clamp(260., 500.));
            ui.horizontal(|ui| {
                ui.heading(if self.paused {
                    "Просмотр записи"
                } else {
                    "Запись макроса"
                });
                ui.colored_label(
                    if self.paused { MUTED } else { SUN },
                    format!("{} / 84", self.steps.len()),
                );
            });
            ui.add_space(8.);
            ui.label("Нажимай клавиши по одной. Для кликов используй поле ниже.");
            ui.colored_label(
                MUTED,
                "Esc отменяет запись. При потере фокуса запись остановится.",
            );
            ui.add_space(10.);
            let (zone, _) = ui.allocate_exact_size(vec2(ui.available_width(), 78.), Sense::click());
            if !self.paused {
                self.poll(ui, zone)
            }
            ui.painter().rect(
                zone,
                10,
                BACKGROUND,
                Stroke::new(1., if self.paused { OUTLINE } else { SUN }),
                StrokeKind::Inside,
            );
            let status = if self.paused {
                "Запись остановлена".into()
            } else if let Some((mouse, key, _)) = self.held {
                step_name(mouse, key)
            } else {
                "Область кликов мыши".into()
            };
            ui.painter().text(
                zone.center(),
                Align2::CENTER_CENTER,
                status,
                FontId::proportional(17.),
                TEXT,
            );
            ui.add_space(10.);
            egui::ScrollArea::vertical()
                .max_height(115.)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for s in &self.steps {
                            ui.strong(step_name(s.mouse, s.key));
                            ui.colored_label(MUTED, format!("{} мс  ·  +{}", s.hold, s.delay));
                        }
                    });
                });
            if self.clipped {
                ui.colored_label(SUN, "Длинные паузы и удержания ограничены 255 мс.");
            }
            if self.skipped {
                ui.colored_label(
                    SUN,
                    "Пропущены сочетания, незавершённые или неподдерживаемые нажатия.",
                );
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if !self.paused {
                    if primary(ui, "Стоп").clicked() {
                        self.stop()
                    }
                } else {
                    if !self.steps.is_empty() && primary(ui, "Заменить шаги").clicked()
                    {
                        steps.clone_from(&self.steps);
                        close = true;
                    }
                    if !steps.is_empty()
                        && !self.steps.is_empty()
                        && steps.len() + self.steps.len() <= b::LIMIT
                        && ui.button("Добавить в конец").clicked()
                    {
                        steps.extend_from_slice(&self.steps);
                        close = true;
                    }
                    if ui.button("Заново").clicked() {
                        *self = Self::default()
                    }
                }
                if ui.button("Отмена").clicked() {
                    close = true
                }
            });
        });
        close || modal.should_close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capture_uses_local_events_and_pauses_on_blur() {
        let ctx = Context::default();
        let mut r = Recorder::default();
        let mut draft = vec![];
        for pressed in [Some(true), Some(false), None] {
            let events = match pressed {
                Some(pressed) => vec![egui::Event::Key {
                    key: egui::Key::A,
                    physical_key: Some(egui::Key::A),
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                None => vec![egui::Event::WindowFocused(false)],
            };
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    r.show(ui.ctx(), &mut draft);
                },
            );
            output.textures_delta.clear();
        }
        assert!(draft.is_empty() && r.paused);
        assert_eq!(r.steps[0].key, 4);
    }
    #[test]
    fn timing() {
        let mut r = Recorder::default();
        r.input(false, 62, true, 0.);
        r.input(false, 62, false, 0.047);
        r.input(true, 1, true, 0.1);
        r.input(true, 1, false, 0.5);
        assert_eq!(
            (r.steps[0].hold, r.steps[0].delay, r.steps[1].hold),
            (47, 53, 255)
        );
        assert!(r.clipped && r.steps[1].mouse);
        r.stop();
        r.input(false, 4, true, 1.);
        assert!(r.held.is_none());
        assert_eq!(usage(egui::Key::F5), Some(62));
        assert_eq!(usage(egui::Key::Num0), Some(39));
    }
}
