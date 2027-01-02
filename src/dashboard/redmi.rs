use super::*;
use crate::{battery::Battery, redmi::State};

pub(super) fn card(ui: &mut Ui, state: State) {
    panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new("REDMI Buds 8 Active").size(19.).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if state.connected {
                    status_label(ui, "Bluetooth подключён", READY)
                } else {
                    status_label(ui, "Нет подключения", MUTED)
                }
            });
        });
        ui.add_space(8.);
        ui.separator();
        ui.add_space(9.);
        ui.columns(3, |cols| {
            for (i, ui) in cols.iter_mut().enumerate() {
                let (name, level, saved) = match i {
                    0 => ("Левый", state.levels[0], None),
                    1 => ("Кейс", state.levels[2], state.saved_case),
                    _ => ("Правый", state.levels[1], None),
                };
                ui.vertical_centered(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 154.), Sense::hover());
                    let scale = (rect.width() / 165.).min(1.1);
                    let body = Art {
                        p: ui.painter(),
                        center: rect.center(),
                        s: scale,
                        flip: if i == 2 { -1. } else { 1. },
                    };
                    if i == 1 {
                        body.case()
                    } else {
                        body.bud()
                    }
                    ui.label(RichText::new(name).size(15.).color(MUTED));
                    charge(ui, level, saved, state.connected, i == 1);
                });
            }
        });
        ui.add_space(11.);
        if state.scan_error {
            ui.colored_label(SUN, "Нет доступа к Bluetooth LE. Повторяем подключение…");
        } else if state.levels[2].is_none() {
            ui.separator();
            ui.colored_label(
                MUTED,
                "Чтобы обновить заряд кейса, открой его и положи внутрь один наушник.",
            );
        }
    });
}

fn charge(ui: &mut Ui, level: Option<Battery>, saved: Option<u8>, connected: bool, case: bool) {
    let percent = level.map(|b| b.percent).or(saved);
    let charging = level.is_some_and(|b| b.charging);
    let color = if level.is_none() {
        MUTED
    } else if percent.is_some_and(|p| p <= 20) {
        SUN
    } else {
        READY
    };
    ui.label(
        RichText::new(percent.map_or("—".into(), |p| format!("{p}%")))
            .size(24.)
            .strong()
            .color(color),
    );
    let (bar, _) = ui.allocate_exact_size(vec2(96., 9.), Sense::hover());
    for i in 0..10 {
        let r = Rect::from_min_size(bar.min + vec2(9.8 * i as f32, 0.), vec2(7.8, 8.));
        ui.painter().rect_filled(
            r,
            2,
            if percent.is_some_and(|p| p > i * 10) {
                color
            } else {
                OUTLINE
            },
        );
    }
    let status = if charging {
        "Идёт зарядка"
    } else if level.is_none() && saved.is_some() {
        "Последний заряд"
    } else if case && level.is_some() {
        "Данные получены"
    } else if case {
        "Нет данных"
    } else if !connected {
        "Нет подключения"
    } else if level.is_none() {
        "Нет данных"
    } else {
        "Подключён"
    };
    ui.label(
        RichText::new(status)
            .size(13.)
            .color(if charging { SUN } else { MUTED }),
    );
}

// Mirrored stem and speaker geometry. All curves scale with the available column.
struct Art<'a> {
    p: &'a Painter,
    center: Pos2,
    s: f32,
    flip: f32,
}
impl Art<'_> {
    fn at(&self, x: f32, y: f32) -> Pos2 {
        self.center + vec2(x * self.flip, y) * self.s
    }
    fn oval(&self, x: f32, y: f32, w: f32, h: f32, color: Color32) {
        self.p.add(egui::Shape::ellipse_filled(
            self.at(x, y),
            vec2(w, h) * self.s,
            color,
        ));
    }
    fn line(&self, a: (f32, f32), b: (f32, f32), width: f32, color: Color32) {
        let r = width * self.s;
        let (start, end) = (self.at(a.0, a.1), self.at(b.0, b.1));
        self.p.line_segment([start, end], Stroke::new(r, color));
        for point in [start, end] {
            self.p.circle_filled(point, r / 2., color);
        }
    }
    fn bud(&self) {
        let rim = Color32::from_rgb(82, 91, 102);
        let black = Color32::from_rgb(8, 10, 13);
        let graphite = Color32::from_rgb(32, 35, 40);
        self.oval(0., 59., 32., 3.5, BACKGROUND);
        self.line((-12., -23.), (-23., 40.), 23., rim);
        self.line((-12., -23.), (-23., 40.), 21., black);
        self.line((-15., -22.), (-26., 39.), 12., graphite);
        self.line((-20., -13.), (-28., 36.), 2., rim);
        self.oval(-23., 45., 4., 1.7, black);
        self.oval(1., -24., 34., 29., rim);
        self.oval(1., -24., 33., 28., black);
        for i in 0..16 {
            let k = i as f32;
            self.oval(
                -1. - k * 0.9,
                -26. - k,
                30. - k * 1.15,
                25. - k * 1.4,
                Color32::from_gray(17 + i * 3),
            );
        }
        self.line((-23., -38.), (-18., -42.), 1.5, MUTED);
        self.oval(24., -24., 14., 20., rim);
        self.oval(24., -24., 13., 19., graphite);
        self.oval(27., -23., 10., 16., black);
        for y in -3i32..=3 {
            for x in -2i32..=2 {
                if x * x + y * y <= 10 {
                    self.oval(27. + x as f32 * 3., -23. + y as f32 * 3.6, 0.68, 0.72, rim)
                }
            }
        }
        self.line((-16., -39.), (-5., -42.), 4., black);
        self.oval(-18., -9., 2.6, 2.6, black);
    }
    fn case(&self) {
        self.oval(0., 57., 56., 5., BACKGROUND);
        let shell = |x, y, w, h, r, color| {
            self.p.rect_filled(
                Rect::from_center_size(self.at(x, y), vec2(w, h) * self.s),
                (r * self.s) as u8,
                color,
            );
        };
        shell(0., 2., 130., 103., 34., Color32::from_rgb(90, 99, 111));
        shell(0., 2., 128., 101., 33., Color32::from_rgb(7, 8, 10));
        for i in 0..24 {
            let k = i as f32;
            let g = 15 + i;
            shell(
                0.,
                -1. - k * 0.85,
                127. - k,
                95. - k * 1.7,
                32. - k * 0.36,
                Color32::from_rgb(g, g + 2, g + 5),
            );
        }
        self.line((-30., -46.), (28., -46.), 1.3, Color32::from_gray(102));
        self.line((-64., -11.), (64., -11.), 2.5, Color32::BLACK);
        self.line((-55., -9.), (55., -9.), 1., Color32::from_gray(72));
        self.line((-14., -13.), (14., -13.), 3.5, Color32::BLACK);
        self.oval(0., 3., 2., 2., MUTED);
        self.p.text(
            self.at(0., 23.),
            Align2::CENTER_CENTER,
            "REDMI",
            FontId::proportional(10. * self.s),
            Color32::from_rgb(123, 143, 160),
        );
    }
}

#[test]
fn card_fits() {
    for width in [530., 1040.] {
        let ctx = Context::default();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 480.))),
                ..Default::default()
            },
            |ui| {
                card(
                    ui,
                    State {
                        output: Default::default(),
                        address: None,
                        connected: true,
                        levels: [
                            Some(Battery {
                                percent: 100,
                                charging: true,
                            }),
                            Some(Battery {
                                percent: 10,
                                charging: false,
                            }),
                            None,
                        ],
                        saved_case: Some(66),
                        scan_error: false,
                    },
                );
                assert!(ui.min_rect().width() <= width + 1.);
            },
        );
        output.textures_delta.clear();
    }
}
