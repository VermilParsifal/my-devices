use super::*;
const MEDIA: [(&str, Binding); 19] = [
    ("Звук вкл/выкл", [3, 0, 226, 0]),
    ("Громче", [3, 0, 233, 0]),
    ("Тише", [3, 0, 234, 0]),
    ("Воспроизвести / пауза", [3, 0, 205, 0]),
    ("Следующий трек", [3, 0, 181, 0]),
    ("Предыдущий трек", [3, 0, 182, 0]),
    ("Стоп", [3, 0, 183, 0]),
    ("Калькулятор", [3, 0, 146, 1]),
    ("Почта", [3, 0, 138, 1]),
    ("Компьютер", [3, 0, 148, 1]),
    ("Поиск", [3, 0, 33, 2]),
    ("Браузер", [3, 0, 35, 2]),
    ("Яркость +", [3, 0, 111, 0]),
    ("Яркость −", [3, 0, 112, 0]),
    ("Блокировка Windows", [0, 0, 227, 15]),
    ("Следующий профиль", [8, 0, 3, 0]),
    ("Fn1", [10, 1, 0, 0]),
    ("Fn2", [10, 36, 0, 0]),
    ("Сон", [2, 0, 130, 0]),
];
pub(in crate::dashboard::skyfall) fn safe_binding(v: Binding, base: Binding) -> bool {
    v == base
        || matches!(v, [24, 4..=115, 4..=115, 1..=100])
        || MEDIA.iter().any(|(_, m)| *m == v)
        || matches!(v,[0,0,0,0]|[0,0|224..=227,4..=115|224..=231,0|4..=115|224..=231]|[1,0,240..=244,0]|[9,0..=2,0..=15,0])
}
fn display(v: Binding) -> String {
    for &action in crate::functions::CATALOG {
        if v==action.binding() && action.enabled(){return format!("{} · F{}",action.title(),action.f_number());}
    }
    if let Some((t, _)) = MEDIA.iter().find(|(_, a)| *a == v) {
        return t.to_string();
    }
    match v {
        [22, n, _, _] => format!("SOCD · {}", u16::from(n) + 1),
        [23, n, _, _] => format!("MDS · {}", u16::from(n) + 1),
        [24, a, b, t] => format!("{} / {} · {} мс", label(a), label(b), u16::from(t) * 10),
        [0, 0, 0, 0] => "Не назначено".into(),
        [0, m, h, k] => [m, h, k]
            .into_iter()
            .filter(|h| *h != 0)
            .map(label)
            .collect::<Vec<_>>()
            .join(" + "),
        [1, _, h, _] => label(h),
        [9, _, s, _] => format!("Макрос {}", u16::from(s) + 1),
        [13, 6, i, _] => format!("Подсветка M{}", u16::from(i) + 1),
        _ => format!("Системная функция {:02X?}", v),
    }
}
pub(super) fn choose(ui: &mut Ui, id: &str, key: &mut u8, mouse: bool, none: bool) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(label(*key))
        .show_ui(ui, |ui| {
            if none {
                ui.selectable_value(key, 0, "Нет");
            }
            if !mouse {
                for &h in ROWS
                    .iter()
                    .flat_map(|r| r.iter())
                    .filter(|h| !(150..=156).contains(*h))
                {
                    ui.selectable_value(key, h, format!("{} · {h}", label(h)));
                }
                if id != "pair" {
                    ui.separator();
                    for h in 104..=115 {
                        ui.selectable_value(key, h, label(h));
                    }
                }
            } else {
                for h in 240..245 {
                    ui.selectable_value(key, h, label(h));
                }
            }
        });
}
fn tab(ui: &mut Ui, n: &mut usize, i: usize, t: &str) {
    let active = *n == i;
    let mut b = egui::Button::new(RichText::new(t).color(if active { SUN } else { MUTED }))
        .min_size(vec2(0., 29.));
    if active {
        b = b.stroke(Stroke::new(1., SUN)).fill(BACKGROUND)
    }
    if ui.add(b).clicked() {
        *n = i
    }
}
fn tint(l: Light, x: f32, y: f32, time: f32) -> Color32 {
    let phase = time * (0.3 + 0.36 * l.speed as f32);
    let pos = match l.option {
        1 => -x,
        2 => y,
        3 => -y,
        _ => x,
    };
    let d = ((x - 0.5).powi(2) + (y - 0.5).powi(2)).sqrt();
    let wave = |a: f32| 0.5 + 0.5 * (a * std::f32::consts::TAU).cos();
    let a = match l.mode {
        0 => 0.,
        1 | 13 => 1.,
        2 => wave(phase * 0.5),
        3 => 1.,
        4 | 12 => wave(pos - phase),
        5 | 15 => wave(2. * d - phase),
        6 | 17 => wave(43. * x + 19. * y + phase).powi(6),
        7 => wave(pos + 3. * y - phase).powi(5),
        9 => wave((x - 0.5).abs() + phase),
        10 => wave(wave(x + phase) - y),
        11 | 16 => wave(3. * x + phase) * wave(y - phase),
        18 => wave(x - y - phase).powi(4),
        _ => 1.,
    };
    let c = if l.rainbow || l.mode == 3 {
        Color32::from(egui::ecolor::Hsva::new(
            (phase * 0.22 + if l.mode == 3 { 0. } else { pos }).rem_euclid(1.),
            0.85,
            1.,
            1.,
        ))
    } else {
        Color32::from_rgb(l.rgb[0], l.rgb[1], l.rgb[2])
    };
    c.gamma_multiply((0.1 + 0.9 * a) * l.bright as f32 / 4.)
}
fn strip_tint(l: Light, i: usize, now: f32) -> Color32 {
    let phase = now * (1. + l.speed as f32);
    let y = i as f32 / 19.;
    let (hue, level) = match l.mode {
        0 => return Color32::BLACK,
        1 => (0., 1.),
        2 => {
            let k = phase / 5.;
            (
                k.floor() / 7.,
                (std::f32::consts::PI * k.fract()).sin().powi(2),
            )
        }
        3 => (phase / 12., 1.),
        4 => (phase / 6. + y, 1.),
        5 => {
            let tick = (phase * 6.).floor() as usize;
            let age = (tick + i) % 19;
            (
                ((tick.saturating_sub(age) * 5) % 7) as f32 / 7.,
                if age == 0 { 1. } else { 0.08 },
            )
        }
        _ => return Color32::BLACK,
    };
    let [r, g, b] = l.rgb;
    let c = if l.rainbow || l.mode == 3 {
        Color32::from(egui::ecolor::Hsva::new(hue.fract(), 1., 1., 1.))
    } else {
        Color32::from_rgb(r, g, b)
    };
    c.gamma_multiply(level * l.bright as f32 / 4.)
}
fn geometry(mut key: impl FnMut(u8, f32, f32, f32, f32)) {
    for (row, keys) in ROWS.iter().enumerate() {
        let mut x = 0.3;
        for (col, &h) in keys.iter().enumerate() {
            if row == 0 {
                x = match col {
                    1 => 2.3,
                    5 => 6.8,
                    9 => 11.3,
                    13 => 15.7,
                    16 => 19.,
                    _ => x,
                }
            } else if matches!((row, col), (1, 14) | (2, 14) | (5, 8)) {
                x = 15.7
            } else if row == 4 && col == 12 {
                x = 16.7
            } else if matches!((row, col), (1, 17) | (2, 17) | (3, 13) | (4, 13) | (5, 11)) {
                x = 19.
            }
            let size = match h {
                42 | 98 => 2.,
                43 | 49 => 1.5,
                57 => 1.75,
                40 => 2.25,
                225 => 2.25,
                229 => 2.75,
                44 => 6.25,
                224..=228 | 230 | 155 | 156 => 1.25,
                150 | 151 => 0.93,
                152..=154 => 0.56,
                _ => 1.,
            };
            let y = 0.25 + row as f32 + if row > 0 { 0.2 } else { 0. };
            key(h, x, y, size, if matches!(h, 87 | 88) { 2. } else { 1. });
            x += size;
        }
    }
}
pub(super) fn centers() -> [waves::Point; 126] {
    let mut points = [[0.; 2]; 126];
    geometry(|h, x, y, w, t| {
        if !matches!(h, 152..=154) {
            points[waves::pixel(h)] = [x + w / 2., y + t / 2.]
        }
    });
    points
}
impl Studio {
    fn dark_strips(&self) -> bool {
        // The v104 live frame has no strip addresses. Keep gallery artwork visible.
        !self.data.config.independent
            && self.tab == 0
            && (self.sub == 4
                || (self.data.resume_effect && self.stream.is_some() && !matches!(self.sub, 1 | 3)))
    }
    fn assignment(&self,h:u8)->Option<Binding>{
        self.maps[self.layer as usize].get(index(h)).copied().or_else(|| {
            if self.layer==0 && (150..=154).contains(&h){self.controls.map(|v|v[(h-150) as usize])}else{None}
        })
    }
    pub(super) fn board(&mut self, ui: &mut Ui) {
        let paint = self.tab == 0 && matches!(self.sub, 1 | 3);
        let light = self.data.config.lights[0];
        let side = if self.data.config.independent {
            self.data.config.lights[1]
        } else {
            light
        };
        let now = ui.input(|i| i.time);
        if self.tab == 0 {
            ui.ctx().request_repaint_after(Duration::from_millis(70));
        }
        let w = ui.available_width();
        let unit = w / 26.;
        let (r, _) = ui.allocate_exact_size(vec2(w, unit * 9.2), Sense::hover());
        let origin = r.min + vec2(unit * 1.4, unit * 1.25);
        let body = Rect::from_min_size(origin, vec2(23.2 * unit, 6.7 * unit));
        ui.painter().rect(
            body,
            12,
            BACKGROUND,
            Stroke::new(1.6, OUTLINE),
            StrokeKind::Inside,
        );
        let dark_strips = self.dark_strips();
        for (bank, x) in [0., 24.9].into_iter().enumerate() {
            let strip =
                Rect::from_min_size(r.min + vec2(x * unit, 0.), vec2(unit * 1.1, r.height()));
            ui.painter().rect(
                strip,
                6,
                BACKGROUND,
                Stroke::new(1., OUTLINE),
                StrokeKind::Inside,
            );
            for i in 0..19 {
                let y = i as f32 / 19.;
                let led = Rect::from_min_size(
                    strip.min + vec2(4., y * (r.height() - 6.) + 3.),
                    vec2(unit * 1.1 - 8., (r.height() - 6.) / 19. - 2.),
                );
                let idx = bank * 19 + i;
                let color = if dark_strips {
                    Color32::BLACK
                } else if paint || (!self.data.config.independent && light.mode == 13) {
                    if paint && self.sub == 1 {
                        let hit = ui.interact(
                            led,
                            ui.scope_id().with(("strip", idx)),
                            Sense::click_and_drag(),
                        );
                        if hit.clicked()
                            || ui.rect_contains_pointer(led)
                                && ui.input(|i| i.pointer.primary_down())
                        {
                            if self.pipette {
                                self.brush = self.data.strip[idx];
                                self.pipette = false;
                            } else {
                                self.data.strip[idx] = self.brush;
                            }
                        }
                        if hit.secondary_clicked() {
                            self.data.strip[idx] = [0; 3];
                        }
                        hit.on_hover_text(format!(
                            "{} · {}",
                            if bank == 0 {
                                "Левая"
                            } else {
                                "Правая"
                            },
                            i + 1
                        ));
                    }
                    let [r, g, b] = self.data.strip[idx];
                    Color32::from_rgb(r, g, b)
                } else if self.data.config.independent {
                    strip_tint(side, i, now as f32)
                } else {
                    tint(side, x / 25., y, now as f32)
                };
                ui.painter().rect_filled(led, 2, color);
            }
        }
        let custom = self.tab == 0 && self.sub == 4;
        let colors = custom.then(|| {
            if let Some(frame) = self.monitor.lock().ok().and_then(|v| v.frame) {
                return frame;
            }
            self.hits.expire(&self.data.waves, now);
            self.data.waves.render(&centers(), now, &self.hits)
        });
        geometry(|h, x, y, size, height| {
            // Leave room for full F-key labels without changing LED coordinates.
            let (x,size) = if self.tab==1 && (150..=154).contains(&h) {
                (18.75 + f32::from(h-150)*0.84, 0.84)
            } else {(x,size)};
            let rect = Rect::from_min_size(origin + vec2(x, y) * unit, vec2(size, height) * unit)
                .shrink((unit * 0.05).max(1.));
            let idx = index(h);
            let resp = ui.interact(
                rect,
                ui.scope_id().with(("key", h)),
                Sense::click_and_drag(),
            );
            if resp.clicked()
                || paint && ui.rect_contains_pointer(rect) && ui.input(|i| i.pointer.primary_down())
            {
                self.selected = h;
                self.preview = Some((h, now));
                if custom && !matches!(h, 152..=154) {
                    self.hits.push(&self.data.waves, waves::pixel(h), now);
                }
                if paint && self.sub == 1 {
                    if self.pipette {
                        self.brush = self.data.pics[self.slot][idx];
                        self.pipette = false;
                    } else {
                        self.data.pics[self.slot][idx] = self.brush
                    }
                }
            }
            if paint && self.sub == 1 && resp.secondary_clicked() {
                self.data.pics[self.slot][idx] = [0; 3];
            }
            let picture = if paint {
                self.slot
            } else {
                light.option.min(4) as usize
            };
            let mut l = light;
            if paint || l.mode == 13 {
                l.rgb = self.data.pics[picture][idx];
                l.mode = 13;
                l.rainbow = false;
            }
            let mut c = tint(l, x / 22., y / 6., now as f32);
            if matches!(l.mode, 8 | 19) {
                let active = self.preview.is_some_and(|(v, t)| v == h && now - t < 0.55);
                if active == (l.mode == 19) {
                    c = OUTLINE
                }
            }
            let chosen = self.tab == 1 && self.selected == h;
            let v = self.assignment(h);
            let changed = self.tab == 1 && v.is_some_and(|v| v != standard(self.layer, idx));
            let disabled = self.tab == 1 && v == Some([0; 4]) && changed;
            let fill = if let Some(frame) = &colors {
                if matches!(h, 152..=154) {
                    SURFACE
                } else {
                    let [r, g, b] = frame[waves::pixel(h)];
                    Color32::from_rgb(r, g, b)
                }
            } else if chosen {
                SUN
            } else if disabled {
                Color32::BLACK
            } else if self.tab == 1 && h == 155 {
                OUTLINE
            } else if resp.hovered() {
                OUTLINE
            } else if self.tab != 0 {
                SURFACE
            } else if paint || l.mode == 13 {
                c
            } else {
                SURFACE
            };
            let fg = if chosen
                || (self.tab == 0 && (custom || paint || l.mode == 13) && fill.intensity() > 0.55)
            {
                BACKGROUND
            } else if self.tab != 0 && !changed
                || self.tab == 0 && (custom || paint || l.mode == 13)
            {
                TEXT
            } else if changed {
                SUN
            } else if c.intensity() < 0.19 {
                MUTED
            } else {
                c
            };
            ui.painter().rect(
                rect,
                if h == 153 { 25 } else { 4 },
                fill,
                Stroke::new(0.8, if changed { SUN } else { OUTLINE }),
                StrokeKind::Inside,
            );
            let name = if changed && let Some([0, 0, f @ 104..=115, 0]) = v {
                label(f)
            } else if disabled {
                format!("×{}", label(h))
            } else {
                label(h)
            };
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                &name,
                FontId::proportional(
                    (rect.width() * 1.46 / name.chars().count() as f32)
                        .min(unit * 0.35)
                        .clamp(6., 15.),
                ),
                fg,
            );
            if let Some(v) = v.filter(|_| self.tab == 1) {
                resp.on_hover_text(format!("{} · {}\nШтатно · {}",label(h),display(v),display(standard(self.layer,idx))));
            }
        });
    }

    fn custom_lighting(&mut self, ui: &mut Ui) {
        let before = self.data.waves.clone();
        self.split(ui, Self::effect_controls, Self::effect_preview);
        if self.data.resume_effect && self.stream.is_some() && self.data.waves != before {
            if let Ok(mut display) = self.monitor.lock() {
                display.edit = Some(self.data.waves.clone());
                display.latency_ms = None;
            }
            self.edit_at = Some(Instant::now());
        }
    }
    fn palette(ui: &mut Ui, colors: &mut Vec<waves::Color>) {
        ui.label("Цвета по порядку");
        let mut remove = None;
        let removable = colors.len() > 2;
        egui::Grid::new("effect-colors")
            .num_columns(6)
            .show(ui, |ui| {
                for (i, c) in colors.iter_mut().enumerate() {
                    ui.push_id(i, |ui| {
                        ui.color_edit_button_srgb(c);
                    });
                    if ui
                        .add_enabled(removable, egui::Button::new("×"))
                        .on_hover_text("Удалить цвет")
                        .clicked()
                    {
                        remove = Some(i);
                    }
                    if i % 3 == 2 {
                        ui.end_row();
                    }
                }
            });
        if let Some(i) = remove {
            colors.remove(i);
        }
        if ui
            .add_enabled(colors.len() < 12, egui::Button::new("+ Цвет"))
            .clicked()
        {
            colors.push([255; 3]);
        }
    }
    fn effect_controls(s: &mut Self, ui: &mut Ui) {
        use waves::Kind;
        ui.heading("Эффект с ПК");
        let fx = &mut s.data.waves;
        for (kind, name) in [
            (Kind::Breath, "Дыхание · палитра"),
            (Kind::Ripple, "Круги на воде"),
            (Kind::Shadow, "Тень 2"),
            (Kind::Flood, "Цветовая волна"),
        ] {
            let option = ui.radio_value(&mut fx.kind, kind, name);
            #[cfg(test)]
            if kind == Kind::Shadow {
                ui.ctx().data_mut(|d| {
                    d.insert_temp(egui::Id::new("shadow-control"), option.rect.center())
                });
            }
            if option.changed() {
                s.hits.clear();
            }
        }
        ui.separator();
        ui.add(egui::Slider::new(fx.brightness_mut(), 0..=100).suffix("%").text("Яркость"));
        if fx.kind == Kind::Breath {
            Self::palette(ui, &mut fx.palette);
            ui.label("Вдох и выдох на один цвет");
            let mut secs = fx.period as f32 / 10.;
            ui.add(
                egui::Slider::new(&mut secs, 1.2..=10.)
                    .step_by(0.1)
                    .suffix(" с"),
            );
            fx.period = (secs * 10.).round() as u8;
        } else {
            use waves::Source;
            let flood = fx.kind == Kind::Flood;
            let ripple = fx.kind == Kind::Ripple;
            let v = match fx.kind {
                Kind::Ripple => &mut fx.ripple,
                Kind::Flood => &mut fx.flood,
                _ => &mut fx.shadow,
            };
            if flood {
                ui.weak("Волна расходится от нажатой клавиши. Новый цвет остаётся до следующего нажатия.");
            } else {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut v.dark, "Без фона");
                    ui.add_enabled_ui(!v.dark, |ui| {
                        ui.color_edit_button_srgb(&mut v.background);
                        ui.label("Фон");
                    });
                });
            }
            ui.label(if ripple || flood {
                "Цвет волны"
            } else {
                "Цвет вспышки"
            });
            ui.horizontal_wrapped(|ui| {
                if !flood {
                    ui.selectable_value(&mut v.source, Source::Fixed, "Один");
                }
                ui.selectable_value(&mut v.source, Source::Palette, "Палитра");
                ui.selectable_value(&mut v.source, Source::Random, "RGB");
            });
            match v.source {
                Source::Fixed => {
                    ui.color_edit_button_srgb(&mut v.color);
                }
                Source::Palette => Self::palette(ui, &mut v.colors),
                Source::Random => {
                    ui.weak("Случайный цвет при каждом нажатии");
                }
            }
            if !flood {
                ui.checkbox(&mut v.full, "Вся клавиатура");
                ui.add_enabled(
                    !v.full,
                    egui::Slider::new(&mut v.radius, 1..=15).text("Радиус"),
                );
            }
            if ripple || flood {
                ui.label("Скорость волны");
                ui.add(egui::Slider::new(&mut v.speed, 2..=16).suffix(" клавиш/с"));
            } else {
                ui.label("Нарастание");
                ui.add(egui::Slider::new(&mut v.attack, 100..=3000).suffix(" мс"));
                ui.label("Затухание");
                ui.add(egui::Slider::new(&mut v.decay, 150..=6000).suffix(" мс"));
            }
        }
        ui.separator();
        if s.data.resume_effect && s.stream.is_some() {
            ui.label("Изменения применяются сразу");
        } else if ui.button("Запустить на клавиатуре").clicked() {
            s.data.resume_effect = true;
            s.problem = false;
            s.save();
            if s.problem {
                s.data.resume_effect = false;
            } else {
                s.start_effect(ui.ctx());
            }
        }
    }
    fn effect_preview(s: &mut Self, ui: &mut Ui) {
        use waves::Kind;
        s.board(ui);
        ui.horizontal_wrapped(|ui| {
            let mut independent = s.data.config.independent;
            if ui.checkbox(&mut independent, "Независимая подсветка боков").changed() {
                s.run(ui, Job::Sync(independent));
            }
            if s.data.config.independent && ui.button("Настроить бока…").clicked() {
                s.sub = 2;
            }
        });
        if !s.data.config.independent {
            ui.weak("В своих эффектах бока не светятся. Включи независимую подсветку, чтобы выбрать для них отдельный эффект.");
        }
        if s.data.waves.kind != Kind::Breath {
            if s.stream.is_none() {
                ui.label("Нажми на клавишу на схеме для предпросмотра.");
            }
            ui.weak("После запуска эффект реагирует на клавиши Windows со всех клавиатур. Fn и аппаратные команды могут быть недоступны. Ввод не сохраняется.");
        }
        ui.weak("При простое передача приостанавливается по таймеру подсветки или сна. Нажатие возобновляет эффект.");
        ui.weak("Эффект работает по USB или 2,4 ГГц, пока открыт my-devices, в том числе в трее. После выхода возобновится при следующем запуске. «Остановить» отключает автозапуск эффекта.");
    }

    fn split(
        &mut self,
        ui: &mut Ui,
        left: impl FnOnce(&mut Self, &mut Ui),
        right: impl FnOnce(&mut Self, &mut Ui),
    ) {
        let w = ui.available_width();
        let a = (w * 0.30).clamp(294., 400.);
        ui.horizontal_top(|ui| {
            panel().show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(a - 28.);
                    ui.set_min_height((w * 0.42).clamp(406., 585.));
                    left(self, ui);
                });
            });
            ui.add_space(10.);
            ui.vertical(|ui| {
                ui.set_width((w - a - 34.).max(380.));
                right(self, ui)
            });
        });
    }
    pub(super) fn lighting(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            for (i, t) in [
                "Подсветка",
                "Редактор",
                "Боковая подсветка",
                "Галерея",
                "Свои эффекты",
            ]
            .into_iter()
            .enumerate()
            {
                tab(ui, &mut self.sub, i, t)
            }
        });
        ui.add_space(14.);
        if matches!(self.sub, 1 | 3) {
            self.deferred = None;
            self.gallery(ui);
            return;
        }
        if self.sub == 4 {
            self.deferred = None;
            self.custom_lighting(ui);
            return;
        }
        let side = self.sub == 2;
        let before = self.data.config.lights[side as usize];
        self.split(
            ui,
            |s, ui| {
                ui.heading("Световой эффект");
                ui.add_space(10.);
                ui.spacing_mut().item_spacing.y = 16.;
                let list = if side { &SIDE[..] } else { &MAIN[..] };
                ui.columns(2, |cols| {
                    for (i, &m) in list.iter().enumerate() {
                        let u = &mut cols[i % 2];
                        let title = if side && m == 5 {
                            "Поток"
                        } else {
                            EFFECTS[m as usize]
                        };
                        if u.radio(s.data.config.lights[side as usize].mode == m, title)
                            .clicked()
                        {
                            s.data.select_effect(side, m);
                        }
                    }
                });
                if !side && s.data.config.lights[0].mode==2 && ui.button("Несколько цветов…").clicked(){s.sub=4;s.data.waves.kind=waves::Kind::Breath;}
            },
            |s, ui| {
                s.board(ui);
                ui.add_space(14.);
                ui.horizontal_wrapped(|ui| {
                    ui.heading(if side {
                        "Боковая подсветка"
                    } else {
                        "Подсветка"
                    });
                    let mut linked = !s.data.config.independent;
                    ui.add_space(28.);
                    if ui
                        .checkbox(&mut linked, "Синхронизация подсветки")
                        .changed()
                    {
                        // Keep the last confirmed value until the receiver replies.
                        s.run(ui, Job::Sync(!linked))
                    }
                });
                ui.separator();
                let l = &mut s.data.config.lights[side as usize];
                let max = if side { 3 } else { 4 };
                ui.columns(2, |cols| {
                    let u = &mut cols[0];
                    u.add_enabled_ui(!matches!(l.mode, 0 | 3 | 13 | 21), |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.radio_value(&mut l.rainbow, false, "Свой цвет");
                            ui.radio_value(&mut l.rainbow, true, "RGB");
                        });
                        ui.horizontal(|ui| {
                            if ui.color_edit_button_srgb(&mut l.rgb).changed() {
                                l.rainbow = false;
                            }
                            ui.label(format!("#{:02X}{:02X}{:02X}", l.rgb[0], l.rgb[1], l.rgb[2]));
                        });
                    });
                    if !side && !l.options().is_empty() {
                        let opts = l.options();
                        u.label("Режим воспроизведения");
                        for (i, t) in opts.iter().enumerate() {
                            u.radio_value(&mut l.option, i as u8, *t);
                        }
                    }
                    let u = &mut cols[1];
                    u.spacing_mut().slider_width = (u.available_width() - 42.).max(100.);
                    u.label("Яркость");
                    u.add_enabled(l.mode != 0, egui::Slider::new(&mut l.bright, 0..=4));
                    u.label("Скорость");
                    u.add_enabled(
                        !matches!(l.mode, 0 | 1 | 13 | 21 | 22),
                        egui::Slider::new(&mut l.speed, 0..=max),
                    );
                });
                ui.add_space(14.);
                let reactive = matches!(l.mode, 21 | 22);
                let locked = side && !s.data.config.independent;
                if reactive {
                    let effect=*l;
                    if effect.mode==21 {ui.label("Цвет основного экрана. Обработка локальная, без сохранения изображения.");}else{
                        ui.horizontal_wrapped(|ui|{
                            ui.label("Источник ритма");
                            ui.radio_value(&mut s.microphone,false,"Системный звук");
                            ui.radio_value(&mut s.microphone,true,"Микрофон");
                        });
                        ui.label("Уровень устройства по умолчанию в Windows. Звук не записывается.");
                    }
                    if ui.button("Запустить на клавиатуре").clicked(){
                        let (tx,rx)=std::sync::mpsc::channel();
                        s.run(ui,Job::Stream(effect,s.microphone,rx));
                        s.stream=Some(tx);
                    }
                    return;
                }
                if locked {
                    ui.label("Отключи синхронизацию, чтобы применить выбранный эффект отдельно.");
                } else if side {
                    ui.label("Обе боковые полосы работают независимо от клавиш.");
                }
                let v = *l;
                let enabled = !locked && !reactive && s.pending.is_none();
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            enabled,
                            egui::Button::new(
                                RichText::new("Применить подсветку").color(BACKGROUND),
                            )
                            .fill(SUN),
                        )
                        .clicked()
                    {
                        s.run(ui, Job::Zone(side, v));
                    }
                    ui.checkbox(&mut s.live, "Применять автоматически");
                });
                if !s.live || !enabled || s.pending.is_some() {
                    s.deferred = None;
                } else {
                    if before != v {
                        s.deferred = Some((side, Instant::now()));
                    }
                    if let Some((zone, since)) = s.deferred {
                        if zone != side {
                            s.deferred = None;
                        } else if since.elapsed() >= Duration::from_millis(350)
                            && !ui.input(|i| i.pointer.any_down())
                        {
                            s.run(ui, Job::Zone(side, v));
                        } else {
                            ui.ctx().request_repaint_after(Duration::from_millis(80));
                        }
                    }
                }
            },
        );
    }
    fn gallery(&mut self, ui: &mut Ui) {
        self.split(ui,|s,ui|{
if s.sub==1{
ui.heading("Клавиши и 38 диодов");
ui.label("Клик или протяжка по полосам меняет отдельные диоды.");
ui.horizontal_wrapped(|ui|{
if ui.button("Левая").clicked(){s.data.strip[..19].fill(s.brush);}
if ui.button("Правая").clicked(){s.data.strip[19..].fill(s.brush);}
if ui.button("Очистить бока").clicked(){s.data.strip.fill([0;3]);}
});
ui.horizontal(|ui|{ui.color_edit_button_srgb(&mut s.brush);ui.label("Кисть");});
ui.horizontal_wrapped(|ui|{for rgb in [[255,80,90],[255,192,80],[115,237,145],[30,204,240],[130,128,255],[244,126,224],[255;3],[0;3]]{
if ui.add(egui::Button::new("").min_size(vec2(22.,22.)).fill(Color32::from_rgb(rgb[0],rgb[1],rgb[2]))).clicked(){s.brush=rgb}}});
ui.label("Проведи мышью по клавишам. Правая кнопка стирает цвет.");
ui.toggle_value(&mut s.pipette,"Пипетка");
if ui.button("Случайный цвет").clicked(){
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().subsec_nanos();
    let color=Color32::from(egui::ecolor::Hsva::new((seed%360) as f32/360.,0.9,1.,1.));
    s.brush=[color.r(),color.g(),color.b()];
    s.pipette=false;
}
if ui.button("Залить все").clicked(){s.data.pics[s.slot].fill(s.brush)}
if ui.button("Очистить рисунок").clicked(){s.data.pics[s.slot].fill([0;3])}
ui.separator();ui.text_edit_singleline(&mut s.name);
if ui.button("В галерею").clicked(){let name=if s.name.trim().is_empty(){format!("Рисунок {}",s.data.gallery.len()+1)}else{s.name.clone()};
s.data.gallery.push((name,[s.data.pics[s.slot].as_slice(),s.data.strip.as_slice()].concat()));s.save()}
}else{
ui.heading("Мои рисунки");
if s.data.gallery.is_empty(){ui.label("Добавляй рисунки из редактора.");}
let mut remove=None;
for (i,(n,p)) in s.data.gallery.iter().enumerate(){
ui.horizontal(|ui|{if ui.button(n).clicked(){s.data.pics[s.slot]=p[..126].to_vec();if p.len()==164{s.data.strip=p[126..].to_vec();}s.sub=1;}if ui.small_button("Удалить").clicked(){remove=Some(i)}});}
if let Some(i)=remove{s.data.gallery.remove(i);s.save()}
}
},|s,ui|{
ui.horizontal_wrapped(|ui|{for i in 0..5{tab(ui,&mut s.slot,i,&format!("Рисунок {}",i+1))}});
s.board(ui);
ui.horizontal_wrapped(|ui|{if ui.button("Прочитать рисунок").clicked(){s.run(ui,Job::ReadPic(s.slot as u8))}
if ui.button("Записать и включить").clicked(){s.confirm=Some(Job::Picture(s.slot as u8,s.data.pics[s.slot].clone()))}});
ui.horizontal_wrapped(|ui|{
if ui.button("Прочитать бока").clicked(){s.run(ui,Job::ReadStrip);}
if ui.button("Записать бока").clicked(){s.confirm=Some(Job::Strip(s.data.strip.clone()));}
});
ui.label("Карта боков общая. Для показа выбери «Свой рисунок» и включи синхронизацию. При выключенной синхронизации работает отдельный эффект.");
ui.label("По умолчанию M1 / M2 переключают рисунки. Fn1 + M1 / M2 вызывают M3 / M4. Fn2 + M1 / M2 включают редактирование на клавиатуре.");
});
    }
    pub(super) fn keys(&mut self, ui: &mut Ui, hz: Option<u32>) {
        ui.horizontal_wrapped(|ui| {
            for (i, t) in ["Изменить клавиши", "Дополнительно", "Другое"]
                .into_iter()
                .enumerate()
            {
                tab(ui, &mut self.sub, i, t);
            }
        });
        if self.sub == 1 && self.assign < 7 {
            self.assign = 7;
            self.target = 4;
        }
        if self.sub == 0 && self.assign >= 7 {
            self.assign = 0;
        }
        if self.sub != 0 && self.layer >= 3 {
            self.layer = self.data.config.profile;
        }
        ui.horizontal_wrapped(|ui| {
            for (i, t) in LAYERS.iter().enumerate() {
                if i < 3 || self.sub == 0 {
                    ui.selectable_value(&mut self.layer, i as u8, *t);
                }
            }
            if ui.button("Прочитать слой").clicked() {
                self.run(ui, Job::ReadKeys(self.layer))
            }
            if self.layer == 0 && self.sub == 0 {
                let on = crate::encoder::enabled();
                if on {
                    ui.label(crate::encoder::status());
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
                }
                if ui.button(if on { "Вернуть громкость и мьют" } else { "Энкодер · Discord / Масштаб" }).clicked() {
                    self.confirm = Some(Job::Encoder(!on));
                }
            }
        });
        ui.add_space(12.);
        self.split(
            ui,
            |s, ui| {
                if s.sub == 2 {
                    let c = &mut s.data.config;
                    let Some(t) = &mut c.timers else {
                        ui.label("Прочитай настройки для изменения таймеров.");
                        return;
                    };
                    ui.heading("Энергосбережение");
                    for (title, value, min) in [
                        ("Подсветка · 2,4 ГГц", &mut t.radio, 0),
                        ("Подсветка · Bluetooth", &mut t.bluetooth, 0),
                        ("Сон", &mut t.sleep, 10),
                    ] {
                        ui.label(title);
                        ui.horizontal(|ui| {
                            egui::ComboBox::from_id_salt(title)
                                .selected_text(if *value == 0 {
                                    "Никогда".into()
                                } else if *value % 60 == 0 {
                                    format!("{} мин", *value / 60)
                                } else {
                                    format!("{} с", *value)
                                })
                                .show_ui(ui, |ui| {
                                    if min == 0 {
                                        ui.selectable_value(value, 0, "Никогда");
                                    }
                                    for n in
                                        [1, 2, 3, 5, 10, 15, 20, 30, 60, 120, 180, 360, 720, 1080]
                                    {
                                        ui.selectable_value(value, n * 60, format!("{n} мин"));
                                    }
                                });
                            ui.add(egui::DragValue::new(value).range(min..=64800).suffix(" с"));
                        });
                    }
                    ui.label("Подавление дребезга");
                    ui.add(egui::DragValue::new(&mut c.debounce).range(0..=10));
                    let job = Job::Timing(c.debounce, *t);
                    ui.horizontal(|ui| {
                        if ui.button("Перечитать").clicked() {
                            s.run(ui, Job::Read)
                        }
                        if ui.button("Применить").clicked() {
                            s.run(ui, job)
                        }
                    });
                    return;
                }
                ui.heading(format!("Клавиша  {}", label(s.selected)));
                let pos = index(s.selected);
                let base = standard(s.layer, pos);
                if s.selected == 155
                    && s.layer < 3
                    && s.maps[s.layer as usize].get(pos).is_none_or(|v| *v == base)
                {
                    ui.label("Системная Fn1 сохраняет доступ к Fn-слою.");
                    return;
                }
                if matches!(s.selected, 150 | 151 | 156) && s.layer < 3 {
                    ui.label("Можно переназначить. «Стандартная» вернёт штатную функцию.");
                }
                if s.selected==156 && s.layer<3 {
                    let action=crate::functions::Action::ShowDevices;
                    if ui.button(action.title()).on_hover_text("Назначить Fn2 на показ главной страницы из трея через F13").clicked(){
                        s.confirm=Some(Job::Function(s.layer,pos as u8,action));
                    }
                }
                if s.layer==0 && matches!(s.selected,150|151) {
                    let on=crate::encoder::mic_enabled();
                    if ui.small_button(if on{"Вернуть M1 и M2"}else{"M1 · Fifine / M2 · F22"}).clicked(){
                        s.confirm=Some(Job::MKeys(!on));
                    }
                }
                if let Some(v) = s.data.snapshots[s.layer as usize].get(pos).copied() {
                    ui.label(format!("Копия · {}", display(v)));
                    if safe_binding(v, base) && ui.small_button("Вернуть из копии").clicked()
                    {
                        s.confirm = Some(Job::Key(s.layer, pos as u8, v))
                    }
                }
                if let Some(v) = s.maps[s.layer as usize].get(pos) {
                    ui.colored_label(READY, display(*v));
                } else {
                    ui.label(format!("Заводское · {}", display(base)));
                }
                ui.separator();
                if s.sub == 0 {
                    ui.columns(2, |cols| {
                        for (n, (i, t)) in [
                            (1, "Сочетание"),
                            (4, "Макрос"),
                            (3, "Функции"),
                            (5, "Отключить"),
                            (2, "Мышь"),
                            (6, "Удержание"),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let u = &mut cols[n % 2];
                            if u.add_sized(
                                [u.available_width(), 28.],
                                egui::Button::new(t).selected(s.assign == i),
                            )
                            .clicked()
                            {
                                s.assign = i;
                                s.target = if i == 2 { 240 } else { 4 };
                                s.extra = 0;
                            }
                        }
                    });
                    ui.selectable_value(&mut s.assign, 0, "Стандартная");
                } else {
                    ui.radio_value(&mut s.assign, 7, "SnapKey · приоритет последней");
                    ui.radio_value(&mut s.assign, 8, "MDS · нейтральная пара");
                }
                ui.add_space(12.);
                let value = match s.assign {
                    1 => {
                        egui::ComboBox::from_id_salt("mod")
                            .selected_text(if s.modifier == 0 {
                                "Без модификатора".into()
                            } else {
                                label(s.modifier)
                            })
                            .show_ui(ui, |ui| {
                                for i in [0, 224, 225, 226, 227] {
                                    ui.selectable_value(&mut s.modifier, i, label(i));
                                }
                            });
                        choose(ui, "target", &mut s.target, false, false);
                        ui.label("Вторая клавиша");
                        choose(ui, "extra", &mut s.extra, false, true);
                        [0, s.modifier, s.target, s.extra]
                    }
                    2 => {
                        choose(ui, "mouse", &mut s.target, true, false);
                        [1, 0, s.target, 0]
                    }
                    3 => {
                        egui::ComboBox::from_id_salt("sys")
                            .selected_text(if s.media<MEDIA.len(){MEDIA[s.media].0}else{crate::functions::CATALOG[s.media-MEDIA.len()].title()})
                            .show_ui(ui, |ui| {
                                ui.label("My Devices");
                                for (i,action) in crate::functions::CATALOG.iter().enumerate(){
                                    ui.selectable_value(&mut s.media,MEDIA.len()+i,action.title());
                                }
                                ui.separator();
                                for (i, (t, _)) in MEDIA.iter().enumerate() {
                                    ui.selectable_value(&mut s.media, i, *t);
                                }
                            });
                        if s.media>=MEDIA.len(){
                            let action=crate::functions::CATALOG[s.media-MEDIA.len()];
                            ui.label(format!("F{} · Работает и в трее My Devices.",action.f_number()));
                            if ui.button("Записать назначение").clicked(){
                                s.confirm=Some(Job::Function(s.layer,pos as u8,action));
                            }
                            return;
                        }
                        MEDIA[s.media].1
                    }
                    4 => {
                        if ui.link("Открыть редактор макросов").clicked() {
                            s.tab = 2;
                            s.sub = 0;
                        }
                        if s.data.macros.is_empty() {
                            ui.label("Сначала создай и запиши макрос.");
                            return;
                        }
                        for (i, m) in s.data.macros.iter().enumerate() {
                            ui.selectable_value(
                                &mut s.seq,
                                i,
                                format!("{} · {}", m.slot + 1, m.name),
                            );
                        }
                        for (i, t) in ["По счётчику", "До повторного нажатия", "Пока удерживается"]
                            .into_iter()
                            .enumerate()
                        {
                            ui.radio_value(&mut s.repeat_mode, i as u8, t);
                        }
                        ui.label("Используется записанный слот клавиатуры.");
                        [9, s.repeat_mode, s.data.macros[s.seq].slot, 0]
                    }
                    5 => [0; 4],
                    6 => {
                        ui.label("При нажатии");
                        choose(ui, "tap", &mut s.target, false, false);
                        ui.label("При удержании");
                        choose(ui, "hold", &mut s.extra, false, false);
                        if s.threshold == 0 {
                            s.threshold = 20
                        }
                        ui.add(egui::Slider::new(&mut s.threshold, 1..=100).text("× 10 мс"));
                        if s.extra == 0 || s.layer >= 3 {
                            ui.label("Выбери второе действие и основной профиль.");
                            return;
                        }
                        [24, s.target, s.extra, s.threshold]
                    }
                    7 | 8 => {
                        ui.label("Вторая клавиша");
                        choose(ui, "pair", &mut s.target, false, false);
                        if s.layer >= 3
                            || s.target == s.selected
                            || !(4..=115).contains(&s.target)
                            || !(4..=115).contains(&s.selected)
                        {
                            ui.label("Нужны две разные обычные клавиши в основном профиле.");
                            return;
                        }
                        ui.label("Повторный выбор той же пары вернёт заводские назначения.");
                        if ui.button("Создать / снять пару").clicked() {
                            s.confirm = Some(Job::Pair(
                                s.layer,
                                s.selected,
                                s.target,
                                if s.assign == 7 { 22 } else { 23 },
                            ))
                        }
                        return;
                    }
                    _ => base,
                };
                ui.add_space(10.);
                if ui.button("Записать назначение").clicked() {
                    s.confirm = Some(Job::Key(s.layer, pos as u8, value))
                }
            },
            |s, ui| {
                s.board(ui);
                ui.separator();
                let c = &mut s.data.config;
                ui.horizontal_wrapped(|ui| {
                    ui.label(if c.mac { "macOS" } else { "Windows" });
                    if let Some(h) = hz {
                        ui.label(format!("Опрос USB · {h} Гц"));
                    }
                    ui.label("Частота радио неизвестна");
                });
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(SUN, "● Изменено");
                    ui.label("× Отключено");
                    ui.colored_label(MUTED, "■ Системная Fn1");
                });
            },
        );
    }
}

#[cfg(test)]
mod wave_tests {
    use super::*;
    use waves::{Effects, Kind, pixel};
    #[test]
    fn live_strips_follow_the_independent_setting() {
        let mut s = Studio { sub: 4, ..Default::default() };
        s.data.config.independent = false;
        assert!(s.dark_strips());
        s.data.config.independent = true;
        assert!(!s.dark_strips());
        s.data.config.independent = false;
        s.sub = 0;
        assert!(!s.dark_strips());
        s.data.resume_effect = true;
        s.stream = Some(std::sync::mpsc::channel().0);
        assert!(s.dark_strips());
        for page in [1, 3] {
            s.sub = page;
            assert!(!s.dark_strips());
        }
    }
    #[test]
    fn independent_brightness_scales_final_frame() {
        let p = centers();
        let mut fx = Effects::default();
        let mut legacy = serde_json::to_value(&fx).unwrap();
        legacy.as_object_mut().unwrap().remove("brightness");
        fx = serde_json::from_value(legacy).unwrap();
        for kind in [Kind::Breath, Kind::Ripple, Kind::Shadow, Kind::Flood] {
            fx.kind = kind;
            assert_eq!(*fx.brightness_mut(), 100);
            let mut hits = waves::Pulses::default();
            if kind != Kind::Breath {
                hits.push(&fx, pixel(4), 0.);
            }
            let t = if kind == Kind::Breath { 1.5 } else { 0.2 };
            let full = fx.render(&p, t, &hits);
            assert!(full.iter().any(|c| *c != [0; 3]));
            *fx.brightness_mut() = 50;
            assert_eq!(fx.render(&p, t, &hits), full.map(|c| c.map(|v| v.div_ceil(2))));
            *fx.brightness_mut() = 0;
            assert_eq!(fx.render(&p, t, &hits), [[0; 3]; 126]);
        }
        fx.kind = Kind::Flood;
        let mut hits = waves::Pulses::default();
        hits.base = Some([255, 128, 0]);
        *fx.brightness_mut() = 25;
        let mut restored: Effects = serde_json::from_value(serde_json::to_value(&fx).unwrap()).unwrap();
        assert_eq!(restored.render(&p, 0., &hits), [[64, 32, 0]; 126]);
        *restored.brightness_mut() = 101;
        assert!(!restored.valid());
    }
    #[test]
    fn flood_stays_filled_across_receiver_wait() {
        let mut fx = Effects::default();
        fx.kind = Kind::Flood;
        fx.flood.speed = 16;
        *fx.brightness_mut() = 50;
        let p = centers();
        let mut hits = waves::Pulses::default();
        hits.base = Some([255, 175, 24]);
        hits.push(&fx, pixel(4), 0.);
        let end = fx.lifetime() as f64;
        // Input is sampled before the F7 handshake, rendering follows it.
        hits.expire(&fx, end - 0.002);
        let settled = fx.render(&p, end + 0.002, &hits);
        assert_eq!(settled[pixel(4)], fx.dim(fx.flood.colors[0]));
        hits.push(&fx, pixel(89), end - 0.001);
        let overlapping = fx.render(&p, end + 0.002, &hits);
        hits.expire(&fx, end + 0.002);
        assert_eq!(overlapping, fx.render(&p, end + 0.002, &hits));
        assert_eq!(overlapping[pixel(4)], settled[pixel(4)]);
        assert_ne!(overlapping[pixel(89)], settled[pixel(89)]);
    }

    #[test]
    fn flood_replaces_background_in_order() {
        let mut fx = Effects::default();
        fx.kind = Kind::Flood;
        let p = centers();
        let mut hits = waves::Pulses::default();
        let a = pixel(4);
        let far = pixel(89);
        hits.push(&fx, a, 0.);
        let first = fx.render(&p, 0.2, &hits);
        assert_eq!(first[a], fx.flood.colors[0]);
        assert_eq!(first[far], [0; 3]);
        hits.push(&fx, far, 0.25);
        let second = fx.render(&p, 0.35, &hits);
        assert_eq!(second[a], fx.flood.colors[0]);
        assert_eq!(second[far], fx.flood.colors[1]);
        hits.expire(&fx, 3.);
        assert_eq!(fx.render(&p, 3., &hits), [fx.flood.colors[1]; 126]);
        hits.push(&fx, a, 4.);
        hits.push(&fx, a, 5.);
        assert_eq!(hits.items.last().unwrap().2, fx.flood.colors[0]);
    }

    #[test]
    fn one_hue_per_press_and_legacy_styles() {
        let mut fx = Effects::default();
        fx.kind = Kind::Shadow;
        fx.shadow.source = waves::Source::Random;
        let mut hits = waves::Pulses::default();
        hits.push(&fx, pixel(4), 0.);
        let color = hits.items[0].2;
        assert!(color.contains(&255) && color.contains(&0));
        let f = fx.render(&centers(), 0.3, &hits);
        assert_eq!(f[pixel(4)], color);
        assert_eq!(f[pixel(22)], color);
        let mut v = serde_json::to_value(&fx).unwrap();
        v.as_object_mut().unwrap().remove("flood");
        for key in ["source", "colors"] {
            v["shadow"].as_object_mut().unwrap().remove(key);
        }
        let old: Effects = serde_json::from_value(v).unwrap();
        assert!(old.valid() && old.shadow.source == waves::Source::Fixed);
        fx.shadow.colors.clear();
        assert!(!fx.valid());
    }

    #[test]
    fn physical_rings_and_fade() {
        let p = centers();
        let a = pixel(4);
        let d = pixel(7);
        assert_eq!(a, 64);
        assert!((p[d][0] - p[a][0] - 2.).abs() < 1e-5);
        let mut fx = Effects::default();
        assert_eq!(fx.render(&p, 1.5, &Default::default())[a], fx.palette[0]);
        assert_eq!(fx.render(&p, 4.5, &Default::default())[a], fx.palette[1]);
        fx.kind = Kind::Ripple;
        let mut hits = waves::Pulses::default();
        hits.push(&fx, a, 0.);
        let f = fx.render(&p, 2. / 6., &hits);
        assert_eq!(f[a], [0; 3]);
        assert_eq!(f[d], fx.ripple.color);
        fx.ripple.full = false;
        fx.ripple.radius = 1;
        assert_eq!(fx.render(&p, 2. / 6., &hits)[d], [0; 3]);
        fx.kind = Kind::Shadow;
        fx.shadow.dark = false;
        assert_eq!(fx.render(&p, 0., &hits)[a], fx.shadow.background);
        assert_eq!(fx.render(&p, 0.3, &hits)[d], fx.shadow.color);
        assert_eq!(fx.render(&p, 1.5, &hits)[a], fx.shadow.background);
        hits.push(&fx, pixel(44), 0.);
        assert_eq!(fx.render(&p, 0.3, &hits)[pixel(44)], fx.shadow.color);
    }
}
