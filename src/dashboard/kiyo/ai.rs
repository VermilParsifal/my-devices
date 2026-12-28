use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Ai {
    pub(super) mode: u32,
    pub(super) quality: u32,
    blur: u32,
    rgb: u32,
    zoom: u32,
    speed: u32,
    light: u32,
    away: u32,
    pub(super) background: cover::Cover,
}

impl Default for Ai {
    fn default() -> Self {
        Self {
            mode: 0,
            quality: 1,
            blur: 50,
            rgb: 0x00b140,
            zoom: 0,
            speed: 40,
            light: 0,
            away: 0,
            background: Default::default(),
        }
    }
}

#[repr(C)]
struct Wire {
    values: [u32; 8],
    id: [u8; 16],
    name: [u16; 260],
    quality: u32,
}
const _: () = assert!(size_of::<Wire>() == 572);
#[repr(C)]
#[derive(Default)]
struct Stats {
    age: u64,
    flags: u32,
    jobs: u32,
    micros: u32,
    zoom: u32,
    mask_pixels: u32,
    removed_pixels: u32,
}
unsafe extern "C" {
    fn kiyo_ai(data: *mut Wire, size: usize, op: i32) -> i32;
    fn kiyo_ai_status(stats: *mut Stats, size: usize) -> i32;
}
impl Ai {
    fn wire(&self) -> Wire {
        let mut w = Wire {
            values: [
                1, self.mode, self.blur, self.rgb, self.zoom, self.speed, self.light, self.away,
            ],
            id: self.background.id,
            name: [0; 260],
            quality: self.quality,
        };
        for (dest, v) in w.name[..259]
            .iter_mut()
            .zip(self.background.name.encode_utf16())
        {
            *dest = v;
        }
        w
    }
    pub(super) fn read() -> Result<Self, String> {
        let mut w = Self::default().wire();
        if unsafe { kiyo_ai(&mut w, size_of::<Wire>(), 0) } < 0 {
            return Err("Не удалось прочитать параметры ИИ".into());
        }
        let [_, mode, blur, rgb, zoom, speed, light, away] = w.values;
        let n = w.name.iter().position(|&v| v == 0).unwrap_or(259);
        Ok(Self {
            mode,
            quality: w.quality,
            blur,
            rgb,
            zoom,
            speed,
            light,
            away,
            background: cover::Cover {
                id: w.id,
                name: String::from_utf16_lossy(&w.name[..n]),
            },
        })
    }
    pub(super) fn persist(&self, validate: bool) -> Result<(), String> {
        if self.mode == 2 && !self.background.available() {
            return Err("Выбери доступную картинку для фона".into());
        }
        let hr = unsafe {
            kiyo_ai(
                &mut self.wire(),
                size_of::<Wire>(),
                if validate { 2 } else { 1 },
            )
        };
        if hr < 0 {
            Err(format!("Ошибка настроек ИИ · 0x{hr:08X}"))
        } else {
            Ok(())
        }
    }
    fn slider(ui: &mut Ui, label: &str, value: &mut u32, max: u32, default: u32, suffix: &str) {
        ui.horizontal(|ui| {
            ui.add_sized([158., 26.], egui::Label::new(label));
            let min_width = ui.spacing().interact_size.x;
            size_slider(ui, false);
            ui.add(egui::Slider::new(value, 0..=max).suffix(suffix));
            ui.spacing_mut().interact_size.x = min_width;
            if reset_button(ui, *value != default, &format!("{default}{suffix}")) {
                *value = default;
            }
        });
    }
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        library: &mut profiles::Library,
        error: &mut Option<String>,
    ) {
        let old = self.clone();
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut stats = Stats::default();
            let state = unsafe { kiyo_ai_status(&mut stats, size_of::<Stats>()) };
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(500));
            ui.horizontal_wrapped(|ui| {
                ui.heading("Фон за человеком");
                match state {
                    1 => ui.colored_label(Color32::from_rgb(137, 215, 179), "CPU · активно"),
                    2 => ui.weak("Загрузка моделей"),
                    3 => ui.colored_label(SUN, "Нет свежих данных"),
                    -2 => ui.colored_label(SUN, "Ошибка модели"),
                    0 => ui.weak("ИИ не запущен"),
                    _ => ui.weak("Статус недоступен"),
                };
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Режим RVM");
                for (level, name, hint) in [
                    (0, "Эко", "384×216 · 1 поток · до 10 масок/с"),
                    (1, "Баланс", "384×216 · 2 потока · до 20 масок/с"),
                    (2, "Качество", "512×288 · 3 потока · до 20 масок/с"),
                ] {
                    ui.selectable_value(&mut self.quality, level, name)
                        .on_hover_text(hint);
                }
            });
            if state == 1 {
                ui.collapsing("Диагностика ИИ", |ui| {
                    let active = |bit: u32| {
                        if stats.flags & bit != 0 {
                            "да"
                        } else {
                            "нет"
                        }
                    };
                    ui.label(format!(
                        "Сегментация · {}    Детектор лица · {}",
                        active(1),
                        active(2)
                    ));
                    let subject = match stats.flags {
                        f if f & 8 != 0 => "Автозаставка",
                        f if f & 256 != 0 => "Видна ладонь",
                        f if f & 512 != 0 => "Видно туловище",
                        f if f & 64 != 0 => "Силуэт удерживается по плечам",
                        f if f & 4 != 0 => "Лицо в кадре",
                        _ => "Поиск лица",
                    };
                    if stats.flags & 128 != 0 {
                        ui.weak("Модель поиска ладони загружена");
                    }
                    ui.label(format!("{subject} · масштаб {}%", stats.zoom));
                    ui.weak(format!(
                        "Обновлений · {}    Последний расчёт · {:.1} мс    Давность · {} мс",
                        stats.jobs,
                        stats.micros as f32 / 1000.,
                        stats.age
                    ));
                });
            }
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.mode, 0, "Исходный");
                ui.selectable_value(&mut self.mode, 1, "Размытие");
                if ui.selectable_label(self.mode == 2, "Картинка").clicked() {
                    if self.background.available() {
                        self.mode = 2;
                    } else {
                        self.pick(error);
                    }
                }
                ui.selectable_value(&mut self.mode, 3, "Цвет");
            });
            match self.mode {
                1 => Self::slider(ui, "Сила размытия", &mut self.blur, 100, 50, "%"),
                2 => {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Заменить").clicked() {
                            self.pick(error);
                        }
                        if ui.button("Убрать").clicked() {
                            self.mode = 0;
                            self.background = Default::default();
                        }
                        ui.label(&self.background.name);
                    });
                }
                3 => {
                    ui.horizontal(|ui| {
                        let mut rgb: [u8; 3] = self.rgb.to_be_bytes()[1..].try_into().unwrap();
                        if ui.color_edit_button_srgb(&mut rgb).changed() {
                            self.rgb = u32::from_be_bytes([0, rgb[0], rgb[1], rgb[2]]);
                        }
                        ui.monospace(format!("#{:06X}", self.rgb));
                        if ui.button("Хромакей").clicked() {
                            self.rgb = 0x00ff00;
                        }
                    });
                }
                _ => {}
            }
        });
        ui.add_space(10.);
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Лицо");
            ui.label("Камера плавно следует за лицом. При 0% кадр остаётся на месте.");
            Self::slider(ui, "Приближение", &mut self.zoom, 100, 0, "%");
            ui.add_enabled_ui(self.zoom != 0, |ui| {
                Self::slider(ui, "Скорость слежения", &mut self.speed, 100, 40, "%")
            });
            Self::slider(ui, "Освещение лица", &mut self.light, 100, 0, "%");
        });
        ui.add_space(10.);
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Автоматическая заставка");
            let mut enabled = self.away != 0;
            if ui.checkbox(&mut enabled, "Показывать, когда в кадре никого нет").changed() {
                self.away = if enabled { 5 } else { 0 };
            }
            if enabled {
                ui.weak("Ладонь или туловище могут удержать видео. Для возврата с заставки покажи лицо.");
                ui.horizontal(|ui| {
                    ui.label("Пауза");
                    ui.add(egui::Slider::new(&mut self.away, 1..=60).suffix(" с"));
                });
                ui.label("Используется заставка из вкладки «Фон». Без картинки будет чёрный кадр. Сенсор остаётся включённым для возврата видео.");
                ui.weak("Распознавание может ошибаться. Для приватности используй ручную заставку.");
            }
        });
        if *self != old {
            if let Err(e) = self.persist(false) {
                if self.background.id != old.background.id {
                    let _ = self.background.remove();
                }
                *self = old;
                *error = Some(e);
            } else if self.background.id != old.background.id {
                library.release(&old.background, &self.background);
            }
        }
    }
    fn pick(&mut self, error: &mut Option<String>) {
        match cover::Cover::read(true) {
            Ok(Some(c)) => {
                self.background = c;
                self.mode = 2;
            }
            Err(e) => *error = Some(e),
            _ => {}
        }
    }
}
#[test]
fn ai_settings_roundtrip() {
    let ai = Ai {
        mode: 3,
        quality: 2,
        blur: 75,
        rgb: 0x234567,
        zoom: 20,
        speed: 60,
        light: 32,
        away: 4,
        background: cover::Cover {
            id: [9; 16],
            name: "Пляж.jpg".into(),
        },
    };
    let restored: Ai = serde_json::from_slice(&serde_json::to_vec(&ai).unwrap()).unwrap();
    assert!(restored == ai);
    assert_eq!(restored.wire().values, [1, 3, 75, 0x234567, 20, 60, 32, 4]);
    assert!(restored.persist(true).is_ok());
    let mut bad = restored;
    bad.quality = 3;
    assert!(bad.persist(true).is_err());
    bad.quality = 1;
    bad.mode = 4;
    assert!(bad.persist(true).is_err());
}
