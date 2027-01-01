use super::*;
impl Sequence {
    pub(in crate::dashboard::skyfall) fn decode(
        slot: u8,
        data: &[u8],
    ) -> Result<Self, &'static str> {
        let err = "Повреждённый или неизвестный формат макроса.";
        let mut bytes = data.iter().copied();
        let mut next = || bytes.next().ok_or(err);
        let repeat = u16::from_le_bytes([next()?, next()?]);
        let mut steps = vec![];
        while steps.len() <= 124 {
            let key = next()?;
            if key == 0 {
                break;
            }
            let flags = next()?;
            let (x, y) = if key == 249 {
                (next()? as i8, next()? as i8)
            } else {
                (0, 0)
            };
            let ms = if flags & 127 == 0 {
                u16::from_le_bytes([next()?, next()?])
            } else {
                (flags & 127) as u16
            };
            steps.push(Step {
                key,
                down: flags & 128 != 0,
                ms,
                x,
                y,
            });
        }
        if steps.is_empty() {
            return Err("Слот пуст.");
        }
        let m = Self {
            slot,
            name: format!("Макрос {}", slot + 1),
            repeat,
            steps,
        };
        if !data.starts_with(&m.encode()?) {
            return Err(err);
        }
        Ok(m)
    }

    pub(in crate::dashboard::skyfall) fn encode(&self) -> Result<Vec<u8>, &'static str> {
        if self.steps.is_empty() || self.repeat == 0 {
            return Err("Добавь события и число повторов");
        }
        let mut held = Vec::new();
        let mut b = self.repeat.to_le_bytes().to_vec();
        for s in &self.steps {
            if s.key != 249 {
                if !matches!(s.key,4..=115|224..=231|240..=244) || held.contains(&s.key) == s.down {
                    return Err("Проверь порядок нажатий и отпусканий");
                }
                if s.down {
                    held.push(s.key)
                } else {
                    held.retain(|k| *k != s.key)
                }
            }
            let ms = s.ms.max(1);
            let flag = if s.down && s.key != 249 { 128 } else { 0 };
            b.extend([s.key, flag | if ms <= 127 { ms as u8 } else { 0 }]);
            if s.key == 249 {
                b.extend([s.x as u8, s.y as u8])
            }
            if ms > 127 {
                b.extend(ms.to_le_bytes())
            }
        }
        if !held.is_empty() {
            return Err("Не все клавиши отпущены");
        }
        if b.len() > 250 {
            return Err("Макрос длиннее 248 байт");
        }
        Ok(b)
    }
}
fn usage(k: egui::Key) -> Option<u8> {
    use egui::Key::*;
    match k {
        ArrowLeft => Some(80),
        ArrowRight => Some(79),
        ArrowDown => Some(81),
        ArrowUp => Some(82),
        PageUp => Some(75),
        PageDown => Some(78),
        Space => Some(44),
        Backspace => Some(42),
        Delete => Some(76),
        Insert => Some(73),
        Escape => None,
        _ => (4..=78).chain(104..=115).find(|&id| label(id) == k.name()),
    }
}
impl Studio {
    fn capture(&mut self, ui: &mut Ui) {
        let zone = ui.allocate_response(vec2(ui.available_width(), 105.), Sense::click());
        ui.painter().rect_filled(zone.rect, 6, BACKGROUND);
        ui.painter().text(
            zone.rect.center(),
            Align2::CENTER_CENTER,
            "Запись · нажимай клавиши или щёлкай здесь. Esc — стоп",
            FontId::proportional(13.),
            SUN,
        );
        let stop = ui.button("Остановить").clicked()
            || ui.input(|i| !i.focused || i.key_pressed(egui::Key::Escape));
        let m = &mut self.data.macros[self.seq];
        ui.input(|i| {
            let mods = i.modifiers;
            let mut events = vec![];
            for (id, on) in [
                (224, mods.ctrl),
                (225, mods.shift),
                (226, mods.alt),
                (227, mods.command && !mods.ctrl),
            ] {
                if on != self.held.contains(&id) {
                    events.push((id, on))
                }
            }
            for e in &i.events {
                match *e {
                    egui::Event::Key {
                        physical_key,
                        key,
                        pressed,
                        repeat: false,
                        ..
                    } => {
                        if let Some(id) = usage(physical_key.unwrap_or(key)) {
                            events.push((id, pressed))
                        }
                    }
                    egui::Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        ..
                    } if zone.rect.contains(pos) || !pressed => {
                        events.push((240 + button as u8, pressed))
                    }
                    _ => {}
                }
            }
            for (key, down) in events {
                if self.held.contains(&key) == down
                    || down && m.steps.len() + self.held.len() >= 122
                {
                    continue;
                }
                if down {
                    self.held.push(key)
                } else {
                    self.held.retain(|v| *v != key)
                }
                if !self.fixed
                    && let Some(prev) = m.steps.last_mut()
                {
                    prev.ms = self.record.unwrap().elapsed().as_millis().clamp(1, 65535) as u16;
                }
                m.steps.push(Step {
                    key,
                    down,
                    ms: self.delay,
                    x: 0,
                    y: 0,
                });
                self.record = Some(Instant::now());
            }
        });
        if stop {
            for key in self.held.drain(..).rev() {
                m.steps.push(Step {
                    key,
                    down: false,
                    ms: self.delay,
                    x: 0,
                    y: 0,
                })
            }
            self.record = None;
            self.save()
        }
    }
    pub(super) fn macros(&mut self, ui: &mut Ui) {
        if self.record.is_some() {
            self.capture(ui);
            return;
        }
        ui.add_space(12.);
        ui.horizontal_top(|ui| {
            panel().show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(198.);
                    ui.set_min_height(355.);
                    ui.heading("Мои макросы");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::DragValue::new(&mut self.read_slot)
                                .range(1..=16)
                                .prefix("№ "),
                        );
                        if ui.button("Прочитать слот").clicked() {
                            self.confirm = Some(Job::ReadMacro(self.read_slot.max(1) - 1));
                        }
                    });
                    for (i, m) in self.data.macros.iter().enumerate() {
                        ui.selectable_value(
                            &mut self.seq,
                            i,
                            format!("{}   {}", m.slot + 1, m.name),
                        );
                    }
                    if ui
                        .add_enabled(
                            self.data.macros.len() < 16,
                            egui::Button::new("+ Создать макрос"),
                        )
                        .clicked()
                    {
                        self.seq = self.data.macros.len();
                        let slot = (0..16)
                            .find(|&n| !self.data.macros.iter().any(|m| m.slot == n))
                            .unwrap();
                        self.data.macros.push(Sequence {
                            slot,
                            name: format!("Макрос {}", slot + 1),
                            repeat: 1,
                            steps: vec![],
                        })
                    }
                });
            });
            ui.vertical(|ui| {
                if self.data.macros.is_empty() {
                    self.board(ui);
                    ui.label("Создай макрос, затем запиши действия или добавь их вручную.");
                    return;
                }
                let m = &mut self.data.macros[self.seq];
                let mut remove = false;
                ui.horizontal_wrapped(|ui| {
                    ui.text_edit_singleline(&mut m.name);
                    ui.label("Повторы");
                    ui.add(egui::DragValue::new(&mut m.repeat).range(1..=65535));
                    remove = ui.button("Удалить из списка").clicked();
                });
                ui.horizontal_wrapped(|ui| {
                    if ui.button("● Запись").clicked() {
                        self.held.clear();
                        self.record = Some(Instant::now());
                    }
                    if ui.button("+ Клавиша").clicked() {
                        for down in [true, false] {
                            m.steps.push(Step {
                                key: 4,
                                down,
                                ms: self.delay,
                                x: 0,
                                y: 0,
                            })
                        }
                    }
                    if ui.button("+ Мышь").clicked() {
                        for down in [true, false] {
                            m.steps.push(Step {
                                key: 240,
                                down,
                                ms: self.delay,
                                x: 0,
                                y: 0,
                            })
                        }
                    }
                    if ui.button("+ Сдвиг").clicked() {
                        m.steps.push(Step {
                            key: 249,
                            down: false,
                            ms: self.delay,
                            x: 0,
                            y: 0,
                        })
                    }
                    if ui.button("Очистить").clicked() {
                        m.steps.clear()
                    }
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.fixed, "Фиксировать интервал");
                    ui.add(
                        egui::DragValue::new(&mut self.delay)
                            .range(1..=65535)
                            .suffix(" мс"),
                    );
                    if ui.button("Для всех").clicked() {
                        for st in &mut m.steps {
                            st.ms = self.delay
                        }
                    }
                });
                let mut edit = None;
                let len = m.steps.len();
                egui::ScrollArea::vertical()
                    .max_height(320.)
                    .show(ui, |ui| {
                        for (i, st) in m.steps.iter_mut().enumerate() {
                            ui.push_id(i, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(format!("{:02}", i + 1));
                                    if st.key == 249 {
                                        ui.add(egui::DragValue::new(&mut st.x).prefix("X "));
                                        ui.add(egui::DragValue::new(&mut st.y).prefix("Y "));
                                    } else {
                                        let mouse = st.key >= 240;
                                        keyboard::choose(ui, "event", &mut st.key, mouse, false);
                                        let t = if st.down {
                                            "Нажать"
                                        } else {
                                            "Отпустить"
                                        };
                                        ui.toggle_value(&mut st.down, t);
                                    }
                                    ui.add(
                                        egui::DragValue::new(&mut st.ms)
                                            .range(1..=65535)
                                            .suffix(" мс"),
                                    );
                                    if i > 0 && ui.button("↑").clicked() {
                                        edit = Some((i, i - 1))
                                    }
                                    if i + 1 < len && ui.button("↓").clicked() {
                                        edit = Some((i, i + 1))
                                    }
                                    if ui.button("×").clicked() {
                                        edit = Some((i, i))
                                    }
                                });
                            });
                        }
                    });
                if let Some((i, j)) = edit {
                    if i == j {
                        m.steps.remove(i);
                    } else {
                        m.steps.swap(i, j)
                    }
                }
                match m.encode() {
                    Ok(bytes) => {
                        ui.label(format!("{} / 248 байт", bytes.len() - 2));
                        if ui.button("Записать в клавиатуру").clicked() {
                            self.confirm = Some(Job::Macro(m.slot, m.clone()))
                        }
                    }
                    Err(e) => {
                        ui.colored_label(MUTED, e);
                    }
                }
                if remove {
                    self.data.macros.remove(self.seq);
                    self.seq = 0;
                    self.save()
                }
            });
        });
    }
    pub(super) fn profiles(&mut self, ui: &mut Ui) {
        ui.add_space(16.);
        ui.columns(3, |cols| {
            for (i, u) in cols.iter_mut().enumerate() {
                panel().show(u, |ui| {
                    ui.set_width(ui.available_width() - 2.);
                    let active = self.data.config.profile as usize == i;
                    ui.colored_label(
                        if active { SUN } else { TEXT },
                        format!("{}  {}", LAYERS[i], if active { "· выбран" } else { "" }),
                    );
                    ui.text_edit_singleline(&mut self.data.names[i]);
                    if ui.button("Переключить").clicked() {
                        self.run(ui, Job::Switch(i as u8))
                    }
                    if ui.button("Открыть клавиши").clicked() {
                        self.layer = i as u8;
                        self.tab = 1;
                        self.run(ui, Job::ReadKeys(self.layer))
                    }
                });
            }
        });
        ui.add_space(20.);
        ui.heading("Профили назначений");
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("preset-layer")
                .selected_text(LAYERS[self.layer as usize])
                .show_ui(ui, |ui| {
                    for (i, name) in LAYERS.iter().enumerate() {
                        ui.selectable_value(&mut self.layer, i as u8, *name);
                    }
                });
            if ui.button("Прочитать слой").clicked() {
                self.run(ui, Job::ReadKeys(self.layer));
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.preset_name)
                    .hint_text("Название профиля")
                    .char_limit(30)
                    .desired_width(155.),
            );
            if ui
                .add_enabled(
                    self.maps[self.layer as usize].len() == 128
                        && !self.preset_name.trim().is_empty(),
                    egui::Button::new("Создать"),
                )
                .clicked()
            {
                let mut t: windows_sys::Win32::Foundation::SYSTEMTIME =
                    unsafe { std::mem::zeroed() };
                unsafe {
                    windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
                }
                self.data.presets.push(Preset {
                    name: std::mem::take(&mut self.preset_name),
                    date: format!(
                        "{:02}.{:02}.{} {:02}:{:02}",
                        t.wDay, t.wMonth, t.wYear, t.wHour, t.wMinute
                    ),
                    layer: self.layer,
                    bindings: self.maps[self.layer as usize].clone(),
                });
                self.save();
            }
        });
        if ui.button("Импорт SyncHUB в выбранный слой…").clicked()
            && let Some(path) = dialog(false)
        {
            match synchub::load(path, self.layer) {
                Ok(profile) => {
                    self.data.presets.push(profile);
                    self.message =
                        "Профиль добавлен на ПК. Для записи используй кнопку в таблице.".into();
                    self.problem = false;
                    self.save();
                }
                Err(e) => {
                    self.message = e.into();
                    self.problem = true;
                }
            }
        }
        let mut remove = None;
        egui::Grid::new("saved-profiles")
            .striped(true)
            .show(ui, |ui| {
                for t in [
                    "Название профиля",
                    "Создан",
                    "Слой",
                    "Запись",
                    "Экспорт",
                    "Действия",
                ] {
                    ui.label(t);
                }
                ui.end_row();
                for (i, p) in self.data.presets.iter_mut().enumerate() {
                    ui.add(
                        egui::TextEdit::singleline(&mut p.name)
                            .char_limit(30)
                            .desired_width(165.),
                    );
                    ui.label(&p.date);
                    ui.label(LAYERS[p.layer as usize]);
                    if ui.button("Записать").clicked() {
                        self.confirm = Some(Job::Restore(p.layer, p.bindings.clone()));
                    }
                    if ui.button("JSON SyncHUB").clicked() {
                        match synchub::encode(p) {
                            Ok(bytes) => {
                                if let Some(path) = dialog(true) {
                                    self.problem = fs::write(path, bytes).is_err();
                                    self.message = if self.problem {
                                        "Ошибка экспорта"
                                    } else {
                                        "Экспортирован JSON назначений"
                                    }
                                    .into();
                                }
                            }
                            Err(e) => {
                                self.problem = true;
                                self.message = e.into();
                            }
                        }
                    }
                    if ui.button("Удалить").clicked() {
                        remove = Some(i);
                    }
                    ui.end_row();
                }
            });
        if let Some(i) = remove {
            self.data.presets.remove(i);
            self.save();
        }
        ui.heading("Копии назначений");
        ui.label("Прочитай нужный слой во вкладке «Клавиатура», затем сохрани его здесь. Восстановление — по одной клавише.");
        ui.horizontal_wrapped(|ui| {
            for (i, t) in LAYERS.iter().enumerate() {
                let present = !self.data.snapshots[i].is_empty();
                if ui
                    .add_enabled(
                        self.maps[i].len() == 128,
                        egui::Button::new(format!(
                            "{} · {t}",
                            if present {
                                "Обновить"
                            } else {
                                "Сохранить"
                            }
                        )),
                    )
                    .clicked()
                {
                    self.data.snapshots[i] = self.maps[i].clone();
                    self.save()
                }
            }
        });
        ui.separator();
        ui.heading("Локальная библиотека");
        ui.label("Копии назначений, эффекты, рисунки, имена профилей и макросы my-devices. Импорт не записывает данные на клавиатуру.");
        ui.horizontal(|ui| {
            if ui.button("Экспорт…").clicked()
                && let Some(path) = dialog(true)
            {
                self.message = if self.data.save(path).is_ok() {
                    "Экспорт завершён"
                } else {
                    "Ошибка экспорта"
                }
                .into();
            }
            if ui.button("Импорт…").clicked()
                && let Some(path) = dialog(false)
            {
                if let Some(d) = Workspace::load(path) {
                    self.data = d;
                    self.data.resume_effect = false;
                    self.seq = 0;
                    self.message = "Импортировано в редактор".into()
                } else {
                    self.message = "Некорректная библиотека".into()
                }
            }
        });
    }
}
fn dialog(save: bool) -> Option<PathBuf> {
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    let mut path = vec![0u16; 32768];
    let filter: Vec<_> = "Библиотека Skyfall\0*.json\0Все файлы\0*.*\0\0"
        .encode_utf16()
        .collect();
    let ext: Vec<_> = "json\0".encode_utf16().collect();
    unsafe {
        let mut d: OPENFILENAMEW = std::mem::zeroed();
        d.lStructSize = size_of_val(&d) as _;
        d.hwndOwner = windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
        d.lpstrFile = path.as_mut_ptr();
        d.nMaxFile = path.len() as _;
        d.lpstrFilter = filter.as_ptr();
        d.lpstrDefExt = ext.as_ptr();
        d.Flags = OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST
            | OFN_EXPLORER
            | if save {
                OFN_OVERWRITEPROMPT
            } else {
                OFN_FILEMUSTEXIST
            };
        let ok = if save {
            GetSaveFileNameW(&mut d)
        } else {
            GetOpenFileNameW(&mut d)
        };
        if ok == 0 {
            return None;
        }
    }
    Some(PathBuf::from(String::from_utf16_lossy(
        &path[..path.iter().position(|v| *v == 0)?],
    )))
}
