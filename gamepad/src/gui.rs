use crate::bridge::{BridgePhase, StatusSnapshot};
use crate::config::{self, Action, Config};
use crate::drivers::{self, DriverStatus};
use crate::hid::RawState;
use crate::{actions, Session, SharedState};
use egui::{self, Color32, CornerRadius, Key, Pos2, RichText, Stroke, Vec2};
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
const BG_DARK: Color32 = Color32::from_rgb(16, 23, 32);
const PANEL_BG: Color32 = Color32::from_rgb(24, 35, 47);
const CARD_BG: Color32 = Color32::from_rgb(31, 35, 43);
const BORDER: Color32 = Color32::from_rgb(47, 53, 65);
const TEXT_MAIN: Color32 = Color32::from_rgb(232, 236, 242);
const TEXT_DIM: Color32 = Color32::from_rgb(142, 151, 166);
const ACCENT_GREEN: Color32 = Color32::from_rgb(141, 210, 173);
const ACCENT_CYAN: Color32 = Color32::from_rgb(6, 182, 212);
const ACCENT_AMBER: Color32 = Color32::from_rgb(234, 179, 8);
const ACCENT_RED: Color32 = Color32::from_rgb(239, 68, 68);
const ACCENT_SLATE: Color32 = Color32::from_rgb(100, 116, 139);
const BTN_ACTIVE: Color32 = Color32::from_rgb(34, 197, 94);
const EXTRA_ACTIVE: Color32 = Color32::from_rgb(56, 189, 248);

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExtraBtn {
    L4,
    R4,
    Pl,
    Pr,
}

impl ExtraBtn {
    fn label(self) -> &'static str {
        match self {
            ExtraBtn::L4 => "L4 (верх. лев.)",
            ExtraBtn::R4 => "R4 (верх. прав.)",
            ExtraBtn::Pl => "PL (лепесток лев.)",
            ExtraBtn::Pr => "PR (лепесток прав.)",
        }
    }
}

#[derive(Clone, Copy)]
pub enum Shortcut {
    Pause,
    Screenshot,
    Folder,
    Config,
    Reload,
    Rumble,
    Autostart,
    Hide,
    Unhide,
}

pub struct Gamepad {
    pub shared: Arc<SharedState>,
    session: Option<Session>,
    retry_at: Instant,
    status: StatusSnapshot,
    raw: Option<RawState>,
    hz: f32,
    paused: bool,
    autostart: bool,
    draft_cfg: Config,
    saved_cfg: Config,
    dirty: bool,
    recording: Option<ExtraBtn>,
    toast: Option<(String, Instant)>,
    driver_status: DriverStatus,
    driver_rx: Option<mpsc::Receiver<DriverStatus>>,
    driver_recheck_at: Option<Instant>,
    nvidia_presets: Vec<(String, String)>,
}

impl Drop for Gamepad {
    fn drop(&mut self) {
        self.shared.request_exit();
        if let Some(session) = self.session.take() {
            session.stop()
        }
    }
}

impl Gamepad {
    pub fn new() -> Self {
        let local_cfg = config::load_or_create();
        let shared = SharedState::new(local_cfg);
        let session = Session::start(shared.clone());
        Self::from_session(shared, session)
    }
    fn from_session(shared: Arc<SharedState>, session: Option<Session>) -> Self {
        let local_cfg = shared.config_clone();
        Self {
            autostart: shared.autostart.load(Ordering::Relaxed),
            session,
            shared,
            retry_at: Instant::now(),
            status: StatusSnapshot::default(),
            raw: None,
            hz: 0.0,
            paused: false,
            draft_cfg: local_cfg.clone(),
            saved_cfg: local_cfg,
            dirty: false,
            recording: None,
            toast: None,
            driver_status: DriverStatus::default(),
            driver_rx: None,
            driver_recheck_at: None,
            nvidia_presets: config::read_nvidia_presets(),
        }
    }
    pub fn tick(&mut self) {
        if self.session.is_none() && Instant::now() >= self.retry_at {
            self.session = Session::start(self.shared.clone());
            self.retry_at = Instant::now() + Duration::from_secs(3);
        }
    }

    pub fn enter(&mut self) {
        self.recording = None;
        if self.driver_rx.is_none() {
            self.start_driver_probe();
        }
    }

    pub fn recording(&self) -> bool {
        self.recording.is_some()
    }

    fn start_driver_probe(&mut self) {
        let (tx, rx) = mpsc::channel();
        self.driver_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(drivers::probe_status());
        });
    }

    fn poll_driver_probe(&mut self) {
        if let Some(rx) = &self.driver_rx {
            if let Ok(st) = rx.try_recv() {
                self.driver_status = st;
                self.driver_rx = None;
            }
        }
        if let Some(at) = self.driver_recheck_at {
            if Instant::now() >= at {
                self.driver_recheck_at = None;
                self.start_driver_probe();
            }
        }
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    fn save_config(&mut self) {
        match config::save(&self.draft_cfg) {
            Ok(()) => {
                self.shared.set_config(self.draft_cfg.clone());
                self.saved_cfg = self.draft_cfg.clone();
                self.dirty = false;
                self.set_toast("Настройки применены");
            }
            Err(e) => self.set_toast(e),
        }
    }

    pub fn shortcut(&mut self, cmd: Shortcut) {
        match cmd {
            Shortcut::Pause => {
                self.paused = !self.shared.paused.fetch_xor(true, Ordering::Relaxed);
            }
            Shortcut::Screenshot => {
                let shared = self.shared.clone();
                let dir = config::screenshots_dir(&self.saved_cfg);
                std::thread::spawn(move || {
                    let note = match actions::take_screenshot(&dir) {
                        Ok(p) => format!("Скриншот сохранён • {}", p.display()),
                        Err(e) => format!("Ошибка скриншота • {e}"),
                    };
                    shared.update_status(|s| s.last_note = Some(note));
                });
            }
            Shortcut::Rumble => self.shared.test_rumble.store(true, Ordering::Relaxed),
            Shortcut::Autostart => match config::set_autostart(!self.autostart) {
                Ok(()) => {
                    self.autostart = !self.autostart;
                    self.shared
                        .autostart
                        .store(self.autostart, Ordering::Relaxed);
                }
                Err(e) => self.set_toast(e),
            },
            Shortcut::Config => {
                let _ = std::process::Command::new("notepad.exe")
                    .arg(config::config_path())
                    .spawn();
            }
            Shortcut::Folder => {
                let dir = config::screenshots_dir(&self.saved_cfg);
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
            }
            Shortcut::Reload => {
                match std::fs::read_to_string(config::config_path())
                    .map_err(|e| e.to_string())
                    .and_then(|s| serde_json::from_str::<Config>(&s).map_err(|e| e.to_string()))
                {
                    Ok(mut cfg) => {
                        cfg.deadzone_percent = cfg.deadzone_percent.min(50);
                        self.draft_cfg = cfg.clone();
                        self.saved_cfg = cfg.clone();
                        self.shared.set_config(cfg);
                        self.dirty = false;
                        self.set_toast("Настройки перечитаны");
                    }
                    Err(e) => self.set_toast(e),
                }
            }
            Shortcut::Hide | Shortcut::Unhide => {
                let result = if matches!(cmd, Shortcut::Hide) {
                    drivers::configure_hidhide()
                } else {
                    drivers::set_hidhide_cloak(false)
                };
                if let Err(e) = result {
                    self.set_toast(e)
                }
                self.start_driver_probe();
            }
        }
    }
    fn handle_hotkey_recording(&mut self, ctx: &egui::Context) {
        let Some(target) = self.recording else { return };
        let captured = ctx.input(|i| {
            let mut mods: Vec<&'static str> = Vec::new();
            if i.modifiers.ctrl {
                mods.push("Ctrl");
            }
            if i.modifiers.alt {
                mods.push("Alt");
            }
            if i.modifiers.shift {
                mods.push("Shift");
            }
            if i.modifiers.mac_cmd || i.modifiers.command && !i.modifiers.ctrl {
                mods.push("Win");
            }
            for ev in &i.events {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    ..
                } = ev
                {
                    if *key == Key::Escape {
                        return Some(String::new()); // cancel
                    }
                    if let Some(name) = egui_key_to_token(*key) {
                        let mut parts = mods.clone();
                        parts.push(name);
                        return Some(parts.join("+"));
                    }
                }
            }
            None
        });

        if let Some(combo) = captured {
            self.recording = None;
            if !combo.is_empty() {
                let slot = action_mut(&mut self.draft_cfg, target);
                match slot {
                    Action::Hotkey { keys } => *keys = combo,
                    Action::DiscordOverlayMouse { hotkey } => *hotkey = Some(combo),
                    _ => {}
                }
                self.dirty = true;
            }
        }
    }
}

impl Gamepad {
    pub fn show(&mut self, ui: &mut egui::Ui, battery: Option<(u8, bool)>, xinput: bool) -> bool {
        self.status = self.shared.snapshot();
        (self.raw, self.hz) = self.shared.live_telemetry();
        self.poll_driver_probe();
        self.handle_hotkey_recording(ui.ctx());
        ui.ctx()
            .request_repaint_after(Duration::from_millis(if self.raw.is_some() {
                33
            } else {
                300
            }));
        let mut back = false;
        egui::Panel::top("gamepad-header")
            .frame(
                egui::Frame::new()
                    .fill(BG_DARK)
                    .inner_margin(egui::Margin::symmetric(24, 14)),
            )
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    back = ui
                        .add(egui::Button::new("← Устройства").min_size(Vec2::new(112., 32.)))
                        .clicked();
                    ui.add_space(8.);
                    ui.label(
                        RichText::new("8BitDo Ultimate 2 Wireless")
                            .size(23.)
                            .strong()
                            .color(TEXT_MAIN),
                    );
                    ui.add_space(12.);
                    let power = self
                        .status
                        .battery_pct
                        .map(|p| (p, self.status.charging))
                        .or(battery);
                    let charge = power.map_or_else(
                        || "Заряд —".into(),
                        |(pct, charging)| {
                            format!(
                                "Заряд {pct}%{}",
                                if charging && pct < 100 {
                                    " · Заряжается"
                                } else {
                                    ""
                                }
                            )
                        },
                    );
                    ui.label(RichText::new(charge).size(16.).strong().color(ACCENT_GREEN));
                    let hz = if self.hz > 1. {
                        format!("{:.0} Гц", self.hz)
                    } else {
                        "— Гц".into()
                    };
                    ui.label(RichText::new(hz).size(16.).strong().color(ACCENT_AMBER));
                    if let Some(source) = &self.status.input_source {
                        ui.label(RichText::new(source).color(TEXT_DIM));
                    }
                });
                ui.add_space(8.);
                ui.horizontal_wrapped(|ui| {
                    let (color, text) = if self.session.is_none() {
                        (ACCENT_RED, "Закрой d-inputrust для запуска моста")
                    } else if xinput {
                        (ACCENT_CYAN, "XInput · Частота доступна в D-Input")
                    } else {
                        match self.status.phase {
                            BridgePhase::Connected => (ACCENT_GREEN, "Подключён (Xbox 360)"),
                            BridgePhase::MouseMode => (ACCENT_CYAN, "Режим мыши Discord"),
                            BridgePhase::WaitingController => {
                                (ACCENT_SLATE, "Ожидание 8BitDo (2DC8:6012)")
                            }
                            BridgePhase::Paused => (ACCENT_AMBER, "Мост на паузе"),
                            BridgePhase::VigemMissing => (ACCENT_RED, "Нет драйвера ViGEmBus"),
                        }
                    };

                    ui.label(RichText::new(text).strong().color(color));
                    ui.add_space(12.);
                    if ui
                        .button(if self.paused {
                            "Возобновить"
                        } else {
                            "Пауза"
                        })
                        .clicked()
                    {
                        self.shortcut(Shortcut::Pause)
                    }
                    if ui
                        .add_enabled(self.raw.is_some(), egui::Button::new("Тест вибрации"))
                        .clicked()
                    {
                        self.shortcut(Shortcut::Rumble)
                    }
                    if ui.button("Скриншот").clicked() {
                        self.shortcut(Shortcut::Screenshot)
                    }
                    if ui.button("Папка скриншотов").clicked() {
                        self.shortcut(Shortcut::Folder)
                    }
                });
                if let Some(err) = &self.status.last_error {
                    ui.colored_label(ACCENT_RED, err);
                }
            });
        egui::Panel::bottom("gamepad-footer")
            .frame(
                egui::Frame::new()
                    .fill(PANEL_BG)
                    .inner_margin(egui::Margin::symmetric(20, 12)),
            )
            .show(ui, |ui| self.draw_footer(ui));
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG_DARK)
                    .inner_margin(egui::Margin::symmetric(22, 8)),
            )
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("gamepad-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if ui.available_width() >= 990. {
                            ui.columns(2, |cols| {
                                self.draw_live_panel(&mut cols[0]);
                                cols[0].add_space(10.);
                                self.draw_drivers_panel(&mut cols[0]);
                                self.draw_settings_panel(&mut cols[1]);
                            });
                        } else {
                            self.draw_live_panel(ui);
                            ui.add_space(10.);
                            self.draw_settings_panel(ui);
                            ui.add_space(10.);
                            self.draw_drivers_panel(ui);
                        }
                    });
            });
        back
    }
    fn draw_live_panel(&self, ui: &mut egui::Ui) {
        card(ui, "Состояние геймпада", |ui| {
            let s = self.raw.unwrap_or(RawState {
                lx: 128,
                ly: 128,
                rx: 128,
                ry: 128,
                hat: 8,
                ..Default::default()
            });
            let online = self.raw.is_some();
            if !online && !self.paused {
                ui.label(
                    RichText::new("Переведи геймпад в D-Input (выключить → зажать B → включить).")
                        .size(12.0)
                        .color(TEXT_DIM),
                );
                ui.add_space(6.0);
            }

            // Triggers LT / RT (custom crisp bar so 0/255 has no stub artifact)
            draw_trigger_bar(ui, "LT", s.lt);
            ui.add_space(5.0);
            draw_trigger_bar(ui, "RT", s.rt);

            ui.add_space(12.0);
            // Sticks
            let dz = self.draft_cfg.deadzone_percent as f32 / 100.0;
            ui.horizontal(|ui| {
                draw_stick(
                    ui,
                    "Левый стик",
                    s.lx,
                    s.ly,
                    dz,
                    s.l3,
                    self.draft_cfg.invert_left_y,
                );
                ui.add_space(16.0);
                draw_stick(
                    ui,
                    "Правый стик",
                    s.rx,
                    s.ry,
                    dz,
                    s.r3,
                    self.draft_cfg.invert_right_y,
                );
            });

            ui.add_space(12.0);
            ui.label(RichText::new("Кнопки Xbox").size(12.0).color(TEXT_DIM));
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                btn_pill(ui, "A", s.a, BTN_ACTIVE);
                btn_pill(ui, "B", s.b, BTN_ACTIVE);
                btn_pill(ui, "X", s.x, BTN_ACTIVE);
                btn_pill(ui, "Y", s.y, BTN_ACTIVE);
                btn_pill(ui, "LB", s.lb, BTN_ACTIVE);
                btn_pill(ui, "RB", s.rb, BTN_ACTIVE);
                btn_pill(ui, "L3", s.l3, BTN_ACTIVE);
                btn_pill(ui, "R3", s.r3, BTN_ACTIVE);
                btn_pill(ui, "View", s.back, BTN_ACTIVE);
                btn_pill(ui, "Menu", s.start, BTN_ACTIVE);
                btn_pill(ui, "Home", s.guide, ACCENT_AMBER);
            });

            ui.add_space(8.0);
            let dpad = if online {
                match s.hat {
                    0 => "Вверх",
                    1 => "Вверх-вправо",
                    2 => "Вправо",
                    3 => "Вниз-вправо",
                    4 => "Вниз",
                    5 => "Вниз-влево",
                    6 => "Влево",
                    7 => "Вверх-влево",
                    _ => "—",
                }
            } else {
                "—"
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new("Крестовина:").size(12.0).color(TEXT_DIM));
                ui.label(RichText::new(dpad).size(12.0).color(TEXT_MAIN));
            });

            ui.add_space(10.0);
            ui.label(
                RichText::new("Доп. кнопки (не идут в игру)")
                    .size(12.0)
                    .color(TEXT_DIM),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                btn_pill(ui, "L4", s.l4, EXTRA_ACTIVE);
                btn_pill(ui, "R4", s.r4, EXTRA_ACTIVE);
                btn_pill(ui, "PL", s.pl, EXTRA_ACTIVE);
                btn_pill(ui, "PR", s.pr, EXTRA_ACTIVE);
            });

            ui.add_space(12.0);
            ui.separator();
            ui.add_space(6.0);
            if let Some(imu) = s.imu {
                ui.label(
                    RichText::new(format!(
                        "IMU  Acc: ({:6}, {:6}, {:6})   Gyro: ({:6}, {:6}, {:6})",
                        imu[0], imu[1], imu[2], imu[3], imu[4], imu[5]
                    ))
                    .monospace()
                    .size(11.0)
                    .color(TEXT_DIM),
                );
            } else {
                ui.label(RichText::new("IMU: нет данных").size(11.5).color(TEXT_DIM));
            }

            if let Some(note) = &self.status.last_note {
                ui.add_space(6.0);
                ui.label(RichText::new(note).size(11.5).color(ACCENT_GREEN));
            }
        });
    }

    fn draw_drivers_panel(&mut self, ui: &mut egui::Ui) {
        let mut toast_msg: Option<String> = None;
        let mut recheck = false;
        let ds = self.driver_status.clone();

        card(ui, "Драйверы и HidHide", |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("ViGEmBus:").size(12.0).color(TEXT_DIM));
                if ds.vigembus_installed {
                    ui.label(RichText::new("Установлен").size(12.0).color(ACCENT_GREEN));
                } else {
                    ui.label(RichText::new("Не установлен").size(12.0).color(ACCENT_RED));
                }
                ui.add_space(12.0);
                ui.label(RichText::new("HidHide:").size(12.0).color(TEXT_DIM));
                let (hh_text, hh_col) = if !ds.hidhide_installed {
                    ("Не установлен", ACCENT_RED)
                } else if ds.hidhide_ready() {
                    ("Настроен (8BitDo скрыт)", ACCENT_GREEN)
                } else if ds.hidhide_cloak_on == Some(false) {
                    ("Скрытие выключено", ACCENT_AMBER)
                } else {
                    ("Не настроен", ACCENT_AMBER)
                };
                ui.label(RichText::new(hh_text).size(12.0).color(hh_col));
            });

            if !ds.detected_instance_ids.is_empty() {
                ui.label(
                    RichText::new(format!("ID: {}", ds.detected_instance_ids.join(", ")))
                        .monospace()
                        .size(10.5)
                        .color(TEXT_DIM),
                );
            }

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if !ds.vigembus_installed || !ds.hidhide_installed {
                    let install_btn =
                        egui::Button::new(RichText::new("Установить драйверы (winget)").strong())
                            .fill(ACCENT_GREEN);
                    if ui.add(install_btn).clicked() {
                        match drivers::install_missing_drivers(
                            !ds.vigembus_installed,
                            !ds.hidhide_installed,
                        ) {
                            Ok(()) => {
                                toast_msg = Some("Запущена установка через winget".to_string());
                                recheck = true;
                            }
                            Err(e) => toast_msg = Some(e),
                        }
                    }
                }

                if ds.hidhide_installed {
                    if ui.button("Настроить HidHide").clicked() {
                        match drivers::configure_hidhide() {
                            Ok(()) => {
                                toast_msg =
                                    Some("HidHide настроен — перезапусти Steam/игру".to_string());
                                recheck = true;
                            }
                            Err(e) => toast_msg = Some(e),
                        }
                    }
                    if ui.button("Снять скрытие").clicked() {
                        match drivers::set_hidhide_cloak(false) {
                            Ok(()) => {
                                toast_msg = Some("Скрытие HidHide отключено".to_string());
                                recheck = true;
                            }
                            Err(e) => toast_msg = Some(e),
                        }
                    }
                    if ui.button("Открыть").clicked() {
                        if let Err(e) = drivers::open_hidhide_client() {
                            toast_msg = Some(e);
                        }
                    }
                }

                if ui.small_button("Обновить").clicked() {
                    recheck = true;
                }
            });

            if ds.hidhide_installed && !ds.hidhide_ready() {
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Нажми «Настроить HidHide» и перезапусти Steam, чтобы убрать дублирующий 8BitDo.")
                        .size(11.0)
                        .color(TEXT_DIM),
                );
            }
        });

        if let Some(msg) = toast_msg {
            self.set_toast(msg);
        }
        if recheck {
            self.driver_recheck_at = Some(Instant::now() + Duration::from_millis(1800));
        }
    }

    fn draw_settings_panel(&mut self, ui: &mut egui::Ui) {
        card(ui, "Дополнительные кнопки", |ui| {
            for btn in [ExtraBtn::L4, ExtraBtn::R4, ExtraBtn::Pl, ExtraBtn::Pr] {
                self.draw_binding_row(ui, btn);
                ui.add_space(6.0);
            }
        });

        ui.add_space(10.0);
        card(ui, "Общие настройки", |ui| {
            let mut dz = self.draft_cfg.deadzone_percent;
            ui.horizontal(|ui| {
                ui.label("Мёртвая зона стиков:");
                if ui
                    .add(egui::Slider::new(&mut dz, 0..=50).suffix("%"))
                    .changed()
                {
                    self.draft_cfg.deadzone_percent = dz;
                    self.dirty = true;
                }
            });

            if ui
                    .checkbox(
                        &mut self.draft_cfg.home_toggles_game_bar,
                        "Home → Win+G (заменяет кнопку Guide)",
                    )
                    .on_hover_text(
                        "По умолчанию выключено — Home работает как нативная кнопка Xbox Guide (Steam Big Picture и системная настройка Game Bar). Включай только если Game Bar не закрывается повторным Home.",
                    )
                    .changed()
                {
                    self.dirty = true;
                }
            if ui
                .checkbox(
                    &mut self.draft_cfg.invert_left_y,
                    "Инвертировать Left Y (в играх)",
                )
                .changed()
            {
                self.dirty = true;
            }
            if ui
                .checkbox(
                    &mut self.draft_cfg.invert_right_y,
                    "Инвертировать Right Y (в играх)",
                )
                .changed()
            {
                self.dirty = true;
            }
            if ui
                .checkbox(
                    &mut self.draft_cfg.enable_rumble,
                    "Вибрация от игр (Xbox 360)",
                )
                .changed()
            {
                self.dirty = true;
            }
            if ui
                .checkbox(
                    &mut self.draft_cfg.haptic_feedback,
                    "Лёгкий виброотклик при нажатии L4/R4/PL/PR",
                )
                .changed()
            {
                self.dirty = true;
            }

            let mut auto = self.autostart;
            if ui
                    .checkbox(&mut auto, "Автозапуск с Windows (от админа, без UAC)")
                    .on_hover_text(
                        "Создаёт задачу в Планировщике заданий Windows с наивысшими правами (RunLevel Highest) при входе в систему — без окна UAC и с рабочими хоткеями в играх от администратора.",
                    )
                    .changed()
                {
                    self.shortcut(Shortcut::Autostart);
                }

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Папка скриншотов:");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.draft_cfg.screenshots_dir)
                            .hint_text("Pictures\\my-devices")
                            .desired_width(ui.available_width() - 78.0),
                    )
                    .changed()
                {
                    self.dirty = true;
                }
                if ui.button("Открыть").clicked() {
                    let dir = config::screenshots_dir(&self.draft_cfg);
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::process::Command::new("explorer").arg(dir).spawn();
                }
            });

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Скорость курсора (Discord):");
                if ui
                    .add(egui::Slider::new(
                        &mut self.draft_cfg.overlay_mouse_speed,
                        200.0..=2000.0,
                    ))
                    .changed()
                {
                    self.dirty = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Скорость прокрутки");
                self.dirty |= ui
                    .add(egui::Slider::new(
                        &mut self.draft_cfg.overlay_scroll_speed,
                        1.0..=60.0,
                    ))
                    .changed();
            });
            ui.horizontal(|ui| {
                ui.label("Хоткей оверлея");
                self.dirty |= ui
                    .text_edit_singleline(&mut self.draft_cfg.overlay_hotkey)
                    .changed();
            });
        });
    }
    fn draw_binding_row(&mut self, ui: &mut egui::Ui, btn: ExtraBtn) {
        let is_rec = self.recording == Some(btn);
        let default_overlay_hk = self.draft_cfg.overlay_hotkey.clone();
        let mut changed = false;
        let mut request_rec = false;
        let mut cancel_rec = false;

        egui::Frame::new()
            .fill(CARD_BG)
            .corner_radius(CornerRadius::same(6))
            .stroke(Stroke::new(1.0, if is_rec { EXTRA_ACTIVE } else { BORDER }))
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                let slot = action_mut(&mut self.draft_cfg, btn);
                let mut kind = action_kind(slot);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(btn.label()).strong().color(TEXT_MAIN));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        egui::ComboBox::from_id_salt(("kind", btn.label()))
                            .width(190.0)
                            .selected_text(kind_label(kind))
                            .show_ui(ui, |ui| {
                                for k in 0..5u8 {
                                    if ui.selectable_value(&mut kind, k, kind_label(k)).changed() {
                                        *slot = default_action_for_kind(k);
                                        changed = true;
                                    }
                                }
                            });
                    });
                });

                match slot {
                    Action::None => {}
                    Action::Screenshot => {
                        ui.label(
                            RichText::new("Прямой снимок активного монитора (PNG + буфер обмена, 0 клавиш в игру)")
                                .size(11.5)
                                .color(TEXT_DIM),
                        );
                    }
                    Action::Hotkey { keys } => {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add(egui::TextEdit::singleline(keys).desired_width(160.0))
                                .changed()
                            {
                                changed = true;
                            }
                            if is_rec {
                                if ui.button("Отмена (Esc)").clicked() {
                                    cancel_rec = true;
                                }
                            } else if ui.button("Записать").clicked() {
                                request_rec = true;
                            }
                            let selected_f = if matches!(
                                keys.as_str(),
                                "F13"
                                    | "F14"
                                    | "F15"
                                    | "F16"
                                    | "F17"
                                    | "F18"
                                    | "F19"
                                    | "F20"
                                    | "F21"
                                    | "F22"
                                    | "F23"
                                    | "F24"
                            ) {
                                keys.as_str()
                            } else {
                                "F13–F24"
                            };
                            egui::ComboBox::from_id_salt(("fkey", btn.label()))
                                .width(78.0)
                                .selected_text(selected_f)
                                .show_ui(ui, |ui| {
                                    for n in 13..=24 {
                                        let fk = format!("F{n}");
                                        if ui
                                            .selectable_label(keys == &fk, &fk)
                                            .clicked()
                                        {
                                            *keys = fk;
                                            changed = true;
                                        }
                                    }
                                });
                        });
                        if is_rec {
                            ui.label(RichText::new("Нажми сочетание... (Esc — отмена)").size(11.0).color(EXTRA_ACTIVE));
                        }
                        ui.add_space(4.0);
                        egui::ComboBox::from_id_salt(("preset", btn.label()))
                            .width(ui.available_width().min(310.0))
                            .selected_text("Пресеты (NVIDIA / Game Bar)...")
                            .show_ui(ui, |ui| {
                                ui.label(RichText::new("NVIDIA Overlay (из реестра)").size(11.0).color(TEXT_DIM));
                                for (label, combo) in &self.nvidia_presets {
                                    if ui.selectable_label(keys == combo, label).clicked() {
                                        *keys = combo.clone();
                                        changed = true;
                                    }
                                }
                                ui.separator();
                                ui.label(RichText::new("Xbox Game Bar").size(11.0).color(TEXT_DIM));
                                for (label, combo) in [
                                    ("Game Bar: Запись (Win+Alt+R)", "Win+Alt+R"),
                                    ("Game Bar: Скриншот (Win+Alt+PrintScreen)", "Win+Alt+PrintScreen"),
                                    ("Game Bar: Клип 30с (Win+Alt+G)", "Win+Alt+G"),
                                ] {
                                    if ui.selectable_label(keys == combo, label).clicked() {
                                        *keys = combo.to_string();
                                        changed = true;
                                    }
                                }
                            });
                    }
                    Action::DiscordOverlayMouse { hotkey } => {
                        ui.add_space(4.0);
                        let mut hk = hotkey
                            .clone()
                            .unwrap_or_else(|| default_overlay_hk.clone());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Хоткей оверлея:").size(12.0).color(TEXT_DIM));
                            if ui
                                .add(egui::TextEdit::singleline(&mut hk).desired_width(145.0))
                                .changed()
                            {
                                *hotkey = Some(hk);
                                changed = true;
                            }
                            if is_rec {
                                if ui.button("Отмена").clicked() {
                                    cancel_rec = true;
                                }
                            } else if ui.button("Записать").clicked() {
                                request_rec = true;
                            }
                        });
                        ui.label(
                            RichText::new("Правый стик — курсор, левый — скролл, A — клик, B — закрыть")
                                .size(11.0)
                                .color(TEXT_DIM),
                        );
                    }
                    Action::Command { program, args } => {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Программа:").size(12.0).color(TEXT_DIM));
                            if ui
                                .add(egui::TextEdit::singleline(program).desired_width(240.0))
                                .changed()
                            {
                                changed = true;
                            }
                        });
                        let mut joined = args.join(" ");
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Аргументы:").size(12.0).color(TEXT_DIM));
                            if ui
                                .add(egui::TextEdit::singleline(&mut joined).desired_width(240.0))
                                .changed()
                            {
                                *args = joined.split_whitespace().map(String::from).collect();
                                changed = true;
                            }
                        });
                    }
                }
            });

        if changed {
            self.dirty = true;
        }
        if request_rec {
            self.recording = Some(btn);
        }
        if cancel_rec {
            self.recording = None;
        }
    }

    fn draw_footer(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let save_btn = egui::Button::new(
                RichText::new(if self.dirty {
                    "Сохранить и применить *"
                } else {
                    "Сохранить и применить"
                })
                .strong(),
            )
            .fill(if self.dirty { ACCENT_GREEN } else { CARD_BG });

            if ui.add(save_btn).clicked() {
                self.save_config();
            }

            if ui
                .add_enabled(self.dirty, egui::Button::new("Отменить"))
                .clicked()
            {
                self.draft_cfg = self.saved_cfg.clone();
                self.dirty = false;
            }
            if ui.button("Открыть config.json").clicked() {
                self.shortcut(Shortcut::Config)
            }
            if ui.button("Перечитать").clicked() {
                self.shortcut(Shortcut::Reload)
            }
            if let Some((msg, at)) = &self.toast {
                if at.elapsed() < Duration::from_secs(5) {
                    ui.label(RichText::new(msg).color(TEXT_MAIN));
                }
            }
        });
    }
}
fn card(ui: &mut egui::Ui, title: &str, add_contents: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(PANEL_BG)
        .corner_radius(CornerRadius::same(8))
        .stroke(Stroke::new(1.0, BORDER))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new(title).strong().size(13.5).color(TEXT_MAIN));
            ui.add_space(8.0);
            add_contents(ui);
        });
}

fn btn_pill(ui: &mut egui::Ui, text: &str, active: bool, active_color: Color32) {
    let fill = if active { active_color } else { CARD_BG };
    let fg = if active {
        Color32::from_rgb(10, 14, 18)
    } else {
        TEXT_DIM
    };
    let stroke = Stroke::new(1.0, if active { active_color } else { BORDER });
    egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(5))
        .stroke(stroke)
        .inner_margin(egui::Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.label(RichText::new(text).strong().size(12.0).color(fg));
        });
}

fn draw_trigger_bar(ui: &mut egui::Ui, label: &str, value: u8) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).strong().color(TEXT_MAIN));
        ui.add_space(4.0);
        let width = (ui.available_width() - 8.0).max(80.0);
        let height = 20.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(5), CARD_BG);
        if value > 0 {
            let fill_w = (rect.width() * (value as f32 / 255.0)).max(2.0);
            let fill_rect = egui::Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
            p.rect_filled(fill_rect, CornerRadius::same(5), ACCENT_GREEN);
        }
        p.rect_stroke(
            rect,
            CornerRadius::same(5),
            Stroke::new(1.0, BORDER),
            egui::StrokeKind::Inside,
        );
        p.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            format!("{value}/255"),
            egui::FontId::proportional(12.0),
            if value > 140 {
                Color32::from_rgb(10, 14, 18)
            } else {
                TEXT_MAIN
            },
        );
    });
}

fn draw_stick(
    ui: &mut egui::Ui,
    label: &str,
    raw_x: u8,
    raw_y: u8,
    dz: f32,
    clicked: bool,
    invert_y: bool,
) {
    ui.vertical(|ui| {
        ui.label(
            RichText::new(format!("{label} ({raw_x:3}, {raw_y:3})"))
                .size(11.5)
                .color(TEXT_DIM),
        );
        ui.add_space(3.0);
        let side = 128.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(side), egui::Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(6), CARD_BG);
        p.rect_stroke(
            rect,
            CornerRadius::same(6),
            Stroke::new(1.0, BORDER),
            egui::StrokeKind::Inside,
        );

        let c = rect.center();
        let r = side * 0.44;
        p.line_segment(
            [Pos2::new(c.x - r, c.y), Pos2::new(c.x + r, c.y)],
            Stroke::new(1.0, BORDER),
        );
        p.line_segment(
            [Pos2::new(c.x, c.y - r), Pos2::new(c.x, c.y + r)],
            Stroke::new(1.0, BORDER),
        );
        p.circle_stroke(c, r, Stroke::new(1.0, BORDER));
        if dz > 0.0 {
            p.circle_stroke(c, r * dz.min(0.95), Stroke::new(1.0, ACCENT_AMBER));
        }

        let nx = ((raw_x as f32 - 127.0) / 128.0).clamp(-1.0, 1.0);
        let mut ny = ((raw_y as f32 - 127.0) / 128.0).clamp(-1.0, 1.0);
        if invert_y {
            ny = -ny;
        }
        let dot = Pos2::new(c.x + nx * r, c.y + ny * r);
        let dot_color = if clicked { ACCENT_AMBER } else { ACCENT_GREEN };
        p.circle_filled(dot, 6.0, dot_color);
    });
}

fn action_mut(cfg: &mut Config, btn: ExtraBtn) -> &mut Action {
    match btn {
        ExtraBtn::L4 => &mut cfg.bindings.l4,
        ExtraBtn::R4 => &mut cfg.bindings.r4,
        ExtraBtn::Pl => &mut cfg.bindings.pl,
        ExtraBtn::Pr => &mut cfg.bindings.pr,
    }
}

fn action_kind(a: &Action) -> u8 {
    match a {
        Action::None => 0,
        Action::Screenshot => 1,
        Action::Hotkey { .. } => 2,
        Action::DiscordOverlayMouse { .. } => 3,
        Action::Command { .. } => 4,
    }
}

fn kind_label(kind: u8) -> &'static str {
    match kind {
        0 => "Отключено",
        1 => "Скриншот (WinAPI)",
        2 => "Горячие клавиши",
        3 => "Оверлей Discord + мышь",
        4 => "Команда / скрипт",
        _ => "Отключено",
    }
}

fn default_action_for_kind(kind: u8) -> Action {
    match kind {
        1 => Action::Screenshot,
        2 => Action::Hotkey {
            keys: "F13".to_string(),
        },
        3 => Action::DiscordOverlayMouse { hotkey: None },
        4 => Action::Command {
            program: String::new(),
            args: Vec::new(),
        },
        _ => Action::None,
    }
}

fn egui_key_to_token(key: Key) -> Option<&'static str> {
    Some(match key {
        Key::A => "A",
        Key::B => "B",
        Key::C => "C",
        Key::D => "D",
        Key::E => "E",
        Key::F => "F",
        Key::G => "G",
        Key::H => "H",
        Key::I => "I",
        Key::J => "J",
        Key::K => "K",
        Key::L => "L",
        Key::M => "M",
        Key::N => "N",
        Key::O => "O",
        Key::P => "P",
        Key::Q => "Q",
        Key::R => "R",
        Key::S => "S",
        Key::T => "T",
        Key::U => "U",
        Key::V => "V",
        Key::W => "W",
        Key::X => "X",
        Key::Y => "Y",
        Key::Z => "Z",
        Key::Num0 => "0",
        Key::Num1 => "1",
        Key::Num2 => "2",
        Key::Num3 => "3",
        Key::Num4 => "4",
        Key::Num5 => "5",
        Key::Num6 => "6",
        Key::Num7 => "7",
        Key::Num8 => "8",
        Key::Num9 => "9",
        Key::F1 => "F1",
        Key::F2 => "F2",
        Key::F3 => "F3",
        Key::F4 => "F4",
        Key::F5 => "F5",
        Key::F6 => "F6",
        Key::F7 => "F7",
        Key::F8 => "F8",
        Key::F9 => "F9",
        Key::F10 => "F10",
        Key::F11 => "F11",
        Key::F12 => "F12",
        Key::F13 => "F13",
        Key::F14 => "F14",
        Key::F15 => "F15",
        Key::F16 => "F16",
        Key::F17 => "F17",
        Key::F18 => "F18",
        Key::F19 => "F19",
        Key::F20 => "F20",
        Key::F21 => "F21",
        Key::F22 => "F22",
        Key::F23 => "F23",
        Key::F24 => "F24",
        Key::Space => "Space",
        Key::Enter => "Enter",
        Key::Tab => "Tab",
        Key::Backspace => "Backspace",
        Key::Backtick => "Backtick",
        Key::Insert => "Insert",
        Key::Delete => "Delete",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PageUp",
        Key::PageDown => "PageDown",
        Key::ArrowUp => "Up",
        Key::ArrowDown => "Down",
        Key::ArrowLeft => "Left",
        Key::ArrowRight => "Right",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_render_live_charge_and_frequency_at_both_widths() {
        let shared = SharedState::new(Config::default());
        shared.update_status(|s| s.battery_pct = Some(67));
        *shared.live_hz.lock().unwrap() = 978.;
        *shared.live_raw.lock().unwrap() = Some(RawState::default());
        let mut page = Gamepad::from_session(shared, None);
        for width in [600., 1120.] {
            let ctx = egui::Context::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(width, 820.),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                page.show(ui, None, false);
            });
            output.textures_delta.clear();
            let labels: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text()),
                    _ => None,
                })
                .collect();
            for label in [
                "Заряд 67%",
                "978 Гц",
                "Дополнительные кнопки",
                "Состояние геймпада",
            ] {
                assert!(labels.contains(&label), "{label}: {labels:?}");
            }
        }
    }
}
