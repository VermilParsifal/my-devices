use super::*;
use gamepad::{MsiState, RawState};

pub(super) fn card(ui: &mut Ui) {
    panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let state = gamepad::msi_state();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("MSI FORCE GC30 V2").size(19.).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| match state {
                MsiState::Active => status_label(ui, "Недавний ввод", READY),
                MsiState::Receiver => status_label(ui, "Приёмник · нет активности", MUTED),
                MsiState::Absent => status_label(ui, "Приёмник не найден", MUTED),
            });
        });
        ui.separator();
        let w = ui.available_width();
        let scale = (w / 680.).min(0.73);
        let (rect, _) = ui.allocate_exact_size(vec2(w, 566. * scale), Sense::hover());
        if ui.is_rect_visible(rect) {
            let input = gamepad::msi_input();
            if input.is_some() {
                ui.ctx().request_repaint_after(Duration::from_millis(16));
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            }
            draw(ui, rect.center(), scale, input);
            if state != MsiState::Absent && input.is_none() {
                ui.colored_label(
                    SUN,
                    "Проверка ввода недоступна. Выбери стандартный режим XInput.",
                );
            }
        }
        ui.vertical_centered(|ui| {
            ui.colored_label(
                MUTED,
                "2,4 ГГц  ·  Приёмник не сообщает заряд и состояние зарядки",
            );
        });
    });
}

// Coordinates below are in the reference photo's original 682 × 488 space.
// Map the front shell and movable caps independently onto the tester.
fn draw(ui: &Ui, center: Pos2, s: f32, input: Option<RawState>) {
    let p = ui.painter();
    let texture = models::device_texture(
        ui,
        "MSI GC30 V2",
        include_bytes!("../../assets/gc30-v2.png"),
    );
    let at = |x: f32, y: f32| center + vec2(x - 338., y - 207.) * s;
    let face = |origin: Pos2, edge: &[Pos2], offset: Vec2| {
        let mut mesh = egui::Mesh::with_texture(texture.id());
        for pt in std::iter::once(&origin).chain(edge) {
            mesh.vertices.push(egui::epaint::Vertex {
                pos: at(pt.x, pt.y) + offset,
                uv: pos2(pt.x / 682., pt.y / 488.),
                color: Color32::WHITE,
            });
        }
        for i in 1..=edge.len() as u32 {
            mesh.add_triangle(0, i, 1 + i % edge.len() as u32);
        }
        p.add(egui::Shape::mesh(mesh));
    };
    let half = [
        (0., 57.),
        (46., 56.),
        (75., 53.),
        (97., 45.),
        (127., 31.),
        (135., 28.),
        (136., 23.),
        (151., 19.),
        (170., 19.),
        (188., 23.),
        (213., 32.),
        (236., 44.),
        (240., 56.),
        (250., 66.),
        (263., 94.),
        (277., 131.),
        (292., 180.),
        (307., 241.),
        (320., 316.),
        (325., 369.),
        (325., 409.),
        (320., 445.),
        (314., 461.),
        (305., 472.),
        (293., 479.),
        (277., 480.),
        (254., 477.),
        (233., 469.),
        (212., 455.),
        (189., 434.),
        (158., 401.),
        (136., 380.),
        (120., 369.),
        (97., 359.),
        (69., 352.),
        (30., 348.),
        (0., 347.),
    ];
    let outline: Vec<_> = half
        .iter()
        .map(|&(x, y)| pos2(338. + x, y))
        .chain(
            half[1..half.len() - 1]
                .iter()
                .rev()
                .map(|&(x, y)| pos2(338. - x, y)),
        )
        .collect();
    face(pos2(338., 180.), &outline, Vec2::ZERO);
    let mark = |pos: Pos2, r: f32| {
        p.circle(
            pos,
            r * s,
            Color32::from_rgba_unmultiplied(30, 214, 154, 130),
            Stroke::new(3. * s, Color32::from_rgb(0, 121, 90)),
        );
    };
    if let Some(g) = input {
        for (x, y, dx, dy, down) in [
            (155., 121., g.lx, g.ly, g.l3),
            (426., 228., g.rx, g.ry, g.r3),
        ] {
            let offset = vec2(dx as f32 - 128., dy as f32 - 127.) * (s * 0.176);
            if offset.length() > 0.5 {
                p.circle_filled(at(x, y), 47. * s, Color32::from_gray(93));
                p.circle_filled(at(x, y), 42. * s, Color32::from_gray(52));
                let edge: Vec<_> = (0..64)
                    .map(|i| {
                        pos2(x, y) + Vec2::angled(i as f32 * std::f32::consts::TAU / 64.) * 44.
                    })
                    .collect();
                face(pos2(x, y), &edge, offset);
            }
            if down {
                mark(at(x, y) + offset, 44.);
            }
        }
        for (x, y, down) in [
            (520., 78., g.y),
            (473., 124., g.x),
            (568., 124., g.b),
            (521., 172., g.a),
        ] {
            if down {
                mark(at(x, y), 24.);
            }
        }
        for (x, down) in [(273., g.back), (403., g.start)] {
            if down {
                p.rect_filled(
                    Rect::from_center_size(at(x, 107.), vec2(34., 20.) * s),
                    4,
                    READY,
                );
            }
        }
        for (dir, dx, dy) in [(0, 0., -1.), (2, 1., 0.), (4, 0., 1.), (6, -1., 0.)] {
            if g.hat < 8 && matches!((g.hat + 8 - dir) % 8, 0 | 1 | 7) {
                mark(at(241. + dx * 32., 225. + dy * 32.), 14.);
            }
        }
    }
    for (x, name, bump, value, down) in [
        (
            155.,
            "LT",
            "LB",
            input.map(|g| g.lt),
            input.is_some_and(|g| g.lb),
        ),
        (
            521.,
            "RT",
            "RB",
            input.map(|g| g.rt),
            input.is_some_and(|g| g.rb),
        ),
    ] {
        let bar = Rect::from_center_size(at(x, -36.), vec2(195., 36.) * s);
        p.rect_filled(bar, 6, BACKGROUND);
        let text = if let Some(v) = value {
            let f = v as f32 / 255.;
            if v > 0 {
                p.rect_filled(
                    Rect::from_min_size(bar.min, vec2(bar.width() * f, bar.height())),
                    5,
                    Color32::from_rgb(27, 115, 103),
                );
            }
            format!("{name}   {:.0}%", f * 100.)
        } else {
            name.into()
        };
        let font = FontId::proportional(21. * s);
        p.text(
            bar.center(),
            Align2::CENTER_CENTER,
            text,
            font.clone(),
            TEXT,
        );
        p.rect_filled(
            Rect::from_center_size(at(x, 2.), vec2(104., 27.) * s),
            5,
            if down { READY } else { OUTLINE },
        );
        p.text(
            at(x, 2.),
            Align2::CENTER_CENTER,
            bump,
            font,
            if down { BACKGROUND } else { TEXT },
        );
    }
}

#[test]
fn gc30_card_fits_dashboard() {
    for width in [440., 720., 1080.] {
        let ctx = Context::default();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 480.))),
                ..Default::default()
            },
            |ui| {
                card(ui);
                assert!(ui.min_rect().width() <= width + 1.);
            },
        );
        output.textures_delta.clear();
    }
}
