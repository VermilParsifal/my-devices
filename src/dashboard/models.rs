use super::*;
const RED: Color32 = Color32::from_rgb(255, 134, 131);
pub(super) fn artwork(ui: &mut Ui, name: &'static str, bytes: &'static [u8]) -> (Pos2, f32) {
    let texture = device_texture(ui, name, bytes);
    let w = ui.available_width();
    let scale = (w / 480.).min(1.08);
    let resolution = texture.resolution_vec2();
    let size = resolution * (480. * scale / resolution.x);
    let (area, _) = ui.allocate_exact_size(vec2(w, size.y), Sense::hover());
    let rect = Rect::from_center_size(area.center(), size);
    ui.painter().image(
        texture.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        Color32::WHITE,
    );
    (rect.min, scale)
}
pub(super) fn device_texture(
    ui: &Ui,
    name: &'static str,
    bytes: &'static [u8],
) -> egui::TextureHandle {
    let id = egui::Id::unique(("device-art", name));
    ui.ctx()
        .data_mut(|d| d.get_temp::<egui::TextureHandle>(id))
        .unwrap_or_else(|| {
            let img = image::load_from_memory(bytes)
                .expect("embedded device PNG")
                .into_rgba8();
            let pixels = egui::ColorImage::from_rgba_unmultiplied(
                [img.width() as usize, img.height() as usize],
                img.as_raw(),
            );
            let tex = ui.ctx().load_texture(name, pixels, Default::default());
            ui.ctx().data_mut(|d| d.insert_temp(id, tex.clone()));
            tex
        })
}
fn level(peak: f32) -> f32 {
    ((20. * peak.max(0.000001).log10() + 60.) / 60.).clamp(0., 1.)
}
pub(super) fn mic(ui: &mut Ui, reading: Option<microphone::Reading>, checking: bool) {
    ui.heading("Входной сигнал");
    let peak = reading.filter(|r| !r.muted).and_then(|r| r.peak);
    let value = peak.unwrap_or(0.);
    let fraction = level(value);
    let (origin, scale) = artwork(ui, "Q6T", include_bytes!("../../assets/mic.png"));
    let at = |x: f32, y: f32| origin + vec2(x, y) * scale;
    let p = ui.painter();
    for row in 0..39 {
        let y = 243. - row as f32 * 5.;
        let lit = fraction * 39. > row as f32;
        let color = if !lit {
            OUTLINE
        } else if row >= 37 {
            RED
        } else if row >= 31 {
            SUN
        } else {
            READY
        };
        for col in -12..=12 {
            p.circle_filled(at(240. + col as f32 * 5., y), 1.68 * scale, color);
        }
    }
    for n in 0..=5 {
        let y = 53. + 38. * n as f32;
        p.line_segment([at(331., y), at(344., y)], Stroke::new(1., MUTED));
        p.text(
            at(351., y),
            Align2::LEFT_CENTER,
            -12 * n,
            FontId::proportional(12. * scale),
            MUTED,
        );
    }
    p.rect_filled(
        Rect::from_center_size(at(240., 30.), vec2(28., 4.) * scale),
        2,
        match reading {
            Some(r) if r.muted => RED,
            Some(_) => READY,
            None => OUTLINE,
        },
    );
    p.text(
        at(240., 291.),
        Align2::CENTER_CENTER,
        "F I F I N E",
        FontId::proportional(10. * scale),
        TEXT,
    );
    let text = if reading.is_some_and(|r| r.muted) {
        "Звук выключен".into()
    } else if peak.is_none() {
        "Нет данных об уровне".into()
    } else if value <= 0. {
        if checking {
            "Тишина"
        } else {
            "Нет активного сигнала"
        }
        .into()
    } else {
        format!("{:.1} dBFS", 20. * value.log10())
    };
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(text).size(18.).color(if fraction > 0.95 {
            RED
        } else if fraction > 0. {
            READY
        } else {
            MUTED
        }));
        ui.small(if checking {
            "Прослушивание в HATOR"
        } else {
            "Пиковый уровень Windows"
        });
    });
}

pub(super) fn headset(ui: &mut Ui, battery: Option<crate::battery::Battery>, muted: Option<bool>) {
    ui.heading("Состояние гарнитуры");
    let (origin, scale) = artwork(
        ui,
        "Hyperpunk",
        include_bytes!("../../assets/headphones.png"),
    );
    let p = ui.painter();
    let at = |x: f32, y: f32| origin + vec2(x, y) * scale;
    let color = if battery.is_some_and(|b| b.percent <= 20) {
        SUN
    } else {
        READY
    };
    p.text(
        at(228., 126.),
        Align2::CENTER_CENTER,
        battery.map_or("—".into(), |b| format!("{}%", b.percent)),
        FontId::proportional(23. * scale),
        color,
    );
    for i in 0..10 {
        p.rect_filled(
            Rect::from_center_size(at(192. + 8. * i as f32, 150.), vec2(6., 8.) * scale),
            2,
            if battery.is_some_and(|b| b.percent > 10 * i) {
                color
            } else {
                OUTLINE
            },
        );
    }
    ui.vertical_centered(|ui| {
        ui.label(match muted {
            Some(true) => "Звук выключен",
            Some(false) => "Звук включён",
            None => "Нет данных о звуке",
        });
        ui.colored_label(
            MUTED,
            if battery.is_some_and(|b| b.charging) {
                "Идёт зарядка"
            } else {
                "Заряд по Bluetooth LE"
            },
        );
    });
}

#[test]
fn meter_and_models() {
    assert_eq!(level(0.), 0.);
    assert_eq!(level(1.), 1.);
    assert!((level(0.03162278) - 0.5).abs() < 0.001);
    let ctx = Context::default();
    let mut output = ctx.run_ui(Default::default(), |ui| {
        mic(ui, None, false);
        headset(ui, None, None);
    });
    output.textures_delta.clear();
}
