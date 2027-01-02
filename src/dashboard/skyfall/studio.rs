use super::*;
use layout::{ROWS, index, label, standard};
use serde::{Deserialize, Serialize};
use std::fs;
pub(super) mod keyboard;
mod macros;
mod synchub;
#[cfg(test)]
mod tests;
const EFFECTS: [&str; 23] = [
    "Выключено",
    "Статичный",
    "Дыхание",
    "Спектр",
    "Волна",
    "Рябь",
    "Звёздный свет",
    "Поток",
    "Тень",
    "Горная гряда",
    "Синусоида",
    "Фонтан цветов",
    "Цветы",
    "Свой рисунок",
    "Двойной удар",
    "Волна-спираль",
    "Цветная сетка",
    "Снегопад",
    "Метеор",
    "Отпечатки шагов",
    "Музыка",
    "Свет и тень",
    "Ритм",
];
const MAIN: [u8; 21] = [
    4, 5, 6, 7, 8, 9, 10, 11, 19, 12, 14, 15, 16, 17, 18, 1, 2, 3, 13, 22, 21,
];
const SIDE: [u8; 6] = [4, 5, 0, 1, 2, 3];
const LAYERS: [&str; 5] = [
    "Профиль 1",
    "Профиль 2",
    "Профиль 3",
    "Fn · Windows",
    "Fn · macOS",
];
type Rgb = [u8; 3];
type Binding = [u8; 4];
type Pic = Vec<Rgb>;
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
pub(super) struct Light {
    pub mode: u8,
    pub option: u8,
    pub bright: u8,
    pub speed: u8,
    pub rgb: Rgb,
    pub rainbow: bool,
}
impl Default for Light {
    fn default() -> Self {
        Self {
            mode: 1,
            option: 0,
            bright: 4,
            speed: 0,
            rgb: [30, 204, 240],
            rainbow: false,
        }
    }
}
impl Light {
    fn options(&self) -> &'static [&'static str] {
        match self.mode {
            4 => &["Вправо", "Влево", "Вниз", "Вверх"],
            7 => &["Зигзаг", "По контуру"],
            11 => &["Наружу", "Внутрь"],
            12 => &["Вправо", "Влево"],
            15 => &["Против часовой", "По часовой"],
            13 => &[
                "Рисунок 1",
                "Рисунок 2",
                "Рисунок 3",
                "Рисунок 4",
                "Рисунок 5",
            ],
            22 => &["Вертикально", "Раздельно", "Пересечение"],
            _ => &[],
        }
    }
    pub fn validate(&self, side: bool) -> Result<(), &'static str> {
        if !(if side { &SIDE[..] } else { &MAIN[..] }).contains(&self.mode) && self.mode != 0
            || self.bright > 4
            || self.speed > 4
            || self.option as usize >= self.options().len().max(1)
        {
            Err("Неизвестные параметры света.")
        } else {
            Ok(())
        }
    }
    pub fn decode(p: &[u8; 64]) -> Self {
        let mut rgb = [p[5], p[6], p[7]];
        if rgb == [250; 3] {
            rgb = [255; 3]
        }
        let f = p[4] & 15;
        if f < 7 && !matches!(p[1], 13 | 21 | 22) {
            rgb = [
                [255, 0, 0],
                [255, 128, 0],
                [255, 255, 0],
                [0, 255, 0],
                [0, 255, 255],
                [0, 0, 255],
                [255, 0, 255],
            ][f as usize];
        }
        Self {
            mode: p[1],
            option: p[4] >> 4,
            bright: p[3],
            speed: if p[0] == 135 {
                4u8.saturating_sub(p[2])
            } else {
                p[2]
            },
            rgb,
            rainbow: if p[1] == 22 { f == 0 } else { f == 8 },
        }
    }
    pub fn header(self, side: bool) -> [u8; 8] {
        let [r, g, b] = if self.mode == 13 {
            [0, 200, 200]
        } else if self.rgb == [255; 3] && !self.rainbow {
            [250; 3]
        } else {
            self.rgb
        };
        let flags = match self.mode {
            13 | 21 => 0,
            22 => {
                if self.rainbow {
                    0
                } else {
                    4
                }
            }
            3 if side => 8,
            _ if self.rainbow => 8,
            _ => 7,
        };
        [
            if side { 8 } else { 7 },
            self.mode,
            if side { self.speed } else { 4 - self.speed },
            self.bright,
            (self.option << 4) | flags,
            r,
            g,
            b,
        ]
    }
}
#[derive(Clone, Serialize, Deserialize, Default)]
pub(super) struct Config {
    pub profile: u8,
    pub independent: bool,
    pub debounce: u8,
    #[serde(default)]
    pub timers: Option<Timers>,
    pub mac: bool,
    pub lights: [Light; 2],
}
#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
pub(super) struct Timers {
    pub bluetooth: u16,
    pub radio: u16,
    pub sleep: u16,
}
impl Timers {
    pub fn valid(self) -> bool {
        self.bluetooth <= 64800 && self.radio <= 64800 && (10..=64800).contains(&self.sleep)
    }
    pub fn decode(p: &[u8; 64]) -> Self {
        let word = |i: usize| u16::from_le_bytes([p[i], p[i + 1]]);
        Self {
            bluetooth: word(8),
            radio: word(10),
            sleep: word(12),
        }
    }
    pub fn patch(self, p: &mut [u8; 64]) {
        for (dst, value) in
            p[8..14]
                .chunks_exact_mut(2)
                .zip([self.bluetooth, self.radio, self.sleep])
        {
            dst.copy_from_slice(&value.to_le_bytes());
        }
    }
}
impl Config {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.profile >= 3 || self.debounce > 10 || self.timers.is_some_and(|t| !t.valid()) {
            return Err("Параметры вне диапазона Skyfall.");
        }
        self.lights[0].validate(false)?;
        self.lights[1].validate(true)
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Sequence {
    #[serde(default = "missing_slot")]
    slot: u8,
    name: String,
    repeat: u16,
    steps: Vec<Step>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Step {
    key: u8,
    down: bool,
    ms: u16,
    x: i8,
    y: i8,
}
#[derive(Clone, Serialize, Deserialize)]
struct Preset {
    name: String,
    date: String,
    layer: u8,
    bindings: Vec<Binding>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Workspace {
    #[serde(default)]
    waves: waves::Effects,
    #[serde(default)]
    resume_effect: bool,
    #[serde(default)]
    presets: Vec<Preset>,
    #[serde(default)]
    effects: [Vec<Light>; 2],
    config: Config,
    pics: [Pic; 5],
    #[serde(default = "blank_strip")]
    strip: Pic,
    macros: Vec<Sequence>,
    gallery: Vec<(String, Pic)>,
    names: [String; 3],
    #[serde(default)]
    snapshots: [Vec<Binding>; 5],
}
fn blank_strip() -> Pic {
    vec![[0; 3]; 38]
}
impl Default for Workspace {
    fn default() -> Self {
        Self {
            waves: Default::default(),
            resume_effect: false,
            presets: vec![],
            effects: Default::default(),
            config: Config::default(),
            strip: blank_strip(),
            pics: std::array::from_fn(|_| vec![[0; 3]; 126]),
            macros: vec![],
            gallery: vec![],
            snapshots: Default::default(),
            names: std::array::from_fn(|i| LAYERS[i].into()),
        }
    }
}
fn missing_slot() -> u8 {
    255
}
impl Workspace {
    fn select_effect(&mut self, side: bool, mode: u8) {
        let index = side as usize;
        let cache = &mut self.effects[index];
        let prev = self.config.lights[index];
        cache.retain(|v| v.mode != prev.mode);
        cache.push(prev);
        let next = cache
            .iter()
            .find(|v| v.mode == mode)
            .copied()
            .unwrap_or(Light {
                mode,
                option: 0,
                bright: if mode == 0 { 0 } else { 4 },
                speed: if matches!(mode, 0 | 1 | 13 | 21 | 22) {
                    0
                } else if side {
                    1
                } else {
                    2
                },
                rgb: prev.rgb,
                rainbow: !matches!(mode, 0 | 1 | 13 | 21),
            });
        self.config.lights[index] = next;
    }
    fn valid(&self) -> bool {
        self.waves.valid()
            && self.effects.iter().enumerate().all(|(i, list)| {
                list.len() <= 23 && list.iter().all(|v| v.validate(i == 1).is_ok())
            })
            && self.config.validate().is_ok()
            && self.pics.iter().all(|p| p.len() == 126)
            && self.strip.len() == 38
            && self
                .gallery
                .iter()
                .all(|(_, p)| matches!(p.len(), 126 | 164))
            && self
                .snapshots
                .iter()
                .all(|v| v.is_empty() || v.len() == 128)
            && self
                .presets
                .iter()
                .all(|p| p.layer < 5 && p.bindings.len() == 128)
            && self.macros.len() <= 16
    }
    fn path() -> PathBuf {
        PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
            .join("my-devices/Skyfall")
    }
    fn save(&self, path: PathBuf) -> std::io::Result<()> {
        fs::create_dir_all(path.parent().unwrap())?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(tmp, path)
    }
    fn load(path: PathBuf) -> Option<Self> {
        let mut v: Self = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        let mut used = [false; 16];
        for (i, m) in v.macros.iter_mut().enumerate() {
            if m.slot == 255 {
                m.slot = i as u8
            }
            let seen = used.get_mut(m.slot as usize)?;
            if *seen {
                return None;
            }
            *seen = true;
        }
        v.valid().then_some(v)
    }
}
pub(super) fn remember_keys(map:&[Binding]){
    if map.len()==128{
        let keys=[150,151,152,153,154].map(|h|map[index(h)]);
        let _=crate::encoder::save(&Workspace::path().join("profile1-controls.json"),&serde_json::json!(keys));
    }
}
pub(super) enum Job {
    Encoder(bool),
    MKeys(bool),
    Function(u8,u8,crate::functions::Action),
    Read,
    Reset,
    Switch(u8),
    Zone(bool, Light),
    Sync(bool),
    Timing(u8, Timers),
    ReadKeys(u8),
    Restore(u8, Vec<Binding>),
    ReadMacro(u8),
    Pair(u8, u8, u8, u8),
    Key(u8, u8, Binding),
    Macro(u8, Sequence),
    Picture(u8, Pic),
    ReadPic(u8),
    Stream(Light, bool, std::sync::mpsc::Receiver<()>),
    Custom(
        waves::Effects,
        waves::Monitor,
        Box<[waves::Point; 126]>,
        std::sync::mpsc::Receiver<()>,
    ),
    ReadStrip,
    Strip(Pic),
}
pub(super) enum Output {
    Settings(Config),
    Sync(bool),
    Zone(bool, Light),
    Keys(u8, Vec<Binding>),
    Picture(u8, Pic),
    Strip(Pic),
    Saved,
    Sequence(Sequence),
}
#[derive(Default)]
pub(super) struct Studio {
    data: Workspace,
    monitor: waves::Monitor,
    hits: waves::Pulses,
    loaded: bool,
    tab: usize,
    sub: usize,
    layer: u8,
    slot: usize,
    brush: Rgb,
    pipette: bool,
    live: bool,
    deferred: Option<(bool, Instant)>,
    fixed: bool,
    selected: u8,
    assign: usize,
    target: u8,
    extra: u8,
    modifier: u8,
    threshold: u8,
    media: usize,
    controls: Option<[Binding;5]>,
    seq: usize,
    read_slot: u8,
    preset_name: String,
    repeat_mode: u8,
    record: Option<Instant>,
    delay: u16,
    held: Vec<u8>,
    maps: [Vec<Binding>; 5],
    microphone: bool,
    stream: Option<std::sync::mpsc::Sender<()>>,
    animation: Option<Receiver<Result<Output, &'static str>>>,
    edit_at: Option<Instant>,
    pending: Option<Receiver<Result<Output, &'static str>>>,
    confirm: Option<Job>,
    message: String,
    problem: bool,
    name: String,
    initialized: bool,
    preview: Option<(u8, f64)>,
}
impl Studio {
    fn run(&mut self, ui: &Ui, job: Job) {
        self.launch(ui.ctx(), job)
    }
    fn sync_timeout(&self) {
        if let Ok(mut view) = self.monitor.lock() {
            view.timeout = self.data.config.timers.map(|t| {
                if t.radio == 0 {
                    t.sleep
                } else {
                    t.radio.min(t.sleep)
                }
            });
        }
    }
    fn start_effect(&mut self, ctx: &Context) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.monitor = Default::default();
        self.sync_timeout();
        self.launch(
            ctx,
            Job::Custom(
                self.data.waves.clone(),
                self.monitor.clone(),
                Box::new(keyboard::centers()),
                rx,
            ),
        );
        self.stream = Some(tx);
    }
    fn launch(&mut self, ctx: &Context, job: Job) {
        if self.pending.is_some() {
            return;
        }
        let animation = matches!(&job, Job::Stream(..) | Job::Custom(..));
        // A new main lighting mode supersedes the animation. Ordinary reads,
        // timers and side lighting share BUS with it between packet writes.
        let replace = animation
            || matches!(
                &job,
                Job::Zone(false, _) | Job::Reset | Job::Picture(..) | Job::Switch(_)
            );
        let prior = if replace || !self.data.resume_effect {
            self.stream.take();
            if self.data.resume_effect && !matches!(&job, Job::Custom(..)) {
                self.data.resume_effect = false;
                self.save();
            }
            self.animation.take()
        } else {
            None
        };
        self.deferred = None;
        let (tx, rx) = std::sync::mpsc::channel();
        if animation {
            self.animation = Some(rx);
            self.message.clear();
        } else {
            self.pending = Some(rx);
            self.message = "Обмен с клавиатурой…".into();
        }
        self.problem = false;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            if let Some(old) = prior {
                let _ = old.recv();
            }
            let _ = tx.send(radio::execute(job));
            ctx.request_repaint();
        });
    }
    fn save(&mut self) {
        if self
            .data
            .save(Workspace::path().join("studio.json"))
            .is_err()
        {
            self.problem = true;
            self.message = "Ошибка сохранения библиотеки".into()
        }
    }
    pub(super) fn startup(&mut self, ctx: &Context) {
        if let Some(at) = self.edit_at {
            if at.elapsed() >= Duration::from_millis(250) {
                self.edit_at = None;
                self.save();
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if !self.loaded {
            self.loaded = true;
            self.controls=fs::read(Workspace::path().join("profile1-controls.json")).ok().and_then(|b|serde_json::from_slice(&b).ok());
            self.selected = 4;
            self.target = 4;
            self.delay = 50;
            self.brush = [30, 204, 240];
            self.data = Workspace::load(Workspace::path().join("studio.json")).unwrap_or_default();
            self.message = "Локальный эскиз · прочитай настройки клавиатуры".into();
            if self.data.resume_effect && !cfg!(test) {
                self.sub = 4;
                self.start_effect(ctx);
            }
        }
    }
    fn update(&mut self, ui: &Ui) {
        self.startup(ui.ctx());
        if let Some(rx) = &self.animation {
            match rx.try_recv() {
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ui.ctx().request_repaint_after(Duration::from_millis(150));
                }
                result => {
                    self.animation = None;
                    self.stream = None;
                    self.monitor = Default::default();
                    if let Err(e) = result.unwrap_or(Err("Передача прервалась")) {
                        self.problem = true;
                        self.message = e.into();
                    }
                }
            }
        }
        let Some(rx) = &self.pending else { return };
        let res = match rx.try_recv() {
            Ok(r) => r,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ui.ctx().request_repaint_after(Duration::from_millis(200));
                return;
            }
            _ => Err("Обмен прервался"),
        };
        self.pending = None;
        self.problem = res.is_err();
        self.message = match res {
            Err(e) => e.into(),
            Ok(out) => {
                match out {
                    Output::Sync(v) => self.data.config.independent = v,
                    Output::Zone(side, v) => self.data.config.lights[side as usize] = v,
                    Output::Settings(c) => {
                        self.layer = c.profile;
                        self.slot = c.lights[0].option.min(4) as usize;
                        self.data.config = c;
                        self.maps = Default::default()
                    }
                    Output::Keys(l, k) => {
                        if l==0 && k.len()==128 {
                            remember_keys(&k);
                            self.controls=Some([150,151,152,153,154].map(|h|k[index(h)]));
                        }
                        self.maps[l as usize] = k;
                    }
                    Output::Picture(i, p) => self.data.pics[i as usize] = p,
                    Output::Sequence(m) => {
                        if let Some(i) = self.data.macros.iter().position(|v| v.slot == m.slot) {
                            self.data.macros[i] = m;
                            self.seq = i;
                        } else {
                            self.seq = self.data.macros.len();
                            self.data.macros.push(m);
                        }
                    }
                    Output::Strip(p) => self.data.strip = p,
                    Output::Saved => {}
                }
                self.sync_timeout();
                "Данные подтверждены".into()
            }
        };
        self.save();
    }
    pub fn show(
        &mut self,
        ui: &mut Ui,
        text: String,
        hz: Option<u32>,
        error: Option<&str>,
        online: bool,
    ) -> bool {
        self.update(ui);
        if !self.initialized
            && self.animation.is_none()
            && online
            && error.is_none()
            && self.pending.is_none()
            && !cfg!(test)
        {
            self.initialized = true;
            self.run(ui, Job::Read);
        }
        if self.stream.is_some() {
            ui.horizontal(|ui| {
                ui.label("Эффект с ПК");
                if ui.button("Остановить и вернуть подсветку").clicked()
                {
                    self.stream.take();
                    if self.data.resume_effect {
                        self.data.resume_effect = false;
                        self.save();
                    }
                }
            });
        }
        if self.record.is_some() {
            self.macros(ui);
            return false;
        }
        let mut back = false;
        let width = ui.available_width();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 18.;
            back = ui
                .add(egui::Button::new("← Устройства").min_size(vec2(0., 32.)))
                .clicked();
            for (i, t) in ["Подсветка", "Клавиатура", "Макросы", "Профили"]
                .iter()
                .enumerate()
            {
                let active = self.tab == i;
                let r = ui.add(
                    egui::Button::new(
                        RichText::new(format!("       {t}"))
                            .size(16.)
                            .color(if active { SUN } else { MUTED }),
                    )
                    .frame(false)
                    .min_size(vec2(0., 38.)),
                );
                let c = pos2(r.rect.left() + 9., r.rect.center().y);
                let p = ui.painter();
                let stroke = Stroke::new(1.3, if active { SUN } else { MUTED });
                match i {
                    0 | 3 => {
                        p.circle_stroke(c, if i == 0 { 4. } else { 6. }, stroke);
                        for n in 0..8 {
                            let d = Vec2::angled(n as f32 * std::f32::consts::FRAC_PI_4);
                            p.line_segment([c + d * 6., c + d * 9.], stroke);
                        }
                        if i == 3 {
                            p.circle_stroke(c, 2., stroke);
                        }
                    }
                    1 => {
                        p.rect_stroke(
                            Rect::from_center_size(c, vec2(17., 11.)),
                            2,
                            stroke,
                            StrokeKind::Inside,
                        );
                        for n in -2..=2 {
                            p.circle_filled(c + vec2(2.6 * n as f32, -1.5), 0.8, stroke.color);
                        }
                        p.line_segment([c + vec2(-4., 2.), c + vec2(4., 2.)], stroke);
                    }
                    _ => {
                        for n in -1..=1 {
                            let y = n as f32 * 4.;
                            p.line_segment([c + vec2(-7., y), c + vec2(7., y)], stroke);
                            p.circle_filled(
                                c + vec2(if n == 0 { 3. } else { -3. }, y),
                                2.,
                                stroke.color,
                            );
                        }
                    }
                }
                if active {
                    ui.painter()
                        .hline(r.rect.x_range(), r.rect.bottom(), Stroke::new(2., SUN));
                }
                if r.clicked() {
                    self.tab = i;
                    self.deferred = None;
                    self.sub = 0;
                    self.record = None;
                    self.confirm = None;
                    self.save()
                }
            }

            ui.label(RichText::new(format!("Skyfall 100  ·  {text}")).color(MUTED));
        });
        ui.separator();
        ui.add_enabled_ui(self.pending.is_none() && self.confirm.is_none(), |ui| {
            egui::ScrollArea::horizontal()
                .id_salt("sky-h")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(width.max(730.));
                    match self.tab {
                        0 => self.lighting(ui),
                        1 => self.keys(ui, hz),
                        2 => self.macros(ui),
                        _ => self.profiles(ui),
                    }
                });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button("Прочитать настройки")
                    .on_hover_text("Заменит локальные параметры света и сна данными клавиатуры")
                    .clicked()
                {
                    self.run(ui, Job::Read)
                }
                if ui.button("Сохранить на ПК").clicked() {
                    self.message = "Сохранено на ПК".into();
                    self.problem = false;
                    self.save()
                }
                if self.pending.is_some() {
                    ui.spinner();
                }

                if width > 620. {
                    ui.add_space(width - 535.);
                }
                if ui.button("Сбросить до заводских настроек").clicked()
                {
                    self.confirm = Some(Job::Reset)
                }
            });
        });
        if self.data.resume_effect
            && self.stream.is_some()
            && !self.problem
            && self.pending.is_none()
        {
            let state = self
                .monitor
                .lock()
                .ok()
                .map(|v| (v.frame.is_some(), v.latency_ms, v.paused));
            let (connected, latency, paused) = state.unwrap_or_default();
            ui.label(if paused {
                "Экономия заряда · передача приостановлена до нажатия клавиши"
            } else if connected {
                "Эффект активен · возобновится при запуске my-devices"
            } else {
                "Ожидаю клавиатуру · подключение повторится автоматически"
            });
            if let Some(ms) = latency {
                ui.weak(format!(
                    "Последнее нажатие · Windows → отправка области клавиши  {ms:.1} мс"
                ));
            }
        } else if !self.message.is_empty() {
            ui.colored_label(if self.problem { SUN } else { MUTED }, &self.message);
        }
        if let Some(e) = error {
            ui.colored_label(SUN, e);
        }
        if self.confirm.is_some() {
            egui::Window::new("Подтверждение записи").anchor(Align2::CENTER_CENTER,Vec2::ZERO).collapsible(false).resizable(false).show(ui.ctx(),|ui|{
ui.label(match self.confirm.as_ref().unwrap(){
Job::Pair(_,a,b,_)=>format!("Изменить пару {} и {}? Обе клавиши будут записаны.",label(*a),label(*b)),
Job::Restore(l,_)=>format!("Перезаписать назначения «{}»? Макросы и рисунки в памяти сохранятся. При обрыве часть клавиш может измениться.",LAYERS[*l as usize]),
Job::ReadMacro(i)=>format!("Прочитать слот №{} и заменить его локальную копию? Данные будут сохранены на этом ПК.",i+1),
Job::Reset=>"Сбросить клавиатуру? Прежние назначения, макросы и цвета могут быть потеряны.".to_owned(),
Job::MKeys(false)=>"Вернуть штатные функции M1 и M2 в профиле 1? Обработка F21 в My Devices отключится.".to_owned(),
Job::MKeys(true)=>"Назначить M1 на мьют Fifine и M2 на обычную F22 в профиле 1?".to_owned(),
Job::Function(l,i,action)=>{
    let key=if *i==65 && *l<3 {"Fn2".to_string()}else{format!("позиция {}",i+1)};
    format!("Назначить «{}» через F{} в «{}» ({key})? Это заменит текущее назначение. Действие работает, пока My Devices запущено, в том числе в трее.",action.title(),action.f_number(),LAYERS[*l as usize])
},
Job::Encoder(true)=>"Назначить энкодеру F18–F20 в профиле 1? Режимы Discord и масштаб работают, пока открыт My Devices.".to_owned(),
Job::Encoder(false)=>"Вернуть громкость системы и отключение звука на энкодере профиля 1?".to_owned(),
Job::Macro(i,_)=>format!("Перезаписать макрос №{} в памяти клавиатуры?",i+1),
Job::Key(l,i,_) if *l<3 && matches!(*i,65|96|102)=>format!("Изменить {} в «{}»? Новое назначение заменит штатную функцию. Для возврата выбери «Стандартная».",match i {65=>"Fn2",96=>"M1",_=>"M2"},LAYERS[*l as usize]),
Job::Key(l,i,_)=>format!("Изменить назначение в «{}»? Позиция {}.",LAYERS[*l as usize],i+1),
Job::Strip(_)=>"Заменить общую карту 38 боковых диодов? Она одна для всех пяти рисунков. Для отображения выбери свой рисунок и включи синхронизацию.".to_owned(),
Job::Picture(i,_)=>format!("Заменить рисунок №{} на клавиатуре и включить его?",i+1),
_=>"Записать настройки?".to_owned()});
ui.label("Перед записью закрой SyncHUB.");
ui.horizontal(|ui|{if ui.button("Отмена").clicked(){self.confirm=None}if ui.button("Подтвердить").clicked(){let j=self.confirm.take().unwrap();self.run(ui,j)}});
});
        }
        if back {
            if !self.data.resume_effect {
                self.stream.take();
            }
            self.deferred = None;
            self.live = false;
            self.initialized = false;
            self.record = None;
            self.save()
        }
        back
    }
}
