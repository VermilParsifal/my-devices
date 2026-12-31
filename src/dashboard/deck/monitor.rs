use super::*;
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Gauge {
    pub style: usize,
    pub low: u32,
    pub high: u32,
    pub cool: [u8; 3],
    pub hot: [u8; 3],
    pub interval: u32,
}
pub fn supports(a: &str) -> bool {
    matches!(
        a,
        "temperature"
            | "cpu"
            | "memory"
            | "Cpu_Clock"
            | "Cpu_Package_Power"
            | "NetWork"
            | "PhysicalDisk"
            | "Gpu_Temperature"
            | "Gpu_Core_Clock"
            | "Gpu_Core_Utility"
            | "Gpu_Memory_Clock"
            | "Gpu_Memory_Utility"
    )
}
pub fn fields(ui: &mut Ui, k: &mut Key) {
    let mut enabled = k.options.gauge.is_some();
    if ui.checkbox(&mut enabled, "Оформление и пороги").changed() {
        let high = match k.action.as_str() {
            "Cpu_Clock" => 5500,
            "Gpu_Core_Clock" => 3000,
            "Gpu_Memory_Clock" => 15000,
            "Cpu_Package_Power" => 120,
            _ => 90,
        };
        k.options.gauge = enabled.then_some(Gauge {
            style: 0,
            low: high / 3,
            high,
            cool: [41, 201, 160],
            hot: [249, 74, 85],
            interval: 5,
        });
    }
    let Some(g) = &mut k.options.gauge else {
        return;
    };
    ui.horizontal_wrapped(|ui| {
        for (i, label) in ["Цвет", "Неон", "Шкала", "Градиент"].iter().enumerate()
        {
            ui.selectable_value(&mut g.style, i, *label);
        }
    });
    if k.action.ends_with("Clock") {
        ui.small("Пороги в МГц");
    }
    ui.horizontal_wrapped(|ui| {
        ui.color_edit_button_srgb(&mut g.cool);
        ui.label("Низкий");
        ui.add(egui::DragValue::new(&mut g.low).range(0..=99999));
        ui.color_edit_button_srgb(&mut g.hot);
        ui.label("Критический");
        ui.add(egui::DragValue::new(&mut g.high).range(g.low.saturating_add(1)..=100000));
    });
    if k.action == "PhysicalDisk" {
        ui.horizontal_wrapped(|ui| {
            ui.label("Интервал смены");
            ui.add(
                egui::DragValue::new(&mut g.interval)
                    .range(1..=300)
                    .suffix(" с"),
            );
        });
    }
}
pub fn paint(img: &mut image::RgbImage, k: &Key, value: &str) {
    let Some(g) = &k.options.gauge else { return };
    let Some(mut n) = value
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .find_map(|v| v.parse::<f32>().ok())
    else {
        return;
    };
    if k.action == "Cpu_Clock" {
        n *= 1000.;
    }
    let ratio = ((n - g.low as f32) / (g.high.saturating_sub(g.low).max(1) as f32)).clamp(0., 1.);
    let fill = (n / if value.ends_with('%') {
        100.
    } else {
        g.high.max(1) as f32
    })
    .clamp(0., 1.);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let edge = x.min(y).min(84 - x).min(84 - y);
        let weight = match g.style {
            1 => {
                if edge == 3 {
                    1.
                } else {
                    0.6 / (1. + edge.abs_diff(3) as f32)
                }
            }
            2 => {
                if y as f32 >= 85. * (1. - fill) {
                    0.55
                } else {
                    0.06
                }
            }
            3 => 0.12 + 0.52 * y as f32 / 84.,
            _ => {
                if edge < 3 {
                    1.
                } else {
                    0.22
                }
            }
        };
        for (i, v) in p.0.iter_mut().enumerate() {
            let c = g.cool[i] as f32 * (1. - ratio) + g.hot[i] as f32 * ratio;
            *v = (*v as f32 * (1. - weight) + c * weight) as u8;
        }
    }
}
