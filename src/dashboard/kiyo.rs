use super::*;
mod ai;
mod cover;
mod cube;
mod driver;
mod effects;
mod port;
pub(super) use port::current_path;
mod profiles;
use driver::{Control, Event, LABELS, Mode, Session};

const OUTPUT_MODES: [(i32, i32); 3] = [(1080, 30), (720, 60), (720, 30)];

#[derive(Default)]
pub(super) struct CameraPage {
    device: Option<String>,
    users: Option<Vec<(u32, String)>>,
    users_at: Option<Instant>,
    port_events: Option<Receiver<port::Update>>,
    port_busy: bool,
    port_note: Option<String>,
    status: u32,
    library: profiles::Library,
    tab: usize,
    filter_tab: usize,
    effects: effects::Effects,
    ai: ai::Ai,
    cover: cover::Cover,
    comparison: Option<effects::Compare>,
    received: Option<Instant>,
    age_sample: Option<(Instant, u128)>,
    retry: Option<Instant>,
    attempts: u8,
    mic: headphones::Endpoint,
    session: Option<Session>,
    controls: [Option<Control>; 19],
    modes: Vec<Mode>,
    mode: Option<Mode>,
    actual: Option<Mode>,
    fps: Option<f64>,
    texture: Option<egui::TextureHandle>,
    preview: bool,
    shared: bool,
    output: Option<u32>,
    mirror: bool,
    ready: bool,
    refocusing: bool,
    error: Option<String>,
}
impl CameraPage {
    pub(super) fn watching(ctx: &Context) -> Self {
        Self {
            port_events: Some(port::watch(ctx.clone())),
            port_busy: true,
            ..Self::default()
        }
    }
    pub(super) fn poll_port(&mut self) {
        while let Some(event) = self.port_events.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.close();
            self.device = None;
            self.controls = Default::default();
            self.status = 0;
            self.error = None;
            self.port_busy = matches!(event, port::Update::Changing | port::Update::Absent);
            self.port_note = match event {
                port::Update::Changing => Some("Проверяю USB-порт и привязку Virtual Kiyo…".into()),
                port::Update::Absent => Some("Подключи Razer Kiyo к USB.".into()),
                port::Update::Ready(0) => None,
                port::Update::Ready(1) => {
                    Some("Windows не переключила интерфейс. Переподключи Kiyo в этот же порт для скрытия.".into())
                }
                port::Update::Ready(2) => Some("Для этого порта выбрана видимая Razer Kiyo.".into()),
                port::Update::Ready(3) => Some("Автопривязка Virtual Kiyo выключена.".into()),
                port::Update::Ready(code) if code as u32 == 0x80070034 => Some("Подключено несколько Kiyo. Оставь одну для перепривязки.".into()),
                port::Update::Ready(code) => Some(format!(
                    "Ошибка привязки Virtual Kiyo ({code:08X}). Проверь подключение и доступ к камере."
                )),
            };
        }
    }
    pub fn close(&mut self) {
        self.comparison = None;
        self.session = None;
        self.refocusing = false;
        self.received = None;
        self.age_sample = None;
        self.retry = None;
        self.attempts = 0;
        self.library.cancel();
        self.texture = None;
        self.preview = false;
        self.actual = None;
        self.fps = None;
        self.ready = false;
    }
    fn open(&mut self, ctx: &Context, preview: bool) {
        self.close();
        self.preview = preview && self.mode.is_some();
        self.error = None;
        self.session = Some(Session::bound(
            ctx.clone(),
            self.mode.filter(|_| self.preview),
            self.device.clone().filter(|_| self.preview),
            self.preview && self.shared,
        ));
    }
    fn poll(&mut self, ctx: &Context) {
        if let Some(when) = self.retry {
            if when > Instant::now() {
                ctx.request_repaint_after(when.saturating_duration_since(Instant::now()));
                return;
            }
            let attempts = self.attempts;
            self.open(ctx, true);
            self.attempts = attempts;
        }
        if self.preview {
            ctx.request_repaint_after(Duration::from_millis(200));
            if self
                .received
                .is_some_and(|t| t.elapsed() > Duration::from_secs(1))
            {
                self.texture = None;
                if let Some(c) = &mut self.comparison {
                    c.texture = None;
                }
                self.fps = None;
            }
        }
        let Some(session) = &self.session else { return };
        let events: Vec<_> = session.events.try_iter().collect();
        for event in events {
            match event {
                Event::Device(id, status) => {
                    self.device = Some(id);
                    self.status = status;
                }
                Event::Ready(modes, controls) => {
                    self.ready = true;
                    self.controls = controls;
                    self.modes = modes;
                    self.mode = self
                        .mode
                        .and_then(|old| self.modes.iter().find(|m| m.same(old)).copied())
                        .or_else(|| {
                            self.modes
                                .iter()
                                .find(|m| {
                                    m.width == 1920 && m.height == 1080 && m.format == driver::MJPG
                                })
                                .copied()
                        })
                        .or_else(|| self.modes.first().copied());
                    self.apply_pending();
                }
                Event::Stream(m) => self.actual = Some(m),
                Event::Rate(fps) => self.fps = Some(fps),
                Event::AutoValue(i, value) => {
                    if let Some(p) = &mut self.controls[i]
                        && p.flags == 1
                    {
                        p.value = value;
                    }
                }
                Event::Focusing => self.refocusing = true,
                Event::Refocused(p, ok) => {
                    self.refocusing = false;
                    if let Some(p) = p {
                        self.controls[16] = Some(p);
                    }
                    if !ok {
                        self.error = Some(
                            "Не удалось подтвердить резкость. Проверь «Авто» и повтори при хорошем освещении."
                                .into(),
                        );
                    }
                }
                Event::Updated(i, p, ok) => {
                    self.controls[i] = p;
                    if !ok {
                        self.error = Some(format!(
                            "Камера не подтвердила настройку «{}». Обнови данные.",
                            LABELS[i]
                        ));
                    }
                }
                Event::Error(e, retry) => {
                    self.ready = false;
                    self.library.cancel();
                    self.received = None;
                    self.age_sample = None;
                    self.texture = None;
                    self.comparison = None;
                    if self.preview && self.attempts < 3 && retry {
                        let delay = 1 << self.attempts;
                        self.attempts += 1;
                        self.retry = Some(Instant::now() + Duration::from_secs(delay));
                        self.error =
                            Some(format!("{e} Повтор {}/3 через {delay} с.", self.attempts));
                        ctx.request_repaint_after(Duration::from_secs(delay));
                    } else {
                        self.preview = false;
                        self.error = Some(e);
                    }
                    self.actual = None;
                    self.fps = None;
                    return;
                }
            }
        }
        if self.preview
            && let Some(session) = &self.session
            && let Ok((stamp, size, pixels)) = session.frames.try_recv()
            && stamp.elapsed() < Duration::from_secs(1)
        {
            self.received = Some(stamp);
            self.attempts = 0;
            if self
                .age_sample
                .is_none_or(|(t, _)| t.elapsed() >= Duration::from_secs(1))
            {
                self.age_sample = Some((Instant::now(), stamp.elapsed().as_millis()));
            }
            if let Some(cmp) = &mut self.comparison {
                cmp.update(ctx);
            }
            let image = egui::ColorImage::new(size, pixels);
            match &mut self.texture {
                Some(t) if t.resolution() == size => {
                    t.set_partial([0, 0], image, Default::default());
                }
                _ => {
                    self.texture = Some(ctx.load_texture("kiyo-preview", image, Default::default()))
                }
            }
        }
    }
    pub fn show(&mut self, ui: &mut Ui) -> bool {
        if self.output.is_none() {
            self.output = Some(unsafe { driver::kiyo_output() });
            self.shared = true;
            self.effects = effects::Effects::load();
            match ai::Ai::read() {
                Ok(v) => self.ai = v,
                Err(e) => self.error = Some(e),
            }
            match cover::Cover::read(false) {
                Ok(Some(c)) => self.cover = c,
                Err(e) => self.error = Some(e),
                _ => {}
            }
        }
        if !self.port_busy && self.session.is_none() {
            self.open(ui.ctx(), false)
        }
        self.poll(ui.ctx());
        let mut back = false;
        ui.horizontal_wrapped(|ui| {
            back = ui.button("← Устройства").clicked();
            ui.heading("Razer Kiyo");
            if self.ready {
                ui.colored_label(READY, "Подключена");
            } else if self.error.is_none() && self.port_note.is_none() {
                ui.spinner();
            }
            if !self.port_busy && ui.button("Обновить").clicked() {
                self.open(ui.ctx(), self.preview)
            }
        });
        ui.add_space(GUTTER);
        if let Some(note) = &self.port_note {
            ui.colored_label(SUN, note);
        }
        if self.port_busy {
            return back;
        }
        if self.status & 2 != 0 {
            ui.colored_label(SUN,"Для Virtual Kiyo Windows требует перезагрузку. Пока доступен прямой просмотр Razer Kiyo.");
        }
        if let Some(e) = &self.error {
            ui.colored_label(SUN, e);
            ui.add_space(8.);
        }
        if ui.available_width() >= 890. {
            ui.columns(2, |cols| {
                self.view(&mut cols[0]);
                self.settings(&mut cols[1]);
            });
        } else {
            self.view(ui);
            ui.add_space(GUTTER);
            self.settings(ui);
        }
        back
    }
    fn view(&mut self, ui: &mut Ui) {
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.heading(if self.preview {
                    "Предпросмотр"
                } else {
                    "Веб-камера"
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.preview && self.texture.is_some() {
                        ui.colored_label(READY, "●  Камера включена");
                    } else {
                        ui.colored_label(MUTED, "RZ19-0232");
                    }
                });
            });
            ui.add_space(10.);
            let width = ui.available_width();
            if let Some(compare) = &self.comparison {
                let (bounds, _) = ui.allocate_exact_size(
                    vec2(width, (width * 9. / 8.).min(516.) + 8.),
                    Sense::hover(),
                );
                let [before, after] = comparison_rects(bounds);
                preview_frame(
                    ui,
                    before,
                    compare.texture.as_ref(),
                    self.mirror,
                    Some("До"),
                );
                preview_frame(ui, after, self.texture.as_ref(), self.mirror, Some("После"));
            } else {
                let (rect, _) =
                    ui.allocate_exact_size(vec2(width, (width * 0.71).min(380.)), Sense::hover());
                if self.preview {
                    preview_frame(ui, rect, self.texture.as_ref(), self.mirror, None);
                } else {
                    model(ui.painter(), rect);
                }
            }
            ui.add_space(10.);
            ui.horizontal_wrapped(|ui| {
                let label = if self.preview {
                    "Остановить"
                } else {
                    "Предпросмотр"
                };
                if ui
                    .add_enabled(
                        self.preview || (self.ready && self.mode.is_some()),
                        egui::Button::new(RichText::new(label).color(BACKGROUND).strong())
                            .fill(if self.preview { READY } else { SUN })
                            .min_size(vec2(138., 32.)),
                    )
                    .clicked()
                {
                    self.open(ui.ctx(), !self.preview);
                }
                ui.checkbox(&mut self.mirror, "Зеркало превью");
                self.before_button(ui);
            });
            ui.add_space(8.);
            ui.separator();
            self.capture_settings(ui);
        });
        ui.add_space(GUTTER);

        if self
            .users_at
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(800))
        {
            self.users = crate::activity::cameras();
            self.users_at = Some(Instant::now());
        }
        ui.ctx().request_repaint_after(Duration::from_millis(800));
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Камеру используют");
            match &self.users {
                None => {
                    ui.colored_label(MUTED, "Нет данных Windows");
                }
                Some(items) if items.is_empty() => {
                    ui.colored_label(MUTED, "Активных приложений нет");
                }
                Some(items) => {
                    for (output, app) in items {
                        let source = match output {
                            0 => "Razer Kiyo · напрямую",
                            1 => "Virtual Kiyo",
                            2 => "Virtual Kiyo 2",
                            _ => "Virtual Kiyo 3",
                        };
                        ui.horizontal_wrapped(|ui| {
                            ui.colored_label(
                                READY,
                                if app == "my-devices" {
                                    "my-devices · превью"
                                } else {
                                    app
                                },
                            );
                            ui.label(source);
                        });
                    }
                }
            }
        });
        ui.add_space(GUTTER);
        self.mic.kiyo(ui);
        ui.add_space(GUTTER);
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.strong("Кольцевая подсветка");
            ui.label("Поверни кольцо по часовой стрелке, чтобы сделать свет ярче, или обратно, чтобы приглушить.");
        });
    }
    fn set_output(&mut self, ctx: &Context, value: u32) -> bool {
        let old = self.output.unwrap_or(0);
        if value == old {
            return true;
        }
        let hr = unsafe { driver::kiyo_set_output(value) };
        if hr < 0 {
            self.error = Some(format!(
                "Не удалось сохранить настройки Virtual Kiyo ({hr:08X})."
            ));
            return false;
        }
        self.output = Some(value);
        if old & 3 != value & 3 && self.preview {
            self.open(ctx, true);
        }
        true
    }

    fn output_mode(&self, value: u32) -> Option<Mode> {
        if value > 15 {
            return None;
        }
        let &(h, f) = OUTPUT_MODES.get((value & 3) as usize)?;
        self.modes.iter().copied().find(|m| {
            m.format == driver::MJPG
                && m.height == h
                && m.width == h * 16 / 9
                && (m.fps() - f as f64).abs() < 0.01
        })
    }

    fn capture_settings(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            let old = self.shared;

            ui.selectable_value(&mut self.shared, true, "Virtual Kiyo");
            ui.selectable_value(&mut self.shared, false, "Razer Kiyo · напрямую");
            if old != self.shared && self.preview {
                self.open(ui.ctx(), true);
            } else if old != self.shared && !self.ready {
                self.open(ui.ctx(), false);
            }
        });
        if self.shared {
            let old = self.output.unwrap_or(0);
            let mut value = old;
            ui.strong("Выход для всех приложений");
            ui.horizontal_wrapped(|ui| {
                for (i, (h, f)) in OUTPUT_MODES.into_iter().enumerate() {
                    if self.output_mode(i as u32).is_some()
                        && ui
                            .selectable_label(value & 3 == i as u32, format!("{h}p{f}"))
                            .clicked()
                    {
                        value = (value & !3) | i as u32;
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                for (flag, label) in [(4, "Отразить видео"), (8, "Чёрно-белое")]
                {
                    let mut enabled = value & flag != 0;
                    if ui.checkbox(&mut enabled, label).changed() {
                        value ^= flag;
                    }
                }
            });
            if value != old {
                self.set_output(ui.ctx(), value);
            }
            ui.small(if self.status & 1 == 0 {
                "Razer Kiyo видна в списке камер DirectShow."
            } else {
                "Razer Kiyo скрыта из обычного списка DirectShow."
            });
            ui.small("Фильтры действуют сразу. После смены режима заново открой камеру в других приложениях.");
        } else {
            ui.small("Прямой просмотр занимает физическую камеру. Для совместной работы выбери Virtual Kiyo.");
            ui.strong("Режим захвата");
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(MUTED, "MJPEG");
                for (i, (h, f)) in OUTPUT_MODES.into_iter().enumerate() {
                    if let Some(m) = self.output_mode(i as u32)
                        && ui
                            .selectable_label(self.mode == Some(m), format!("{h}p{f}"))
                            .clicked()
                        && self.mode != Some(m)
                    {
                        self.mode = Some(m);
                        if self.preview {
                            self.open(ui.ctx(), true);
                            return;
                        }
                    }
                }
            });
            if let Some(current) = self.mode {
                let mut selected = current;
                ui.columns(3, |cols| {
                    for (axis, (col, title)) in cols
                        .iter_mut()
                        .zip(["Формат", "Разрешение", "Кадров в секунду"])
                        .enumerate()
                    {
                        col.colored_label(MUTED, title);
                        let choices = options(&self.modes, selected, axis);
                        egui::ComboBox::from_id_salt(("kiyo", axis))
                            .width(col.available_width())
                            .selected_text(axis_label(selected, axis))
                            .show_ui(col, |ui| {
                                for m in choices {
                                    let text = axis_label(m, axis);
                                    if ui
                                        .selectable_label(text == axis_label(selected, axis), text)
                                        .clicked()
                                    {
                                        selected = m;
                                    }
                                }
                            });
                    }
                });
                if selected != current {
                    self.mode = Some(selected);
                    if self.preview {
                        self.open(ui.ctx(), true);
                    }
                }
            } else if self.ready {
                ui.colored_label(SUN, "Нет доступных режимов захвата");
            }
        }
        ui.add_space(6.);
        if let Some(m) = self.actual.filter(|_| self.texture.is_some()) {
            let matched = if self.shared {
                let (h, f) = OUTPUT_MODES[(self.output.unwrap_or(0) & 3) as usize];
                m.height == h && (m.fps() - f as f64).abs() < 0.01
            } else {
                self.mode.is_some_and(|requested| requested.same(m))
            };
            ui.colored_label(
                if matched { READY } else { SUN },
                format!("Камера  ·  {}", m.label()),
            );
            if !matched {
                ui.colored_label(SUN, "Драйвер согласовал другой режим");
            }
            if let Some((_, age)) = self.age_sample.filter(|_| self.texture.is_some()) {
                ui.small(format!("Возраст кадра · {age} мс")).on_hover_text(
                    "От получения кадра до обработки в интерфейсе. Обновляется раз в секунду.",
                );
            }
            if let Some(rate) = self.fps {
                let differs = (rate - m.fps()).abs() > m.fps() * 0.1;
                ui.colored_label(if differs {SUN} else {READY},format!("Поступает {rate:.1} к/с  ·  превью до 30 к/с"))
                        .on_hover_text("Число кадров потока за секунду. Отклонение от режима камеры больше 10% выделено жёлтым.");
            } else {
                ui.small("Измеряем частоту потока…");
            }
        } else if self.preview {
            ui.small("Ожидание первого кадра…");
        } else {
            ui.small("Захват остановлен. Включи предпросмотр для проверки режима.");
        }
    }
    fn settings(&mut self, ui: &mut Ui) {
        if !self.ready {
            return;
        }
        self.profiles(ui);
        if !self.ready || (self.shared && !self.effect_tabs(ui)) {
            return;
        }
        for (title, ids) in [
            ("Объектив", &[16usize, 13, 10, 11, 12, 15][..]),
            ("Свет и цвет", &[14, 9, 7, 0, 1, 3, 4, 2, 5, 6][..]),
            ("Коррекция", &[17, 18, 8][..]),
        ] {
            if !ids.iter().any(|&i| self.controls[i].is_some()) {
                continue;
            }
            panel().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.heading(title);
                    if ids.contains(&16)
                        && let Some(focus) = self.controls[16]
                        && focus.caps & 3 == 3
                    {
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            let label = if self.refocusing {
                                "Фокусировка…"
                            } else {
                                "Перефокусировать"
                            };
                            if ui
                                .add_enabled(
                                    self.preview && focus.can_refocus() && !self.refocusing,
                                    egui::Button::new(label),
                                )
                                .on_disabled_hover_text("Включи предпросмотр и «Авто».")
                                .on_hover_text("Смотри в центр кадра. На несколько секунд фокус изменится во всех приложениях.")
                                .clicked()
                            {
                                self.error = None;
                                self.refocusing =
                                    self.session.as_ref().is_some_and(Session::refocus);
                                if !self.refocusing {
                                    self.error = Some("Камера недоступна. Обнови данные.".into());
                                }
                            }
                        });
                    }
                });
                ui.add_space(5.);
                for &i in ids {
                    if let Some(p) = &mut self.controls[i]
                        && row(ui, i, p)
                        && let Some(session) = &self.session
                    {
                        self.error = None;
                        session.apply((i, *p));
                    }
                }
                if ids.contains(&13) && self.controls[13].is_some_and(|p| p.value == p.min) {
                    ui.small("Для сдвига кадра сначала увеличь масштаб.");
                }
            });
            ui.add_space(GUTTER);
        }
        if self.controls.iter().all(Option::is_none) {
            ui.label("Драйвер не сообщил доступные настройки.");
        }
    }
}
fn axis_label(m: Mode, axis: usize) -> String {
    match axis {
        0 => m.codec(),
        1 => m.resolution(),
        _ => m.rate(),
    }
}

// Only offer combinations returned by this camera. Prefer the previous
// resolution and interval when changing format, then the nearest frame rate.
fn options(modes: &[Mode], selected: Mode, axis: usize) -> Vec<Mode> {
    let mut choices: Vec<Mode> = Vec::new();
    for &m in modes {
        if axis >= 1 && m.format != selected.format {
            continue;
        }
        if axis >= 2 && (m.width, m.height) != (selected.width, selected.height) {
            continue;
        }
        let rank = |v: Mode| {
            (
                (v.width, v.height) != (selected.width, selected.height),
                (v.width as i64 * v.height as i64)
                    .abs_diff(selected.width as i64 * selected.height as i64),
                (v.fps() - selected.fps()).abs(),
            )
        };
        if let Some(old) = choices.iter_mut().find(|v| match axis {
            0 => v.format == m.format,
            1 => (v.width, v.height) == (m.width, m.height),
            _ => v.interval == m.interval,
        }) {
            if rank(m) < rank(*old) {
                *old = m;
            }
        } else {
            choices.push(m);
        }
    }
    choices
}

fn comparison_rects(bounds: Rect) -> [Rect; 2] {
    let height = ((bounds.height() - 8.) * 0.5).min(bounds.width() * 9. / 16.);
    let size = vec2(height * 16. / 9., height);
    let offset = vec2(0., height * 0.5 + 4.);
    [
        Rect::from_center_size(bounds.center() - offset, size),
        Rect::from_center_size(bounds.center() + offset, size),
    ]
}

fn preview_frame(
    ui: &Ui,
    rect: Rect,
    texture: Option<&egui::TextureHandle>,
    mirror: bool,
    label: Option<&str>,
) {
    let painter = ui.painter();
    if let Some(t) = texture {
        let size = t.resolution_vec2();
        let scale = (rect.width() / size.x).min(rect.height() / size.y);
        let uv = if mirror {
            Rect {
                min: pos2(1., 0.),
                max: pos2(0., 1.),
            }
        } else {
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.))
        };
        painter.image(
            t.id(),
            Rect::from_center_size(rect.center(), size * scale),
            uv,
            Color32::WHITE,
        );
    } else {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "Ожидание кадра…",
            FontId::proportional(16.),
            MUTED,
        );
    }
    if let Some(label) = label {
        let badge = Rect::from_min_size(rect.min + vec2(8., 8.), vec2(58., 24.));
        painter.rect_filled(badge, 6., Color32::from_black_alpha(185));
        painter.text(
            badge.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(13.),
            Color32::WHITE,
        );
    }
}

#[test]
fn comparison_keeps_both_frames_visible() {
    for w in [360., 500., 800.] {
        let bounds = Rect::from_min_size(pos2(23., 74.), vec2(w, 524.));
        let [a, b] = comparison_rects(bounds);
        assert!(bounds.contains_rect(a) && bounds.contains_rect(b));
        assert_eq!(a.size(), b.size());
        assert!((a.aspect_ratio() - 16. / 9.).abs() < 0.001);
        assert_eq!(b.top() - a.bottom(), 8.);
    }
}

const RESET_WIDTH: f32 = 28.;
const AUTO_WIDTH: f32 = 60.;

// Reserve the same space for numeric editing, including suffixes like "6500 K".
fn size_slider(ui: &mut Ui, auto_column: bool) {
    let gap = ui.spacing().item_spacing.x;
    let auto = if auto_column { AUTO_WIDTH + gap } else { 0. };
    ui.spacing_mut().interact_size.x = 64.;
    ui.spacing_mut().slider_width =
        (ui.available_width() - 64. - RESET_WIDTH - auto - 2. * gap).max(48.);
}

fn reset_button(ui: &mut Ui, enabled: bool, default: impl std::fmt::Display) -> bool {
    let hint = format!("Сбросить до значения по умолчанию · {default}");
    let r = ui.add_enabled(
        enabled,
        egui::Button::new("").min_size(vec2(RESET_WIDTH, 24.)),
    );
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, &hint));
    let c = r.rect.center();
    let color = if !enabled {
        Color32::from_rgb(107, 129, 147)
    } else if r.hovered() {
        SUN
    } else {
        Color32::from_rgb(179, 207, 228)
    };
    let stroke = Stroke::new(1.6, color);
    let arc = (0..=24)
        .map(|j| {
            let a = 3.30 + 5.30 * j as f32 / 24.;
            c + vec2(a.cos(), a.sin()) * 5.7
        })
        .collect::<Vec<_>>();
    let tip = arc[0];
    ui.painter().add(egui::Shape::line(arc, stroke));
    ui.painter().add(egui::Shape::line(
        vec![tip + vec2(-0.6, -4.), tip, tip + vec2(4., -0.7)],
        stroke,
    ));
    r.on_disabled_hover_text(&hint)
        .on_hover_text(&hint)
        .clicked()
}

fn row(ui: &mut Ui, id: usize, p: &mut Control) -> bool {
    let mut send = false;
    ui.horizontal(|ui| {
        let label = ui
            .allocate_ui_with_layout(
                vec2(131., 26.),
                egui::Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_width(131.);
                    ui.label(LABELS[id])
                },
            )
            .inner;
        if id < 17 {
            label.on_hover_text(format!(
                "Диапазон {}…{} · шаг {} · по умолчанию {}",
                p.min, p.max, p.step, p.initial
            ));
        } else if id == 18 {
            label.on_hover_text("При слабом свете длинная выдержка может снизить частоту кадров.");
        }
        if id == 17 {
            for (v, name) in ["Выкл.", "50 Гц", "60 Гц"].iter().enumerate() {
                send |= ui.selectable_value(&mut p.value, v as i32, *name).changed();
            }
        } else if p.min == 0 && p.max == 1 {
            let mut checked = p.value != 0;
            if ui.checkbox(&mut checked, "Включено").changed() {
                p.value = i32::from(checked);
                send = true;
            }
        } else {
            let auto = p.caps & 1 != 0;
            let previous = ui.spacing().interact_size.x;
            size_slider(ui, true);
            let r = ui.add_enabled(
                p.flags != 1 && p.caps & 2 != 0,
                egui::Slider::new(&mut p.value, p.min..=p.max)
                    .step_by(p.step.max(1) as f64)
                    .suffix(if id == 7 {
                        " K"
                    } else if id == 13 {
                        "%"
                    } else {
                        ""
                    }),
            );
            send = r.drag_stopped() || (r.changed() && !r.dragged());
            ui.spacing_mut().interact_size.x = previous;
            ui.allocate_ui_with_layout(
                vec2(AUTO_WIDTH, 24.),
                egui::Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_width(AUTO_WIDTH);
                    if auto {
                        let mut enabled = p.flags == 1;
                        if ui
                            .add_enabled(p.caps & 2 != 0, egui::Checkbox::new(&mut enabled, "Авто"))
                            .changed()
                        {
                            p.flags = if enabled { 1 } else { 2 };
                            send = true;
                        }
                    }
                },
            );
            if reset_button(
                ui,
                p.flags != 1 && p.caps & 2 != 0 && p.value != p.initial,
                p.initial,
            ) {
                p.value = p.initial;
                send = true;
            }
        }
    });
    send
}

#[test]
fn choices_obey_camera_combinations() {
    let fast = Mode {
        index: 1,
        width: 1280,
        height: 720,
        interval: 166666,
        format: driver::MJPG,
    };
    let hd = Mode {
        width: 1920,
        height: 1080,
        interval: 333333,
        ..fast
    };
    let avc = Mode {
        format: u32::from_le_bytes(*b"H264"),
        interval: 333333,
        ..fast
    };
    let modes = [
        fast,
        hd,
        avc,
        Mode {
            interval: 500000,
            ..avc
        },
    ];
    assert_eq!(options(&modes, fast, 0), [fast, avc]);
    assert_eq!(options(&modes, fast, 1), [fast, hd]);
    assert_eq!(options(&modes, hd, 2), [hd]);
}

#[test]
fn camera_layout_fits_and_does_not_start_capture() {
    let ctx = Context::default();
    let mode = Mode {
        width: 1920,
        height: 1080,
        interval: 333333,
        format: driver::MJPG,
        index: 0,
    };
    let mut page = CameraPage {
        modes: vec![mode],
        device: Some("mock".into()),
        output: Some(0),
        mode: Some(mode),
        ready: true,
        ..Default::default()
    };
    page.library.loaded = true;
    for i in [0, 1, 3, 4, 7, 8, 9, 10, 11, 13, 14, 16, 17, 18] {
        page.controls[i] = Some(Control {
            min: 0,
            max: if matches!(i, 8 | 18) { 1 } else { 255 },
            step: 1,
            caps: 3,
            flags: 2,
            ..Default::default()
        });
    }
    for (width, shared) in [
        (440., false),
        (524., false),
        (1064., false),
        (440., true),
        (524., true),
    ] {
        page.shared = shared;
        for tab in 0usize..=if shared { 5 } else { 0 } {
            page.tab = if tab > 3 { 1 } else { tab };
            page.filter_tab = tab.saturating_sub(3usize);
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1400.))),
                    ..Default::default()
                },
                |ui| {
                    page.view(ui);
                    page.settings(ui);
                    assert!(ui.min_rect().width() <= width + 1., "{:?}", ui.min_rect());
                },
            );
            output.textures_delta.clear();
            assert!(page.session.is_none());
        }
    }
}
fn model(p: &Painter, rect: Rect) {
    let s = (rect.height() / 350.).min(rect.width() / 340.);
    let at = |x: f32, y: f32| rect.center() + vec2(x, y) * s;
    let c = |r, g, b| Color32::from_rgb(r, g, b);
    let dark = c(9, 16, 24);
    let rim = c(84, 111, 134);
    let box_at = |x: f32, y: f32, w: f32, h: f32, r: f32, color| {
        p.rect_filled(
            Rect::from_center_size(at(x, y), vec2(w, h) * s),
            r * s,
            color,
        )
    };
    // Folding clip, hinge and the bevel along the front edge.
    box_at(0., 149., 244., 36., 11., dark);
    box_at(0., 144., 242., 33., 10., rim);
    box_at(0., 147., 240., 31., 9., c(39, 55, 72));
    box_at(0., 159., 222., 4., 2., BACKGROUND);
    box_at(0., 117., 132., 39., 8., dark);
    box_at(0., 118., 119., 35., 6., c(51, 70, 89));
    box_at(0., 130., 106., 4., 2., rim);
    let center = at(0., -27.);
    let circle = |r: f32, color| p.circle_filled(center, r * s, color);
    let ring = |r: f32, w: f32, color| p.circle_stroke(center, r * s, Stroke::new(w * s, color));
    circle(142., dark);
    circle(139., rim);
    circle(137., c(36, 51, 66));
    for i in 0..180 {
        let a = std::f32::consts::TAU * i as f32 / 180.;
        let d = Vec2::angled(a) * s;
        p.line_segment([center + d * 131., center + d * 136.], Stroke::new(s, rim));
    }
    circle(130., dark);
    circle(126., c(139, 165, 184));
    circle(124., c(202, 218, 229));
    ring(111., 20., c(220, 232, 240));
    circle(98., rim);
    circle(96., dark);
    circle(93., c(47, 66, 84));
    for r in (51..93).step_by(3) {
        ring(r as f32, 0.7, c(56, 77, 97));
    }
    p.text(
        at(0., -95.),
        Align2::CENTER_CENTER,
        "R A Z E R",
        FontId::proportional(12. * s),
        c(160, 182, 199),
    );
    for (r, color) in [
        (49., dark),
        (46., rim),
        (44., BACKGROUND),
        (38., c(56, 76, 98)),
        (36., dark),
        (29., c(20, 39, 58)),
        (22., c(30, 62, 84)),
        (17., c(13, 25, 42)),
        (10., c(5, 11, 21)),
    ] {
        circle(r, color);
    }
    ring(25., 1., c(73, 104, 134));
    p.circle_filled(at(-12., -41.), 5. * s, c(135, 181, 211));
    p.circle_filled(at(-5., -34.), 2. * s, c(222, 235, 247));
    p.circle_filled(at(66., -27.), 4. * s, dark);
    p.circle_filled(at(-66., -27.), 3. * s, dark);
    for i in -3..=3 {
        p.circle_filled(at(i as f32 * 5., 40.), 1.5 * s, dark);
    }
}

#[test]
fn stale_frames_and_close_clear_recovery() {
    let ctx = Context::default();
    let mut page = CameraPage {
        preview: true,
        received: Some(Instant::now() - Duration::from_secs(2)),
        fps: Some(60.),
        texture: Some(ctx.load_texture(
            "stale",
            egui::ColorImage::new([1, 1], vec![Color32::BLACK]),
            Default::default(),
        )),
        ..Default::default()
    };
    page.poll(&ctx);
    assert!(page.texture.is_none() && page.fps.is_none());
    page.retry = Some(Instant::now());
    page.attempts = 2;
    page.close();
    page.poll(&ctx);
    assert!(page.retry.is_none() && page.session.is_none() && !page.preview);
    assert_eq!(page.attempts, 0);
}

#[test]
fn camera_reset_icons_align_with_and_without_auto() {
    let ctx = Context::default();
    for width in [410., 500.] {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 300.))),
                ..Default::default()
            },
            |ui| {
                for (id, value, caps) in [(16, 94, 3), (13, 100, 2), (7, 5270, 3), (1, 128, 2)] {
                    let mut p = Control {
                        max: 10000,
                        value,
                        caps,
                        flags: 2,
                        step: 1,
                        ..Default::default()
                    };
                    assert!(!row(ui, id, &mut p));
                }
            },
        );
        output.textures_delta.clear();
        let tips: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Path(path) if path.points.len() == 25 => Some(path.points[0].x),
                _ => None,
            })
            .collect();
        assert_eq!(tips.len(), 4);
        assert!(
            tips.iter()
                .all(|x| (x - tips[0]).abs() < 1. && *x < width - 12.),
            "{tips:?}"
        );
    }
}
