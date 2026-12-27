use super::*;
use crate::headset::{
    audio::{self, Change, State},
    control::{self, Action, Settings},
};
use std::sync::mpsc;

const PRESETS: [&str; 9] = [
    "Normal", "Shooters", "Rock", "Action", "Movie", "Pop", "EDM", "Sport", "Свой",
];
const MODES: [&str; 3] = ["Выключено", "Шумоподавление", "Прозрачность"];

#[derive(Default)]
pub(super) struct SettingsPage {
    last_read: Option<Instant>,
    pending: Option<Receiver<Result<Settings, String>>>,
    current: Option<Settings>,
    error: Option<String>,
    gains: [i8; 10],
    audio: [Endpoint; 2],
}
#[derive(Default)]
pub(super) struct Endpoint {
    state: Option<Result<State, String>>,
    last: Option<Instant>,
    pending: Option<Receiver<Result<State, String>>>,
    changes: std::collections::VecDeque<Change>,
}
impl Endpoint {
    fn render(&mut self, ui: &mut Ui, mic: bool) {
        self.render_device(ui, mic, false)
    }
    pub(super) fn kiyo(&mut self, ui: &mut Ui) {
        self.render_device(ui, true, true)
    }
    fn render_device(&mut self, ui: &mut Ui, mic: bool, kiyo: bool) {
        if let Some(rx) = &self.pending {
            if let Ok(r) = rx.try_recv() {
                self.pending = None;
                self.last = Some(Instant::now());
                if self.changes.is_empty() {
                    self.state = Some(r)
                }
            }
        }
        let mut edit = None;
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(if kiyo {
                        "Микрофон Kiyo"
                    } else if mic {
                        "Микрофон гарнитуры"
                    } else {
                        "Наушники"
                    })
                    .size(17.)
                    .color(TEXT),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.colored_label(MUTED, if kiyo { "USB" } else { "USB · 2,4 ГГц" });
                });
            });
            ui.add_space(8.);
            match &mut self.state {
                None => {
                    ui.spinner();
                }
                Some(Err(e)) => {
                    ui.colored_label(SUN, e.as_str());
                }
                Some(Ok(State::Missing)) => {
                    ui.colored_label(
                        MUTED,
                        if kiyo {
                            "Вход Razer Kiyo не найден в Windows"
                        } else {
                            "Устройство HATOR не найдено"
                        },
                    );
                }
                Some(Ok(State::Disabled)) => {
                    ui.colored_label(MUTED, "Отключено в Windows");
                }
                Some(Ok(State::Active {
                    volume,
                    mute,
                    channels,
                })) => {
                    if level(ui, "Громкость", volume) {
                        edit = Some(Change::Volume(*volume))
                    }
                    if let Some(ch) = channels {
                        for (i, v) in ch.iter_mut().enumerate() {
                            if level(ui, ["Левый", "Правый"][i], v) {
                                edit = Some(Change::Channel(i as u32, *v))
                            }
                        }
                    }
                    if ui
                        .checkbox(
                            mute,
                            if mic {
                                "Отключить микрофон"
                            } else {
                                "Без звука"
                            },
                        )
                        .changed()
                    {
                        edit = Some(Change::Mute(*mute))
                    }
                }
            }
            if mic && ui.button("Настройки записи Windows").clicked() {
                let _ = std::process::Command::new("control.exe")
                    .arg("mmsys.cpl,,1")
                    .spawn();
            }
        });
        if let Some(c) = edit {
            if let Some(prev) = self.changes.back_mut() {
                if matches!((*prev, c), (Change::Volume(_), Change::Volume(_)))
                    || matches!((*prev,c),(Change::Channel(a,_),Change::Channel(b,_)) if a==b)
                {
                    self.changes.pop_back();
                }
            }
            self.changes.push_back(c);
        }
        if self.pending.is_none()
            && (!self.changes.is_empty()
                || self
                    .last
                    .is_none_or(|t| t.elapsed() >= Duration::from_secs(1)))
        {
            let change = self.changes.pop_front().unwrap_or(Change::Read);
            let (tx, rx) = mpsc::channel();
            self.pending = Some(rx);
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let result = if kiyo {
                    audio::kiyo(change)
                } else {
                    audio::update(mic, change)
                };
                let _ = tx.send(result.map_err(|e| e.to_string()));
                ctx.request_repaint();
            });
        }
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
}
fn level(ui: &mut Ui, name: &str, v: &mut f32) -> bool {
    ui.horizontal(|ui| {
        ui.add_sized([80., 22.], egui::Label::new(name));
        ui.spacing_mut().slider_width = (ui.available_width() - 54.).max(54.);
        let changed = ui
            .add(egui::Slider::new(v, 0.0..=1.0).show_value(false))
            .changed();
        ui.colored_label(SUN, format!("{:.0}%", *v * 100.));
        changed
    })
    .inner
}
fn choice(ui: &mut Ui, text: &str, selected: bool) -> bool {
    let mut b = egui::Button::new(RichText::new(text).color(if selected { SUN } else { TEXT }))
        .min_size(vec2(62., 29.));
    if selected {
        b = b.fill(BACKGROUND).stroke(Stroke::new(1., SUN))
    }
    ui.add(b).clicked()
}
impl SettingsPage {
    pub(super) fn refresh(&mut self, ctx: &Context) {
        for e in &mut self.audio {
            e.last = None;
        }
        self.start(ctx, Action::Read)
    }
    fn start(&mut self, ctx: &Context, action: Action) {
        if self.pending.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        let ctx = ctx.clone();
        let previous = self.current;
        std::thread::spawn(move || {
            let _ = tx.send(control::execute(action, previous));
            ctx.request_repaint();
        });
    }
    pub(super) fn preset(&self) -> Option<&'static str> {
        if self.error.is_some() {
            return None;
        }
        self.current.map(|s| PRESETS[s.eq as usize])
    }
    pub(super) fn poll(&mut self, ctx: &Context, overview: bool, detected: bool) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(Ok(s)) => {
                    if self
                        .current
                        .is_none_or(|old| old.eq != s.eq || old.gains != s.gains)
                    {
                        self.gains = s.gains.map(|v| v.clamp(-12, 12));
                    }
                    self.error = None;
                    self.current = Some(s);
                    self.last_read = Some(Instant::now());
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                other => {
                    self.error = Some(
                        other
                            .ok()
                            .and_then(Result::err)
                            .unwrap_or_else(|| "Соединение прервано".into()),
                    );
                    self.pending = None;

                    self.last_read = Some(Instant::now());
                }
            }
        }
        if overview && !detected {
            self.last_read = None;
        } else if overview
            && self
                .last_read
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(60))
        {
            self.start(ctx, Action::Read);
        }
    }
    pub(super) fn show(&mut self, ui: &mut Ui, battery: Option<crate::battery::Battery>) -> bool {
        let mut back = false;
        ui.horizontal_wrapped(|ui| {
            back = ui.button("← Устройства").clicked();
            ui.heading("HATOR Hyperpunk 3 Wireless");
            if let Some(b) = battery {
                ui.colored_label(
                    READY,
                    format!(
                        "{}%{}",
                        b.percent,
                        if b.charging {
                            " · Заряжается"
                        } else {
                            ""
                        }
                    ),
                );
            }
        });
        ui.add_space(GUTTER);
        if self.error.is_some()
            && battery.is_some()
            && self
                .last_read
                .is_some_and(|t| t.elapsed() > Duration::from_secs(30))
        {
            self.start(ui.ctx(), Action::Read);
        }
        let muted = match self.audio[0].state.as_ref() {
            Some(Ok(State::Active { mute, .. })) => Some(*mute),
            _ => None,
        };
        device_columns(
            ui,
            |ui| models::headset(ui, battery, muted),
            |ui| {
                self.audio[0].render(ui, false);
                ui.add_space(GUTTER);
                self.audio[1].render(ui, true);
                ui.add_space(GUTTER);
                ui.horizontal_wrapped(|ui| {
                    ui.heading("Настройки гарнитуры");
                    ui.colored_label(MUTED, "Bluetooth LE");
                    if self.pending.is_some() {
                        ui.spinner();
                        ui.label("Ожидаем ответ…");
                    } else if ui.button("Прочитать заново").clicked() {
                        self.refresh(ui.ctx());
                    }
                });
                if let Some(e) = &self.error {
                    ui.colored_label(SUN, e);
                    ui.colored_label(MUTED,"Звук по 2,4 ГГц работает независимо. Если гарнитурой управляет телефон, закрой на нём SyncHUB.");
                    if self.current.is_some() {
                        ui.label("Показаны последние полученные настройки.");
                    }
                }
                if let Some(s) = self.current {
                    ui.add_enabled_ui(self.pending.is_none() && self.error.is_none(), |ui| {
                        panel().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Окружающий звук").size(16.));
                                for (i, name) in MODES.iter().enumerate() {
                                    if choice(ui, name, i == s.anc as usize) && i != s.anc as usize
                                    {
                                        self.start(ui.ctx(), Action::Anc(i as u8))
                                    }
                                }
                            });
                        });
                        ui.add_space(GUTTER);
                        panel().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Эквалайзер").size(17.));
                                ui.colored_label(READY, PRESETS[s.eq as usize]);
                            });
                            ui.add_space(6.);
                            ui.horizontal_wrapped(|ui| {
                                for (i, name) in PRESETS[..8].iter().enumerate() {
                                    if choice(ui, name, i == s.eq as usize) && i != s.eq as usize {
                                        self.start(ui.ctx(), Action::Eq(i as u8, [0; 10]))
                                    }
                                }
                            });
                            ui.add_space(10.);
                            ui.separator();
                            ui.label("Свой пресет · дБ");
                            ui.columns(10, |cols| {
                                for ((col, v), freq) in cols.iter_mut().zip(&mut self.gains).zip([
                                    "31", "62", "125", "250", "500", "1k", "2k", "4k", "8k", "16k",
                                ]) {
                                    col.vertical_centered(|ui| {
                                        ui.colored_label(SUN, format!("{:+}", *v));
                                        ui.spacing_mut().slider_width = 108.;
                                        ui.add(
                                            egui::Slider::new(v, -12..=12)
                                                .vertical()
                                                .show_value(false),
                                        );
                                        ui.colored_label(MUTED, freq);
                                    });
                                }
                            });
                            ui.add_space(8.);
                            ui.horizontal_wrapped(|ui| {
                                if ui.button("Применить свой пресет").clicked() {
                                    self.start(ui.ctx(), Action::Eq(8, self.gains))
                                }
                                if ui.button("Обнулить полосы").clicked() {
                                    self.gains = [0; 10]
                                }
                                ui.small("Запись в гарнитуру заменит пользовательский пресет.");
                            });
                        });
                    });
                }
            },
        );
        back
    }
}
