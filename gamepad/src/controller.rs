use crate::{hid::RawState, motors::Motor};
use egui::{
    vec2, Align2, Color32 as Color, FontId, Mesh, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui,
    Vec2,
};

const INK: Color = Color::from_rgb(11, 19, 29);
const EDGE: Color = Color::from_rgb(88, 109, 128);
const PAPER: Color = Color::from_rgb(227, 237, 246);
const MINT: Color = Color::from_rgb(118, 234, 190);
const GOLD: Color = Color::from_rgb(255, 199, 108);
const SLATE: Color = Color::from_rgb(40, 54, 71);

struct Canvas<'a> {
    p: &'a Painter,
    origin: Pos2,
    k: f32,
}
impl Canvas<'_> {
    fn at(&self, x: f32, y: f32) -> Pos2 {
        self.origin + vec2(x, y) * self.k
    }
    fn label(&self, x: f32, y: f32, text: &str, size: f32, color: Color) {
        self.p.text(
            self.at(x, y),
            Align2::CENTER_CENTER,
            text,
            FontId::proportional(size * self.k),
            color,
        );
    }
    fn line(&self, x: f32, y: f32, x2: f32, y2: f32, weight: f32, c: Color) {
        self.p.line_segment(
            [self.at(x, y), self.at(x2, y2)],
            Stroke::new(weight * self.k, c),
        );
    }
    fn disk(&self, x: f32, y: f32, r: f32, fill: Color, edge: Color) {
        self.p
            .circle(self.at(x, y), r * self.k, fill, Stroke::new(self.k, edge));
    }
    fn pill(&self, x: f32, y: f32, w: f32, h: f32, fill: Color) {
        self.p.rect_filled(
            Rect::from_center_size(self.at(x, y), vec2(w, h) * self.k),
            (h * 0.36 * self.k) as u8,
            fill,
        );
    }
    fn key(&self, x: f32, y: f32, r: f32, text: &str, pressed: bool, color: Color) {
        self.disk(x, y + 2., r + 2., INK, EDGE);
        if pressed {
            self.disk(x, y, r + 5., color.gamma_multiply(0.19), color);
        }
        self.disk(
            x,
            y,
            r,
            if pressed { color } else { SLATE },
            if pressed { PAPER } else { EDGE },
        );
        self.label(x, y, text, r * 0.99, if pressed { INK } else { color });
    }
    fn stick(&self, x: f32, y: f32, ax: u8, ay: u8, down: bool) {
        self.disk(x, y, 41., INK, EDGE);
        self.disk(x, y, 37., SLATE, Color::from_rgb(19, 28, 38));
        self.disk(
            x,
            y,
            34.,
            INK,
            if down { GOLD } else { MINT.gamma_multiply(0.7) },
        );
        let v = vec2(ax as f32 - 127.5, ay as f32 - 127.5) / 127.5;
        let offset = v / v.length().max(1.) * 13.;
        let (x, y) = (x + offset.x, y + offset.y);
        self.disk(x, y + 2., 26., INK, INK);
        self.disk(x, y, 25., SLATE, if down { GOLD } else { EDGE });
        self.disk(
            x,
            y,
            21.,
            if down {
                GOLD
            } else {
                Color::from_rgb(28, 40, 54)
            },
            EDGE,
        );
        for i in 0..28 {
            let unit = Vec2::angled(i as f32 * std::f32::consts::TAU / 28.);
            self.line(
                x + unit.x * 22.,
                y + unit.y * 22.,
                x + unit.x * 24.,
                y + unit.y * 24.,
                1.,
                EDGE,
            );
        }
    }

    fn shoulder(&self, x: f32, left: bool, trigger: u8, bumper: bool, value: &str) {
        self.pill(x, 36., 84., 48., INK);
        self.label(
            x,
            20.,
            &format!("{}   {value}", if left { "LT" } else { "RT" }),
            13.,
            if trigger > 0 { MINT } else { PAPER },
        );
        self.pill(x, 32., 68., 4., EDGE);
        let bar = 68. * trigger as f32 / 255.;
        if bar > 0. {
            self.pill(x - 34. + bar / 2., 32., bar, 4., MINT);
        }
        self.pill(x, 49., 105., 20., if bumper { MINT } else { SLATE });
        self.label(
            x,
            48.,
            if left { "LB" } else { "RB" },
            12.,
            if bumper { INK } else { PAPER },
        );
    }
    fn face_buttons(&self, s: &RawState) {
        for (x, y, label, on, color) in [
            (399., 92., "Y", s.y, GOLD),
            (429., 122., "B", s.b, Color::from_rgb(255, 135, 141)),
            (399., 152., "A", s.a, MINT),
            (369., 122., "X", s.x, Color::from_rgb(126, 192, 255)),
        ] {
            self.key(x, y, 13., label, on, color);
        }
        self.disk(209., 192., 38., SLATE, EDGE);
        for dir in 0..4u8 {
            let v = [vec2(0., -1.), vec2(1., 0.), vec2(0., 1.), vec2(-1., 0.)][dir as usize];
            let on = s.hat < 8 && matches!((s.hat + 8 - dir * 2) % 8, 0 | 1 | 7);
            let xy = vec2(209., 192.) + v * 20.;
            self.pill(
                xy.x,
                xy.y,
                19. + v.x.abs() * 5.,
                19. + v.y.abs() * 5.,
                if on { MINT } else { INK },
            );
            let a = xy + v * 4.;
            for sign in [-1., 1.] {
                let b = xy - v + v.rot90() * 4. * sign;
                self.line(a.x, a.y, b.x, b.y, 1.4, if on { INK } else { EDGE });
            }
        }
        self.pill(209., 192., 20., 20., INK);
    }
    fn shell_mesh(&self, sign: f32, rows: &[(f32, f32, f32)], split: usize) {
        let mut mesh = Mesh::default();
        let mut outside = Vec::new();
        let mut inside = Vec::new();
        for (i, (y, a, b)) in rows.iter().copied().enumerate() {
            let x = |v: f32| 270. + sign * v;
            outside.push(self.at(x(b), y));
            inside.push(self.at(x(a), y));
            let light = 1. - (y - 55.) / 550.;
            for (j, (t, tint)) in [
                (0., 0.88),
                (0.32, 1.),
                (0.75, 1.13),
                (0.95, 0.91),
                (1., 0.64),
            ]
            .into_iter()
            .enumerate()
            {
                mesh.colored_vertex(
                    self.at(x(a + (b - a) * t), y),
                    Color::from_rgb(67, 85, 105).gamma_multiply(light * tint),
                );
                if i > 0 && j > 0 {
                    let n = (5 * i + j) as u32;
                    mesh.add_triangle(n - 6, n - 5, n);
                    mesh.add_triangle(n - 6, n, n - 1);
                }
            }
        }
        self.p.add(Shape::mesh(mesh));
        outside.extend(inside[split..].iter().rev().copied());
        self.p
            .add(Shape::line(outside, Stroke::new(1.3 * self.k, EDGE)));
        self.line(
            270. + sign * rows[0].1,
            rows[0].0,
            270. + sign * rows[0].2,
            rows[0].0,
            1.4,
            EDGE,
        );
    }

    fn gc30_shell(&self, sign: f32) {
        let rows = [
            (56., 111., 134.),
            (58., 98., 148.),
            (63., 86., 160.),
            (71., 66., 171.),
            (74., 45., 175.),
            (75., 0., 176.),
            (91., 0., 184.),
            (120., 0., 195.),
            (153., 0., 205.),
            (195., 0., 215.),
            (235., 0., 221.),
            (265., 0., 224.),
            (268., 32., 224.),
            (274., 62., 224.),
            (283., 81., 224.),
            (296., 97., 224.),
            (320., 121., 222.),
            (343., 146., 218.),
            (355., 164., 212.),
            (361., 179., 204.),
            (362., 188., 197.),
        ];
        self.shell_mesh(sign, &rows, 11);
        let edge = rows[..6]
            .iter()
            .map(|&(y, x, _)| self.at(270. + sign * x, y))
            .collect();
        self.p
            .add(Shape::line(edge, Stroke::new(1.3 * self.k, EDGE)));
        let seam = [
            (160., 140.),
            (172., 171.),
            (185., 222.),
            (190., 274.),
            (190., 310.),
        ];
        self.p.add(Shape::line(
            seam.map(|(x, y)| self.at(270. + sign * x, y)).to_vec(),
            Stroke::new(self.k, EDGE),
        ));
    }
    // Cross sections from the shoulder to the base of each grip. The inner
    // contour separates into two handles below the central faceplate.
    fn shell(&self, sign: f32) {
        let rows = [
            (55., 0., 125.),
            (56., 0., 143.),
            (60., 0., 160.),
            (67., 0., 174.),
            (78., 0., 185.),
            (93., 0., 194.),
            (115., 0., 201.),
            (147., 0., 209.),
            (184., 0., 216.),
            (222., 0., 221.),
            (238., 0., 222.),
            (240., 70., 222.),
            (244., 92., 222.),
            (252., 105., 222.),
            (270., 118., 221.),
            (289., 131., 219.),
            (302., 143., 215.),
            (310., 154., 208.),
            (315., 166., 198.),
            (317., 178., 187.),
        ];
        self.shell_mesh(sign, &rows, 10);
        let seam = [
            (197., 107.),
            (183., 166.),
            (155., 207.),
            (131., 229.),
            (114., 263.),
        ];
        self.p.add(Shape::line(
            seam.map(|(x, y)| self.at(270. + sign * x, y)).to_vec(),
            Stroke::new(1.3 * self.k, INK),
        ));
        for i in 0..9 {
            for j in 0..6 {
                let x = 152. + j as f32 * 9. + (i % 2) as f32 * 4.;
                let y = 214. + i as f32 * 9.;
                if x + y * 0.6 > 294. {
                    self.p.circle_filled(
                        self.at(270. + sign * x, y),
                        1.1 * self.k,
                        EDGE.gamma_multiply(0.56),
                    );
                }
            }
        }
    }
}

pub fn draw(ui: &mut Ui, s: &RawState, motor: Option<Motor>) {
    let width = ui.available_width();
    let k = (width / 540.).min(1.25);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 332. * k), Sense::hover());
    let c = Canvas {
        p: ui.painter(),
        origin: rect.center_top() - vec2(270. * k, 0.),
        k,
    };
    for (sign, trigger, bumper, extra, paddle) in
        [(-1., s.lt, s.lb, s.l4, s.pl), (1., s.rt, s.rb, s.r4, s.pr)]
    {
        let left = sign < 0.;
        let x = 270. + sign * 130.;
        c.shoulder(x, left, trigger, bumper, &trigger.to_string());
        c.shell(sign);
        let active = matches!(motor, Some(Motor::Both))
            || motor == Some(if left { Motor::Left } else { Motor::Right });
        if active {
            for i in 0..3 {
                c.disk(
                    270. + sign * 173.,
                    263.,
                    12. + 8. * i as f32,
                    Color::TRANSPARENT,
                    GOLD,
                );
            }
        }
        for (y, on, txt, tx, ty) in [
            (85., extra, if left { "L4" } else { "R4" }, 169., 58.),
            (205., paddle, if left { "PL" } else { "PR" }, 185., 205.),
        ] {
            let x = 270. + sign * 244.;
            c.line(
                x - sign * 18.,
                y,
                270. + sign * tx,
                ty,
                1.4,
                if on { MINT } else { EDGE },
            );
            c.pill(x, y, 37., 23., if on { MINT } else { SLATE });
            c.label(x, y, txt, 13., if on { INK } else { PAPER });
        }
    }
    c.stick(141., 122., s.lx, s.ly, s.l3);
    c.stick(331., 192., s.rx, s.ry, s.r3);
    c.key(270., 89., 16., "", s.guide, GOLD);
    let ink = if s.guide { INK } else { GOLD };
    for (a, b, x, y) in [
        (262., 89., 270., 82.),
        (270., 82., 278., 89.),
        (265., 87., 265., 95.),
        (275., 87., 275., 95.),
        (265., 95., 275., 95.),
    ] {
        c.line(a, b, x, y, 1.8, ink);
    }
    c.disk(249., 112., 7., SLATE, EDGE);
    c.disk(291., 112., 7., SLATE, EDGE);
    for i in 0..5 {
        let point = |n: usize| {
            vec2(291., 112.)
                + Vec2::angled(n as f32 * std::f32::consts::TAU / 5. - std::f32::consts::FRAC_PI_2)
                    * 4.
        };
        let (a, b) = (point(i), point(i + 2));
        c.line(a.x, a.y, b.x, b.y, 1., PAPER);
    }
    for (x, y, dx, dy) in [
        (246., 109., 6., 0.),
        (252., 109., 0., 6.),
        (252., 115., -6., 0.),
        (246., 115., 0., -6.),
    ] {
        c.line(x, y, x + dx, y + dy, 1., PAPER);
    }
    c.key(222., 115., 10., "−", s.back, PAPER);
    c.key(318., 115., 10., "≡", s.start, PAPER);
    c.label(270., 137., "8BitDo", 15., PAPER);
    for i in 0..4 {
        c.pill(259.5 + i as f32 * 7., 155., 4., 4., EDGE);
    }
    c.face_buttons(s);
}

pub fn draw_gc30(p: &Painter, rect: Rect, input: Option<RawState>) {
    let k = rect.height() / 374.;
    let c = Canvas {
        p,
        origin: rect.center_top() - vec2(270. * k, 0.),
        k,
    };
    let s = input.unwrap_or(RawState {
        lx: 128,
        ly: 127,
        rx: 128,
        ry: 127,
        hat: 8,
        ..Default::default()
    });
    for (sign, v, b) in [(-1., s.lt, s.lb), (1., s.rt, s.rb)] {
        let text = if input.is_some() {
            format!("{:.0}%", v as f32 * 100. / 255.)
        } else {
            "—".into()
        };
        c.shoulder(270. + sign * 130., sign < 0., v, b, &text);
        c.gc30_shell(sign);
    }
    c.stick(141., 122., s.lx, s.ly, s.l3);
    c.stick(331., 192., s.rx, s.ry, s.r3);
    c.face_buttons(&s);
    for (x, text, down) in [(224., "BACK", s.back), (316., "START", s.start)] {
        c.pill(x, 112., 26., 13., if down { MINT } else { INK });
        c.line(
            x - 7.,
            112.,
            x + 7.,
            112.,
            2.,
            if down { INK } else { PAPER },
        );
        c.label(x, 129., text, 10., if down { MINT } else { PAPER });
    }
    let shield = [
        (270., 96.),
        (287., 102.),
        (285., 118.),
        (279., 127.),
        (270., 133.),
        (261., 127.),
        (255., 118.),
        (253., 102.),
    ];
    let shape = |r: f32| {
        shield
            .map(|(x, y)| c.at(270. + (x - 270.) * r, 114. + (y - 114.) * r))
            .to_vec()
    };
    if s.guide {
        p.add(Shape::convex_polygon(
            shape(1.27),
            GOLD.gamma_multiply(0.24),
            Stroke::new(k, GOLD),
        ));
    }
    p.add(Shape::convex_polygon(
        shape(1.),
        if s.guide { GOLD } else { INK },
        Stroke::new(1.6 * k, if s.guide { PAPER } else { EDGE }),
    ));
    c.label(270., 113., "msi", 14., if s.guide { INK } else { GOLD });
    for i in 0..4 {
        c.pill(
            270.,
            158. + 12. * i as f32,
            4.,
            7.,
            Color::from_rgb(222, 104, 111),
        );
    }
    c.pill(270., 249., 98., 22., INK);
    c.label(270., 249., "GC30 V2", 13., PAPER);
}
