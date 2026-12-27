use super::*;
use crate::microphone::{Action, Client, Status};
const OFF: Color32 = Color32::from_rgb(255, 134, 131);
pub(super) fn summary(s: Status) -> (String, Color32) {
    match s {
        Status::Active(r) => (
            format!(
                "{} · {}%",
                if r.muted {
                    "Звук выключен"
                } else {
                    "Включён"
                },
                r.percent
            ),
            if r.muted { OFF } else { READY },
        ),
        Status::Disabled => ("Отключён в Windows".into(), SUN),
        Status::Missing => ("Нет подключения".into(), MUTED),
        Status::Error => ("Нет доступа к микрофону".into(), SUN),
    }
}
pub(super) fn show(ui: &mut Ui, mic: &Client, next: &mut Instant) -> bool {
    let s = mic.status();
    let (label, color) = summary(s);
    let mut back = false;
    let send = |a| {
        let _ = mic.tx.send(a);
    };
    ui.horizontal_wrapped(|ui| {
        back = ui.button("← Устройства").clicked();
        ui.heading("Fifine Q6T");
        ui.colored_label(color, label);
    });
    ui.add_space(GUTTER);
    if let Status::Active(r) = s {
        if Instant::now() >= *next {
            send(Action::Meter);
            *next = Instant::now() + Duration::from_millis(200);
        }
        ui.ctx()
            .request_repaint_after(next.saturating_duration_since(Instant::now()));
        panel().show(ui, |ui| controls(ui, r, send));
        ui.add_space(GUTTER);
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("USB · Fifine Q6T");
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("Каналов · {}", r.channels));
                ui.separator();
                if let Some(rate) = r.rate {
                    ui.label(format!("Формат Windows · {rate} Гц"));
                    ui.separator();
                }
                ui.label(format!(
                    "Диапазон · {:.1} … {:.1} дБ",
                    r.range[0], r.range[1]
                ));
            });
            if r.hardware & 3 == 3 {
                ui.colored_label(
                    READY,
                    "Устройство поддерживает регулировку уровня и отключение звука.",
                );
            }
        });
        ui.add_space(GUTTER);
    }
    panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label("Клик по микрофону на плашке переключает звук. Шаг колеса — 2%.");
        ui.horizontal_wrapped(|ui| {
            if ui.button("Устройства записи Windows").clicked() {
                let _ = std::process::Command::new("control.exe")
                    .arg("mmsys.cpl,,1")
                    .spawn();
            }
            if ui.button("Обновить").clicked() {
                send(Action::Refresh);
            }
        });
    });
    back
}

fn controls(ui: &mut Ui, r: microphone::Reading, send: impl Fn(Action)) {
    ui.set_width(ui.available_width());
    ui.horizontal(|ui| {
        ui.label(RichText::new("Уровень микрофона").size(18.).color(TEXT));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let button = egui::Button::new(
                RichText::new(if r.muted {
                    "Включить звук"
                } else {
                    "Выключить звук"
                })
                .color(BACKGROUND)
                .strong(),
            )
            .fill(if r.muted { READY } else { OFF })
            .min_size(vec2(145., 32.));
            if ui.add(button).clicked() {
                send(Action::Toggle)
            }
        });
    });
    ui.add_space(10.);
    let mut percent = r.percent;
    let mut db = r.db;
    ui.scope(|ui| {
        ui.spacing_mut().slider_width = (ui.available_width() - 205.).max(100.);
        ui.horizontal(|ui| {
            ui.add_sized([105., 28.], egui::Label::new("Громкость"));
            if ui
                .add(egui::Slider::new(&mut percent, 0..=100).suffix("%"))
                .changed()
            {
                send(Action::Level(percent))
            }
        });
        ui.horizontal(|ui| {
            ui.add_sized([105., 28.], egui::Label::new("Усиление"));
            if ui
                .add(
                    egui::Slider::new(&mut db, r.range[0]..=r.range[1])
                        .fixed_decimals(1)
                        .suffix(" дБ"),
                )
                .changed()
            {
                send(Action::Gain(db))
            }
        });
    });
    ui.colored_label(
        MUTED,
        "Проценты и децибелы регулируют один и тот же уровень входа.",
    );
    ui.add_space(10.);
    ui.separator();
    ui.add_space(8.);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Входной сигнал").size(16.));
        if let Some(peak) = r.peak {
            let db = 20. * peak.max(0.000001).log10();
            ui.colored_label(
                if db > -3. { OFF } else { READY },
                if peak <= 0. {
                    "Тишина".into()
                } else {
                    format!("{db:.1} dBFS")
                },
            );
        }
    });
    let value = r.peak.unwrap_or_default();
    let fraction = ((20. * value.max(0.000001).log10() + 60.) / 60.).clamp(0., 1.);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 15.), Sense::hover());
    let step = rect.width() / 60.;
    for i in 0..60 {
        let x = rect.left() + step * i as f32;
        let c = if i as f32 >= fraction * 60. {
            OUTLINE
        } else if i >= 57 {
            OFF
        } else if i >= 48 {
            SUN
        } else {
            READY
        };
        ui.painter().rect_filled(
            Rect::from_min_size(pos2(x, rect.top()), vec2(step - 2., 15.)),
            2,
            c,
        );
    }
    ui.colored_label(
        MUTED,
        "Индикатор Windows показывает пик без записи звука. В простое он может оставаться пустым.",
    );
}
