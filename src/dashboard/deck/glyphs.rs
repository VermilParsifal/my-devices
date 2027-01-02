const ICONS: [&str; 9] = [
    "screen-one",
    "screen-many",
    "cursor-center",
    "tv-lock",
    "wave-left",
    "wave-right",
    "buds-left",
    "buds-right",
    "buds-pair",
];
pub(super) fn custom(id: &str) -> bool {
    ICONS.contains(&id)
}

fn shape(id: &str, x: f32, y: f32) -> bool {
    if matches!(
        id,
        "cursor-center" | "tv-lock" | "screen-one" | "screen-many"
    ) {
        let line = |ax: f32, ay: f32, bx: f32, by: f32, r: f32| {
            let u = bx - ax;
            let v = by - ay;
            let t = (((x - ax) * u + (y - ay) * v) / (u * u + v * v)).clamp(0., 1.);
            (x - ax - t * u).hypot(y - ay - t * v) < r
        };
        let rect = |cx: f32, cy: f32, w: f32, h: f32, r: f32| {
            let a = (x - cx).abs() - w / 2. + r;
            let b = (y - cy).abs() - h / 2. + r;
            a.max(0.).hypot(b.max(0.)) + a.max(b).min(0.) - r
        };
        if id == "screen-one" {
            return rect(42., 38., 60., 38., 4.).abs() < 2.
                || line(25., 57., 19., 65., 2.)
                || line(59., 57., 65., 65., 2.)
                || line(22., 37., 32., 27., 1.7)
                || line(30., 39., 36., 33., 1.7);
        }
        if id == "screen-many" {
            let front = rect(42., 45., 42., 28., 3.);
            return front.abs() < 1.9
                || line(42., 59., 42., 67., 2.)
                || line(32., 68., 52., 68., 2.)
                || (front > 5.
                    && (rect(24., 31., 32., 25., 3.).abs() < 1.8
                        || rect(60., 31., 32., 25., 3.).abs() < 1.8));
        }
        if id == "cursor-center" {
            let arrow = [
                (37., 26.),
                (55., 40.),
                (47., 41.),
                (52., 50.),
                (47., 53.),
                (42., 44.),
                (37., 50.),
            ];
            let mut inside = false;
            for (i, &(a, b)) in arrow.iter().enumerate() {
                let (c, d) = arrow[(i + 1) % arrow.len()];
                if (b > y) != (d > y) && x < (c - a) * (y - b) / (d - b) + a {
                    inside = !inside;
                }
            }
            return inside
                || rect(42., 37., 57., 41., 5.).abs() < 1.85
                || line(42., 58., 42., 66., 2.)
                || line(30., 67., 54., 67., 2.);
        }
        // Thin widescreen panel on splayed feet. Knock out the bezel behind the padlock.
        let body = rect(61., 59., 25., 20., 4.);
        let shackle = rect(61., 49., 15., 22., 7.);
        let hole = (x - 61.).hypot(y - 57.) < 3.1 || line(61., 57., 61., 63., 1.6);
        if body < 0. {
            return !hole;
        }
        if y < 51. && shackle.abs() < 1.9 {
            return true;
        }
        if body < 4. || shackle < 5. {
            return false;
        }
        return rect(40., 36., 60., 38., 4.).abs() < 1.9
            || line(23., 55., 17., 63., 2.)
            || line(57., 55., 63., 63., 2.)
            || line(20., 34., 28., 26., 1.55)
            || line(27., 36., 32., 31., 1.55);
    }
    if id.starts_with("wave-") {
        let x = if id == "wave-right" { 85. - x } else { x };
        let dy = (y - 42.5).abs();
        return ((x - 12. - dy).abs() < 3. && dy < 14.)
            || [8., 16., 25., 13., 6.]
                .iter()
                .enumerate()
                .any(|(i, h)| (x - 35. - i as f32 * 9.).hypot((dy - h).max(0.)) < 2.35);
    }
    let bud = |cx: f32, right: bool, scale: f32| {
        let x = (x - cx) / scale * if right { -1. } else { 1. };
        let y = (y - 32.) / scale;
        let head = (x / 14.).powi(2) + (y / 13.).powi(2) <= 1.;
        let grille = ((x - 7.) / 3.).powi(2) + (y / 7.).powi(2) <= 1.;
        let stem = (x + 8.).hypot(y - y.clamp(0., 26.)) < 5.;
        (head || stem) && !grille
    };
    if id == "buds-pair" {
        bud(26., false, 1.) || bud(59., true, 1.)
    } else {
        bud(42.5, id == "buds-right", 1.23)
    }
}

pub(super) fn paint(id: &str, img: &mut image::RgbImage, ink: [u8; 3]) {
    static MASKS: std::sync::OnceLock<[image::GrayImage; ICONS.len()]> = std::sync::OnceLock::new();
    let masks = MASKS.get_or_init(|| {
        ICONS.map(|name| {
            let hi = image::GrayImage::from_fn(340, 340, |x, y| {
                image::Luma([
                    if shape(name, (x as f32 + 0.5) / 4., (y as f32 + 0.5) / 4.) {
                        255
                    } else {
                        0
                    },
                ])
            });
            image::imageops::resize(&hi, 85, 85, image::imageops::FilterType::Triangle)
        })
    });
    let mask = &masks[ICONS.iter().position(|v| *v == id).unwrap()];
    for (p, m) in img.pixels_mut().zip(mask.pixels()) {
        let a = m[0] as u16;
        for (v, c) in p.0.iter_mut().zip(ink) {
            *v = ((*v as u16 * (255 - a) + c as u16 * a) / 255) as u8;
        }
    }
}

#[test]
fn cursor_tiles() {
    use super::{Book, Key, render};
    let mut samples = image::RgbImage::new(510, 85);
    for (n, (id, feedback, color)) in [
        ("display_toggle", "one", [255; 3]),
        ("display_toggle", "many", [255; 3]),
        ("cursor_center", "", [255; 3]),
        ("cursor_tv", "", [255; 3]),
        ("cursor_tv", "locked", [255, 35, 46]),
        ("cursor_tv", "free", [36, 255, 113]),
    ]
    .into_iter()
    .enumerate()
    {
        let k = Key {
            action: id.into(),
            underlay: "color121923".into(),
            ..Default::default()
        };
        let img = render::tile(&Book::default(), &k, feedback);
        assert_eq!(img.get_pixel(0, 0).0, [18, 25, 35]);
        assert!(img.pixels().filter(|p| p.0 == color).count() > 180);
        image::imageops::replace(&mut samples, &img, 85 * n as i64, 0);
    }
    if let Some(path) = std::env::var_os("MY_DEVICES_CURSOR_PREVIEW") {
        samples.save(path).unwrap();
    }
}
