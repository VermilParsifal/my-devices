use super::*;

const STEEL: Color32 = Color32::from_rgb(87, 111, 134);
const SHELL: Color32 = Color32::from_rgb(49, 67, 85);
const EDGE: Color32 = Color32::from_rgb(33, 47, 62);
const DARK: Color32 = Color32::from_rgb(10, 18, 28);
const RED: Color32 = Color32::from_rgb(255, 134, 131);

struct Canvas {
    p: Painter,
    origin: Pos2,
    s: f32,
}
impl Canvas {
    fn new(ui: &mut Ui, h: f32) -> Self {
        let w = ui.available_width();
        let s = (w / 390.).min(1.1);
        let (rect, _) = ui.allocate_exact_size(vec2(w, h * s), Sense::hover());
        Self {
            p: ui.painter().clone(),
            origin: rect.center_top(),
            s,
        }
    }
    fn at(&self, x: f32, y: f32) -> Pos2 {
        self.origin + vec2(x, y) * self.s
    }
    fn body(&self, x: f32, y: f32, w: f32, h: f32, r: f32, color: Color32) {
        self.p.rect_filled(
            Rect::from_center_size(self.at(x, y), vec2(w, h) * self.s),
            (r * self.s).round() as u8,
            color,
        );
    }
    fn disk(&self, x: f32, y: f32, r: f32, c: Color32) {
        self.p.circle_filled(self.at(x, y), r * self.s, c);
    }
    fn path(&self, pts: impl Iterator<Item = (f32, f32)>, w: f32, c: Color32) {
        self.p.add(egui::Shape::line(
            pts.map(|(x, y)| self.at(x, y)).collect(),
            Stroke::new(w * self.s, c),
        ));
    }
    fn label(&self, x: f32, y: f32, t: &str, size: f32, c: Color32) {
        self.p.text(
            self.at(x, y),
            Align2::CENTER_CENTER,
            t,
            FontId::proportional(size * self.s),
            c,
        );
    }
}
fn level(peak: f32) -> f32 {
    ((20. * peak.max(0.000001).log10() + 60.) / 60.).clamp(0., 1.)
}
pub(super) fn mic(ui: &mut Ui, reading: Option<microphone::Reading>) {
    ui.heading("Входной сигнал");
    let peak = reading.filter(|r| !r.muted).and_then(|r| r.peak);
    let value = peak.unwrap_or(0.);
    let fraction = level(value);
    let c = Canvas::new(ui, 364.);
    // Pivoting metal yoke and base.
    c.body(0., 339., 206., 19., 9., DARK);
    c.body(0., 334., 198., 12., 6., STEEL);
    c.body(0., 336., 194., 10., 5., SHELL);
    c.body(0., 307., 29., 49., 7., STEEL);
    c.body(0., 307., 21., 49., 6., EDGE);
    for (width, color) in [(15., DARK), (12., STEEL), (8., SHELL)] {
        c.path(
            [
                (-86., 179.),
                (-86., 268.),
                (-83., 282.),
                (-75., 289.),
                (-63., 292.),
                (63., 292.),
                (75., 289.),
                (83., 282.),
                (86., 268.),
                (86., 179.),
            ]
            .into_iter(),
            width,
            color,
        );
    }
    for side in [-1., 1.] {
        c.body(side * 79., 185., 53., 26., 6., DARK);
        c.body(side * 95., 185., 16., 36., 5., STEEL);
        c.body(side * 95., 185., 12., 31., 4., SHELL);
    }
    c.body(0., 145., 132., 258., 39., STEEL);
    c.body(0., 145., 128., 255., 38., SHELL);
    c.body(0., 143., 112., 248., 33., EDGE);
    c.body(0., 103., 120., 164., 34., DARK);
    // Rows run from the bottom of the grille up to the capsule.
    for row in 0..24 {
        let y = 176. - row as f32 * 6.2;
        let n = if row == 0 || row == 23 {
            6
        } else if row < 3 || row > 20 {
            8
        } else {
            9
        };
        let color = if row as f32 >= fraction * 24. {
            OUTLINE
        } else if row >= 22 {
            RED
        } else if row >= 19 {
            SUN
        } else {
            READY
        };
        for col in -n..=n {
            c.body(col as f32 * 5.6, y, 4., 3.8, 1.5, color);
        }
    }
    c.body(
        0.,
        191.,
        128.,
        4.,
        2.,
        if reading.is_some_and(|r| r.muted) {
            RED
        } else if reading.is_some() {
            READY
        } else {
            OUTLINE
        },
    );
    c.disk(0., 222., 20., DARK);
    c.disk(0., 222., 17., STEEL);
    c.disk(0., 222., 15., SHELL);
    if let Some(r) = reading {
        let a = (r.percent as f32 / 100. - 0.5) * 4.6;
        c.path(
            [
                (a.sin() * 9., 222. - a.cos() * 9.),
                (a.sin() * 14., 222. - a.cos() * 14.),
            ]
            .into_iter(),
            2.,
            SUN,
        );
    }
    c.label(0., 256., "F I F I N E", 10., MUTED);
    for (y, t) in [
        (32., "0"),
        (61., "−12"),
        (90., "−24"),
        (119., "−36"),
        (148., "−48"),
        (177., "−60"),
    ] {
        c.body(79., y, 14., 1., 0., STEEL);
        c.label(107., y, t, 11., MUTED);
    }
    let text = if reading.is_some_and(|r| r.muted) {
        "Звук выключен".into()
    } else if peak.is_none() {
        "Нет данных об уровне".into()
    } else if value <= 0. {
        "Тишина".into()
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
        ui.small("Пиковый уровень Windows · без записи звука");
    });
}

pub(super) fn headset(ui: &mut Ui, battery: Option<crate::battery::Battery>, muted: Option<bool>) {
    ui.heading("Состояние гарнитуры");
    let c = Canvas::new(ui, 334.);
    let arch = |radius: f32| {
        (0..=72).map(move |i| {
            let a = i as f32 * std::f32::consts::PI / 72.;
            (radius * a.cos(), 166. - radius * a.sin())
        })
    };
    c.path(arch(134.), 32., DARK);
    c.path(arch(135.), 27., STEEL);
    c.path(arch(135.), 24., SHELL);
    c.path(arch(139.), 8., Color32::from_rgb(63, 84, 105));
    c.path(arch(117.).skip(12).take(49), 18., DARK);
    c.path(arch(117.).skip(12).take(49), 12., EDGE);
    for side in [-1., 1.] {
        let x = side * 134.;
        c.body(x, 154., 36., 50., 9., DARK);
        c.body(x, 150., 32., 39., 7., SHELL);
        c.label(x, 149., if side < 0. { "L" } else { "R" }, 13., TEXT);
        c.body(x, 187., 13., 33., 3., STEEL);
        let inner = side * 85.;
        c.body(inner, 233., 55., 135., 26., DARK);
        c.body(inner, 232., 48., 129., 22., OUTLINE);
        c.body(inner, 232., 39., 123., 19., EDGE);
        c.body(side * 76., 232., 16., 103., 8., DARK);
        for n in 0..15 {
            c.body(side * 95., 183. + n as f32 * 7., 7., 1., 0., STEEL);
        }
        c.body(side * 126., 233., 56., 129., 27., STEEL);
        c.body(side * 127., 233., 51., 126., 25., SHELL);
        c.body(side * 139., 232., 38., 107., 18., EDGE);
        c.body(side * 140., 232., 32., 100., 16., DARK);
        c.body(side * 141., 232., 28., 94., 14., SHELL);
        c.disk(side * 141., 228., 11., EDGE);
        c.label(side * 141., 228., "H", 14., MUTED);
        c.body(
            side * 114.,
            232.,
            3.,
            84.,
            1.,
            match muted {
                Some(true) => SUN,
                Some(false) => READY,
                None => OUTLINE,
            },
        );
    }
    c.path(
        [
            (-143., 257.),
            (-146., 279.),
            (-137., 299.),
            (-117., 311.),
            (-67., 316.),
        ]
        .into_iter(),
        9.,
        DARK,
    );
    c.path(
        [
            (-143., 257.),
            (-146., 279.),
            (-137., 299.),
            (-117., 311.),
            (-67., 316.),
        ]
        .into_iter(),
        4.,
        STEEL,
    );
    c.body(-57., 316., 39., 16., 8., DARK);
    c.label(0., 133., "H A T O R", 13., MUTED);
    let color = if battery.is_some_and(|b| b.percent <= 20) {
        SUN
    } else {
        READY
    };
    c.label(
        0.,
        166.,
        &battery.map_or("—".into(), |b| format!("{}%", b.percent)),
        24.,
        color,
    );
    for i in 0..10 {
        c.body(
            -36. + 8. * i as f32,
            190.,
            6.,
            9.,
            2.,
            if battery.is_some_and(|b| b.percent > i * 10) {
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
        mic(ui, None);
        headset(ui, None, None);
    });
    output.textures_delta.clear();
}
