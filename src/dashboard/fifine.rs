use super::*;
use crate::mic_tray::{MicTray, MicTrayStatus};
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
        Status::Ambiguous => ("Несколько Fifine · управление приостановлено".into(), SUN),
        Status::Disabled => ("Отключён в Windows".into(), SUN),
        Status::Missing => ("Нет подключения".into(), MUTED),
        Status::Error => ("Нет доступа к микрофону".into(), SUN),
    }
}
pub(super) fn show(ui: &mut Ui, mic: &Client, mic_tray: &MicTray, next: &mut Instant) -> bool {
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
    let left = |ui: &mut Ui| {
        panel().show(ui, |ui| models::mic(ui, reading, check == Check::Monitoring));
        ui.add_space(GUTTER);
        panel().show(ui, |ui| {
            let mut visible = mic_tray.is_visible();
            let status = mic_tray.status();
            let save_err = mic_tray.save_error();
            if windows_mic_icon_ui(ui, &mut visible, &status, save_err) {
                mic_tray.set_visible(visible);
            }
        });
    };
    let mut right = |ui: &mut Ui| {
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
                    ui.heading("Микрофон используют");
                    match mic.users() {
                        None => {
                            ui.colored_label(MUTED, "Нет данных Windows");
                        }
                        Some(apps) if apps.is_empty() => {
                            ui.colored_label(MUTED, "Активных приложений нет");
                        }
                        Some(apps) => {
                            ui.colored_label(READY, apps.join("  ·  "));
                        }
                    }
                });
                ui.add_space(GUTTER);
                panel().show(ui, |ui| profile(ui, r, send));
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
                        send(Action::Rescan);
                    }
                });
            });
    };
    ui.separator();
    ui.add_space(6.);
    if ui.available_width() >= 820. {
        ui.columns(2, |cols| {
            left(&mut cols[0]);
            right(&mut cols[1]);
        });
    } else {
        left(ui);
        ui.add_space(GUTTER);
        right(ui);
    }
    back
}

fn windows_mic_icon_ui(
    ui: &mut Ui,
    visible: &mut bool,
    status: &MicTrayStatus,
    save_error: bool,
) -> bool {
    ui.set_width(ui.available_width());
    let changed = ui
        .checkbox(visible, "Показывать иконку микрофона в трее Windows")
        .changed();
    match status {
        MicTrayStatus::Visible => {
            ui.colored_label(MUTED, "Стандартный значок Windows включён.");
        }
        MicTrayStatus::Applying => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.colored_label(MUTED, "Применяется…");
            });
        }
        MicTrayStatus::Hidden { mic_icons, .. } => {
            let text = if *mic_icons > 0 {
                format!("Значок скрыт (активных в трее: {mic_icons}).")
            } else {
                "Значок скрыт.".into()
            };
            ui.colored_label(READY, text);
        }
        MicTrayStatus::Error(err) => {
            ui.colored_label(SUN, err);
        }
    }
    if save_error {
        ui.colored_label(SUN, "Не удалось сохранить настройку.");
    }
    ui.small("При закрытии my-devices значок Windows возвращается.");
    changed
}

fn sound_check(ui: &mut Ui, check: Check, muted: bool, send: impl Fn(Action)) {
    ui.set_width(ui.available_width());
    let running = check == Check::Monitoring;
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
                    ui.label("Слушать микрофон в HATOR");
                }
                Check::Monitoring => {
                    ui.colored_label(READY, "Fifine Q6T → HATOR");
                }
                Check::HeadphonesUnavailable => {
                    ui.colored_label(OFF, "Подключи HATOR и включи звук");
                }
                Check::Failed => {
                    ui.colored_label(OFF, "Не удалось передать звук в HATOR");
                }
            }
        }
    });
    ui.add_space(5.);
    ui.small(if running {
        "При выходе со страницы прослушивание остановится."
    } else {
        "Прямой звук в наушниках · без записи"
    });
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

fn profile(ui: &mut Ui, r: microphone::Reading, send: impl Fn(Action)) {
    ui.set_width(ui.available_width());
    ui.heading("Профиль подключения");
    ui.horizontal_wrapped(|ui| {
        if let Some((level, muted)) = r.profile {
            ui.colored_label(
                READY,
                format!("{level}%{}", if muted { " · без звука" } else { "" }),
            );
        }
        let label = if r.profile.is_some() {
            "Обновить профиль"
        } else {
            "Сохранить текущий уровень"
        };
        if ui.button(label).clicked() {
            send(Action::Save);
        }
        if r.profile.is_some() && ui.button("Удалить").clicked() {
            send(Action::Forget);
        }
    });
    ui.colored_label(MUTED, "При подключении восстановится сохранённый уровень. Если сохранить профиль без звука, включить микрофон можно будет вручную.");
    if r.profile_error {
        ui.colored_label(SUN, "Не удалось сохранить изменения профиля.");
    }
}

#[test]
fn windows_mic_icon_card_fits_narrow_and_wide() {
    for width in [400., 520.] {
        for status in [
            MicTrayStatus::Visible,
            MicTrayStatus::Applying,
            MicTrayStatus::Hidden {
                mic_icons: 1,
                hidden_icons: 1,
            },
            MicTrayStatus::Error("Не найден dbghelp.dll".into()),
        ] {
            let ctx = Context::default();
            let mut visible = !matches!(status, MicTrayStatus::Hidden { .. });
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 200.))),
                    ..Default::default()
                },
                |ui| {
                    windows_mic_icon_ui(ui, &mut visible, &status, false);
                    assert!(ui.min_rect().width() <= width + 1.);
                },
            );
            output.textures_delta.clear();
        }
    }
}
