use super::*;
use serde::{Deserialize, Serialize};
use std::ffi::c_void;
const BYTES: usize = 17 * 17 * 17 * 3;
const LUT: usize = 11;
const BYPASS: usize = 30;

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Effects {
    enabled: u32,
    #[serde(default)]
    noise_disabled: u8,
    values: [i32; 31],
    cube: Vec<u8>,
    name: String,
}

// Same layout as camera/effects.h. Never pass a file path to Frame Server.
#[repr(C)]
struct Wire {
    version: u32,
    enabled: u32,
    values: [i32; 31],
    cube: [u8; BYTES],
    name: [u8; 128],
    noise_disabled: u8,
}
unsafe extern "C" {
    fn kiyo_effects(data: *mut Wire, size: usize, op: i32) -> i32;
    fn kiyo_choose_cube(path: *mut u16, size: u32) -> i32;
    fn kiyo_compare_open() -> *mut c_void;
    fn kiyo_compare_read(handle: *mut c_void, pixels: *mut u8) -> i32;
    fn kiyo_compare_close(handle: *mut c_void);
}

pub(super) struct Compare {
    handle: usize,
    pub(super) texture: Option<egui::TextureHandle>,
    last: Instant,
}
impl Drop for Compare {
    fn drop(&mut self) {
        unsafe { kiyo_compare_close(self.handle as _) }
    }
}
impl Compare {
    pub(super) fn update(&mut self, ctx: &Context) {
        const {
            assert!(size_of::<Color32>() == 4);
        }
        let mut pixels = vec![Color32::BLACK; 800 * 450];
        if unsafe { kiyo_compare_read(self.handle as _, pixels.as_mut_ptr().cast()) } != 0 {
            self.last = Instant::now();
            let image = egui::ColorImage::new([800, 450], pixels);
            if let Some(t) = &mut self.texture {
                t.set_partial([0, 0], image, Default::default());
            } else {
                self.texture = Some(ctx.load_texture("kiyo-before", image, Default::default()));
            }
        } else if self.last.elapsed() > Duration::from_secs(1) {
            self.texture = None;
        }
    }
}
impl Effects {
    fn wire(&self) -> Result<Wire, String> {
        let mut w = Wire {
            version: 1,
            enabled: self.enabled,
            values: self.values,
            cube: [0; BYTES],
            name: [0; 128],
            noise_disabled: self.noise_disabled,
        };
        if self.name.len() > 127
            || self.name.contains('\0')
            || self.cube.len() != if self.name.is_empty() { 0 } else { BYTES }
        {
            return Err("Повреждена таблица LUT".into());
        }
        w.name[..self.name.len()].copy_from_slice(self.name.as_bytes());
        if !self.cube.is_empty() {
            w.cube.copy_from_slice(&self.cube);
        }
        Ok(w)
    }
    pub(super) fn load() -> Self {
        let mut w = Self::default().wire().unwrap();
        if unsafe { kiyo_effects(&mut w, size_of::<Wire>(), 0) } < 0 {
            return Self::default();
        }
        let name =
            String::from_utf8_lossy(&w.name[..w.name.iter().position(|x| *x == 0).unwrap_or(127)])
                .into_owned();
        Self {
            enabled: w.enabled,
            noise_disabled: w.noise_disabled,
            values: w.values,
            cube: if name.is_empty() {
                vec![]
            } else {
                w.cube.to_vec()
            },
            name,
        }
    }
    pub(super) fn persist(&self, validate_only: bool) -> Result<(), String> {
        let mut w = self.wire()?;
        let hr =
            unsafe { kiyo_effects(&mut w, size_of::<Wire>(), if validate_only { 2 } else { 1 }) };
        if hr < 0 {
            return Err(format!("Ошибка настроек Virtual Kiyo · 0x{hr:08X}"));
        }
        Ok(())
    }
    fn on(&self, i: usize) -> bool {
        self.enabled & (1 << i) != 0
    }
    fn enable(&mut self, i: usize, b: bool) {
        if b {
            self.enabled |= 1 << i;
        } else {
            self.enabled &= !(1 << i);
        }
    }
    fn toggle(&mut self, ui: &mut Ui, i: usize, label: &str) {
        let mut active = self.on(i) && self.values[i] != 0;
        if ui.checkbox(&mut active, label).changed() {
            self.enable(i, active);
            self.values[i] = active as i32;
        }
    }
    fn row(&mut self, ui: &mut Ui, i: usize, label: &str) {
        ui.push_id(i, |ui| {
            ui.horizontal(|ui| {
                let mut on = self.on(i);
                if ui
                    .allocate_ui_with_layout(
                        vec2(158., 26.),
                        egui::Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_min_width(158.);
                            ui.checkbox(&mut on, label)
                        },
                    )
                    .inner
                    .changed()
                {
                    self.enable(i, on);
                }
                let range = match i {
                    0..=10 | 17 | 20 | 21 => -100..=100,
                    19 => 0..=300,
                    22..=25 => 0..=45,
                    _ => 0..=100,
                };
                let previous = ui.spacing().interact_size.x;
                size_slider(ui, false);
                let slider = egui::Slider::new(&mut self.values[i], range).suffix("%");
                if ui.add(slider).changed() {
                    self.enable(i, true);
                }
                ui.spacing_mut().interact_size.x = previous;
                if reset_button(ui, self.on(i) || self.values[i] != 0, "0%") {
                    self.values[i] = 0;
                    self.enable(i, false);
                }
            })
        });
    }
    fn group(&mut self, ui: &mut Ui, title: &str, start: usize, names: &[&str]) {
        panel().show(ui, |ui| {
            ui.heading(title);
            for (j, label) in names.iter().enumerate() {
                self.row(ui, start + j, label);
            }
        });
        ui.add_space(GUTTER);
    }
    fn choice(&mut self, ui: &mut Ui, i: usize, title: &str, options: &[&str]) {
        ui.horizontal_wrapped(|ui| {
            ui.label(title);
            for (n, label) in options.iter().enumerate() {
                if ui
                    .selectable_value(&mut self.values[i], n as i32, *label)
                    .clicked()
                {
                    self.enable(i, n != 0);
                }
            }
        });
    }
    fn import(&mut self) -> Result<(), String> {
        let mut path = vec![0u16; 32768];
        if unsafe { kiyo_choose_cube(path.as_mut_ptr(), path.len() as u32) } == 0 {
            return Ok(());
        }
        let path = std::path::PathBuf::from(String::from_utf16_lossy(
            &path[..path.iter().position(|c| *c == 0).unwrap()],
        ));
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.len() > 127 {
            return Err("Сократи имя файла LUT".into());
        }
        use std::io::Read;
        let mut src = String::new();
        std::fs::File::open(&path)
            .and_then(|f| f.take(32 * 1024 * 1024 + 1).read_to_string(&mut src))
            .map_err(|e| e.to_string())?;
        self.cube = cube::parse_cube(&src)?;
        self.name = name.into_owned();
        self.values[LUT] = 100;
        self.enable(LUT, true);
        Ok(())
    }
}
impl CameraPage {
    pub(super) fn before_button(&mut self, ui: &mut Ui) {
        if !self.shared || !self.preview {
            self.comparison = None;
            return;
        }
        if !ui
            .selectable_label(self.comparison.is_some(), "До / После")
            .on_hover_text("Сравнить два живых изображения. Повторный клик вернёт одно превью.")
            .clicked()
        {
            return;
        }
        if self.comparison.take().is_none() {
            let handle = unsafe { kiyo_compare_open() } as usize;
            if handle != 0 {
                self.comparison = Some(Compare {
                    handle,
                    texture: None,
                    last: Instant::now(),
                });
            } else {
                self.error = Some("Сравнение недоступно. Проверь установку Virtual Kiyo.".into());
            }
        }
    }
    pub(super) fn effect_tabs(&mut self, ui: &mut Ui) -> bool {
        ui.horizontal_wrapped(|ui| {
            for (i, label) in ["Камера", "Фильтры", "Кадрирование", "Фон", "ИИ"]
                .iter()
                .enumerate()
            {
                ui.selectable_value(&mut self.tab, i, *label);
            }
        });
        ui.add_space(6.);
        let old = self.effects.clone();
        let fx = &mut self.effects;
        fx.toggle(ui, BYPASS, "Отключить обработку во всех приложениях");
        ui.add_space(6.);
        match self.tab {
            4 => self.ai.show(ui, &mut self.library, &mut self.error),
            1 => {
                ui.horizontal_wrapped(|ui| {
                    for (i, name) in ["Свет и цвет", "RGB и LUT", "Детали"].iter().enumerate()
                    {
                        ui.selectable_value(&mut self.filter_tab, i, *name);
                    }
                });
                ui.add_space(6.);
                match self.filter_tab {
                    0 => {
                        panel().show(ui, |ui| {
                            ui.heading("Свет");
                            fx.row(ui, 0, "Гамма");
                            fx.row(ui, 18, "Автосвет");
                        });
                        ui.add_space(GUTTER);
                        fx.group(
                            ui,
                            "Цвет",
                            1,
                            &["Температура", "Оттенок", "Насыщенность", "Сочность"],
                        );
                        fx.group(ui, "Тон", 5, &["Тени", "Светлые участки", "Точка чёрного"]);
                    }
                    1 => {
                        fx.group(ui, "Каналы RGB", 8, &["Красный", "Зелёный", "Синий"]);
                        panel().show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if ui.button("Загрузить .cube").clicked()
                                    && let Err(e) = fx.import()
                                {
                                    self.error = Some(e);
                                }
                                if !fx.name.is_empty() {
                                    ui.label(&fx.name);
                                    if ui.small_button("Удалить").clicked() {
                                        fx.name.clear();
                                        fx.cube.clear();
                                        fx.values[LUT] = 0;
                                        fx.enable(LUT, false);
                                    }
                                }
                            });
                            if !fx.name.is_empty() {
                                fx.row(ui, LUT, "Сила LUT");
                            }
                        });
                    }
                    _ => {
                        fx.group(
                            ui,
                            "Детали",
                            12,
                            &[
                                "Резкость",
                                "Убрать шум",
                                "Шум между кадрами",
                                "Смягчение кожи",
                                "Локальный контраст",
                            ],
                        );
                        ui.add_enabled_ui(fx.on(14) && fx.values[14] > 0, |ui| {
                            ui.collapsing("Настройки шума между кадрами", |ui| {
                                for (bit, label, hint) in [
                                    (1, "Адаптация к свету", "Сильнее сглаживает тёмные участки"),
                                    (2, "Компенсация движения", "Сопоставляет смещённые участки соседних кадров"),
                                    (4, "Цветовой шум", "Сглаживает колебания цвета"),
                                    (8, "Защита деталей", "Сохраняет контуры и снижает сглаживание человека при активной маске RVM"),
                                ] {
                                    let mut enabled = fx.noise_disabled & bit == 0;
                                    if ui.checkbox(&mut enabled, label).on_hover_text(hint).changed() {
                                        fx.noise_disabled ^= bit;
                                    }
                                }
                            });
                        });
                        ui.small("Смягчение действует на близкие к коже оттенки по всему кадру.");
                    }
                }
            }
            2 => {
                panel().show(ui, |ui| {
                    fx.choice(ui, 27, "Кадр", &["Исходный", "4:3", "1:1", "9:16", "21:9"]);
                    fx.choice(ui, 26, "Поворот", &["0°", "90°", "180°", "270°"]);
                    fx.toggle(ui, 28, "Отразить по вертикали");
                    ui.small(
                        "Размер выхода сохраняется. Цвет полей можно выбрать во вкладке «Фон».",
                    );
                });
                ui.add_space(GUTTER);
                fx.group(
                    ui,
                    "Масштаб и сдвиг",
                    19,
                    &["Приближение", "По горизонтали", "По вертикали"],
                );
                fx.group(
                    ui,
                    "Обрезка краёв",
                    22,
                    &["Слева", "Справа", "Сверху", "Снизу"],
                );
                fx.group(ui, "Объектив", 17, &["Коррекция линзы"]);
            }
            3 => {
                self.cover.show(ui, &mut self.library, &mut self.error);
                panel().show(ui,|ui|{
                ui.heading("Цвет полей");
                ui.label("Заполняет свободное место по краям кадра. Фон за человеком остаётся в кадре.");
                let mut rgb:[u8;3]=fx.values[29].to_be_bytes()[1..].try_into().unwrap();
                ui.horizontal(|ui|{
                    if ui.color_edit_button_srgb(&mut rgb).changed(){
                        fx.values[29]=i32::from_be_bytes([0,rgb[0],rgb[1],rgb[2]]);
                        fx.enable(29,true);
                    }
                    if ui.button("Чёрный").clicked(){fx.values[29]=0;fx.enable(29,false);}
                });
            });
            }
            _ => {}
        }
        if old != self.effects
            && let Err(e) = self.effects.persist(false)
        {
            self.effects = old;
            self.error = Some(e);
        }

        self.tab == 0
    }
}

#[cfg(test)]
impl Effects {
    pub(super) fn sample() -> Self {
        let mut fx = Self {
            noise_disabled: 5,
            name: "тест.cube".into(),
            cube: vec![128; BYTES],
            ..Default::default()
        };
        for (i, v) in [(0, 24), (LUT, 40), (14, 80), (19, 50), (27, 3), (29, 0xaaccff)] {
            fx.values[i] = v;
            fx.enable(i, true);
        }
        fx
    }
}

#[test]
fn noise_options_roundtrip_and_legacy() {
    let mut json = serde_json::to_value(Effects::sample()).unwrap();
    let restored: Effects = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(restored.wire().unwrap().noise_disabled, 5);
    assert!(restored.persist(true).is_ok());
    json.as_object_mut().unwrap().remove("noise_disabled");
    let old: Effects = serde_json::from_value(json).unwrap();
    assert_eq!(old.wire().unwrap().noise_disabled, 0);
    assert!(old.on(14));
}
