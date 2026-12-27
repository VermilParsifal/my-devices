use super::*;
use crate::microphone::{Action, Check, Client, Status};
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
    let check = mic.check();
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
    let reading = if let Status::Active(r) = s {
        Some(r)
    } else {
        None
    };
    device_columns(
        ui,
        |ui| models::mic(ui, reading, matches!(check, Check::Listening(_))),
        |ui| {
            if let Status::Active(r) = s {
                if Instant::now() >= *next {
                    send(Action::Meter);
                    *next = Instant::now() + Duration::from_millis(200);
                }
                ui.ctx()
                    .request_repaint_after(next.saturating_duration_since(Instant::now()));
                panel().show(ui, |ui| sound_check(ui, check, r.muted, send));
                ui.add_space(GUTTER);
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
        },
    );
    if back {
        send(Action::StopCheck);
    }
    back
}

fn sound_check(ui: &mut Ui, check: Check, muted: bool, send: impl Fn(Action)) {
    ui.set_width(ui.available_width());
    let running = matches!(check, Check::Listening(_) | Check::Playing(_));
    ui.horizontal_wrapped(|ui| {
        let label = if running {
            "Остановить"
        } else {
            "Проверить звук"
        };
        if ui
            .add_enabled(
                !muted,
                egui::Button::new(RichText::new(label).color(Color32::BLACK))
                    .fill(if running { OFF } else { SUN })
                    .min_size(vec2(145., 32.)),
            )
            .clicked()
        {
            send(if running {
                Action::StopCheck
            } else {
                Action::StartCheck
            });
        }
        if muted {
            ui.colored_label(OFF, "Сначала включи звук микрофона");
        } else {
            match check {
                Check::Idle => {
                    ui.label("Скажи несколько слов после запуска");
                }
                Check::Listening(left) => {
                    ui.colored_label(
                        SUN,
                        format!("Запись · говори в микрофон · {:.0} с", left.ceil()),
                    );
                }
                Check::Playing(left) => {
                    ui.colored_label(
                        READY,
                        format!("Воспроизведение · HATOR · {:.0} с", left.ceil()),
                    );
                }
                Check::HeadphonesUnavailable => {
                    ui.colored_label(OFF, "Подключи HATOR и включи звук");
                }
                Check::Signal(peak) => {
                    ui.colored_label(
                        READY,
                        format!("Сигнал есть · пик {:.1} dBFS", 20. * peak.log10()),
                    );
                }
                Check::Quiet => {
                    ui.colored_label(SUN, "Слабый сигнал · ниже −60 dBFS");
                }
                Check::Failed => {
                    ui.colored_label(OFF, "Ошибка записи или воспроизведения");
                }
            }
        }
    });
    ui.add_space(5.);
    if let Check::Listening(left) | Check::Playing(left) = check {
        ui.add(
            egui::ProgressBar::new(1. - left / 5.)
                .fill(READY)
                .desired_height(5.),
        );
    } else if check == Check::Failed && !muted {
        ui.label("Проверь доступ к микрофону в Windows и подключение наушников HATOR.");
    } else {
        ui.small("5 с записи → прослушивание в HATOR · без сохранения на диск");
    }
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
}
