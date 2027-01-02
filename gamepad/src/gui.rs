use crate::bindings::{Choice, Discord, GameBar, Media, Nvidia, XboxKey};
use crate::bridge::{BridgePhase, StatusSnapshot};
use crate::config::{self, Action, Config};
use crate::drivers::{self, DriverStatus};
use crate::hid::RawState;
use crate::motors::{Motor, Pulse, Xbox};
mod rgb;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Bindings,
    Lighting,
    Settings,
    Drivers,
}

use crate::{actions, Session, SharedState};
use egui::{self, Color32, CornerRadius, Key, Pos2, RichText, Stroke, Vec2};
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
const BG_DARK: Color32 = Color32::from_rgb(16, 23, 32);
const PANEL_BG: Color32 = Color32::from_rgb(24, 35, 47);
const CARD_BG: Color32 = Color32::from_rgb(19, 29, 41);
const BORDER: Color32 = Color32::from_rgb(51, 68, 86);
const TEXT_MAIN: Color32 = Color32::from_rgb(232, 236, 242);
const TEXT_DIM: Color32 = Color32::from_rgb(166, 183, 201);
const ACCENT_GREEN: Color32 = Color32::from_rgb(141, 210, 173);
const ACCENT_CYAN: Color32 = Color32::from_rgb(6, 182, 212);
const ACCENT_AMBER: Color32 = Color32::from_rgb(255, 201, 119);
const ACCENT_RED: Color32 = Color32::from_rgb(239, 68, 68);
const ACCENT_SLATE: Color32 = Color32::from_rgb(100, 116, 139);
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
            ExtraBtn::L4 => "L4  ·  Слева сверху",
            ExtraBtn::R4 => "R4  ·  Справа сверху",
            ExtraBtn::Pl => "PL  ·  Левый лепесток",
            ExtraBtn::Pr => "PR  ·  Правый лепесток",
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
    rgb: rgb::Editor,
    tab: Tab,
    pulse: Option<Pulse>,
    xbox: Xbox,
    using_xbox: bool,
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
    installer: Option<mpsc::Receiver<Result<(), String>>>,
    driver_status: DriverStatus,
    driver_rx: Option<mpsc::Receiver<DriverStatus>>,
    driver_recheck_at: Option<Instant>,
    nvidia: Vec<(Nvidia, Option<String>)>,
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
        Self::with_remote(false)
    }
    pub fn with_remote(remote: bool) -> Self {
        let local_cfg = config::load_or_create();
        let shared = SharedState::new(local_cfg);
        shared.paused.store(remote, Ordering::Release);
        let session = (!remote).then(|| Session::start(shared.clone())).flatten();
        Self::from_session(shared, session)
    }
    fn from_session(shared: Arc<SharedState>, session: Option<Session>) -> Self {
        let local_cfg = shared.config_clone();
        Self {
            tab: Tab::Bindings,
            rgb: rgb::Editor::default(),
            pulse: None,
            xbox: Xbox::new(),
            using_xbox: false,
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
            installer: None,
            driver_status: DriverStatus::default(),
            driver_rx: None,
            driver_recheck_at: None,
            nvidia: nvidia_bindings(),
        }
    }
    pub fn set_remote(&self, remote: bool) {
        self.shared.paused.store(remote || self.paused, Ordering::Release);
    }
    pub fn tick(&mut self) {
        if self.session.is_none() && Instant::now() >= self.retry_at {
            self.session = Session::start(self.shared.clone());
            self.retry_at = Instant::now() + Duration::from_secs(3);
        }
    }

    pub fn select_settings(&mut self) {
        self.tab = Tab::Settings;
    }

    pub fn enter(&mut self) {
        self.nvidia = nvidia_bindings();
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
        if let Some(rx) = &self.installer {
            let result = match rx.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => Some(Err("Установка прервана".into())),
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if let Some(result) = result {
                self.installer = None;
                self.set_toast(match result {
                    Ok(()) if cfg!(feature = "bundled-drivers") => {
                        "Установка завершена. Перезагрузи ПК и настрой HidHide.".to_string()
                    }
                    Ok(()) => "Запущена установка через winget".to_string(),
                    Err(e) => e,
                });
                self.start_driver_probe();
            }
        }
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
        if let Err(err) = validate_bindings(&self.draft_cfg) {
            self.set_toast(err);
            return;
        }
        self.recording = None;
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
            Shortcut::Rumble => {
                if self.shared.live_telemetry().0.is_some() {
                    self.test_motor(Motor::Both);
                } else {
                    self.set_toast("Для теста XInput открой страницу геймпада.");
                }
            }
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
                self.recording = None;
                self.nvidia = nvidia_bindings();
                match std::fs::read_to_string(config::config_path())
                    .map_err(|e| e.to_string())
                    .and_then(|s| serde_json::from_str::<Config>(&s).map_err(|e| e.to_string()))
                {
                    Ok(mut cfg) => {
                        if let Err(err) = validate_bindings(&cfg) {
                            self.set_toast(err);
                            return;
                        }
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
        self.using_xbox = xinput && self.raw.is_none();
        self.rgb
            .update(ui, self.using_xbox, self.tab == Tab::Lighting);
        if self.using_xbox {
            self.raw = self.xbox.sample();
        }
        if self
            .pulse
            .is_some_and(|pulse| pulse.until <= Instant::now())
        {
            self.pulse = None;
        }
        self.poll_driver_probe();
        self.handle_hotkey_recording(ui.ctx());
        ui.ctx()
            .request_repaint_after(Duration::from_millis(if self.raw.is_some() {
                33
            } else {
                300
            }));
        let style = ui.style_mut();
        style.spacing.interact_size.y = 25.;
        style.spacing.button_padding = egui::vec2(10., 5.);
        style.spacing.item_spacing = egui::vec2(8., 6.);
        style.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(37, 53, 70);
        style.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(51, 72, 93);
        style.visuals.extreme_bg_color = BG_DARK;
        style.visuals.selection.bg_fill = Color32::from_rgb(44, 73, 87);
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
                        |(pct, charging)| crate::charge_label(pct, charging),
                    );
                    let label = ui.label(RichText::new(charge).size(16.).strong().color(ACCENT_GREEN));
                    if let Some((percent, charging)) = power {
                        label.on_hover_text(format!(
                            "Геймпад сообщает {percent}%. Флаг зарядки — {}. Подключение кабеля отдельно не определяется.",
                            if charging { "1" } else { "0" }
                        ));
                    }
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
                                (ACCENT_SLATE, "Ожидание подключения")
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
            .show(ui, |ui| {
                if self.tab == Tab::Lighting {
                    ui.label("Профили сохраняются отдельно от назначений геймпада.");
                } else {
                    self.draw_footer(ui);
                }
            });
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
                                self.draw_settings_panel(&mut cols[1]);
                            });
                        } else {
                            self.draw_live_panel(ui);
                            ui.add_space(10.);
                            self.draw_settings_panel(ui);
                            ui.add_space(10.);
                        }
                    });
            });
        back
    }
    fn test_motor(&mut self, motor: Motor) {
        let pulse = Pulse::new(motor, self.rgb.test_levels());
        if self.shared.live_telemetry().0.is_some() && !self.paused {
            *self.shared.test_rumble.lock().unwrap() = Some(pulse);
        } else if !self.using_xbox || !self.xbox.play(pulse) {
            self.set_toast("Не удалось запустить мотор. Проверь подключение геймпада.");
            return;
        }
        self.pulse = Some(pulse);
    }

    fn draw_live_panel(&mut self, ui: &mut egui::Ui) {
        let s = self.raw.unwrap_or(RawState {
            lx: 128,
            ly: 128,
            rx: 128,
            ry: 128,
            hat: 8,
            ..Default::default()
        });
        card(ui, "Состояние геймпада", |ui| {
            let motor = self.pulse.map(|pulse| pulse.motor);
            crate::controller::draw(ui, &s, motor);
            if self.using_xbox && self.raw.is_none() {
                ui.label(RichText::new("Для теста XInput подключи один геймпад.").color(TEXT_DIM));
            } else if self.raw.is_none() || self.using_xbox {
                ui.label(
                    RichText::new("Для D-Input выключи геймпад, зажми B и включи кнопкой Home.")
                        .size(12.)
                        .color(TEXT_DIM),
                );
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "L  {:3} / {:3}     R  {:3} / {:3}",
                            s.lx, s.ly, s.rx, s.ry
                        ))
                        .monospace()
                        .color(TEXT_DIM),
                    );
                    ui.label(RichText::new(" ·  D-Input").color(ACCENT_GREEN));
                });
            }
            ui.collapsing("Оси стиков и датчики", |ui| {
                let dz = self.draft_cfg.deadzone_percent as f32 / 100.;
                ui.horizontal(|ui| {
                    draw_stick(
                        ui,
                        "Левый",
                        s.lx,
                        s.ly,
                        dz,
                        s.l3,
                        self.draft_cfg.invert_left_y,
                    );
                    draw_stick(
                        ui,
                        "Правый",
                        s.rx,
                        s.ry,
                        dz,
                        s.r3,
                        self.draft_cfg.invert_right_y,
                    );
                });
                if let Some([x, y, z, gx, gy, gz]) = s.imu {
                    ui.monospace(format!("ACC  {x:6} {y:6} {z:6}\nGYRO {gx:6} {gy:6} {gz:6}"));
                } else {
                    ui.weak("Нет данных IMU");
                }
            });
            if let Some(note) = &self.status.last_note {
                ui.small(note);
            }
        });
        ui.add_space(8.);
        card(ui, "Тест вибрации", |ui| {
            self.rgb.test_controls(ui);
            ui.add_enabled_ui(
                self.raw.is_some() && (self.using_xbox || !self.paused),
                |ui| {
                    ui.columns(3, |cols| {
                        for (col, (motor, name)) in cols.iter_mut().zip([
                            (Motor::Left, "Левый"),
                            (Motor::Right, "Правый"),
                            (Motor::Both, "Оба мотора"),
                        ]) {
                            let active = self.pulse.is_some_and(|pulse| pulse.motor == motor);
                            let b = egui::Button::new(RichText::new(name).color(if active {
                                BG_DARK
                            } else {
                                TEXT_MAIN
                            }))
                            .fill(if active {
                                ACCENT_AMBER
                            } else {
                                Color32::from_rgb(39, 56, 73)
                            });
                            if col.add_sized([col.available_width(), 34.], b).clicked() {
                                self.test_motor(motor);
                            }
                        }
                    });
                },
            );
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
                    let label = if cfg!(feature = "bundled-drivers") {
                        "Установить из приложения"
                    } else {
                        "Установить через winget"
                    };
                    if self.installer.is_some() {
                        ui.spinner();
                        ui.label("Установка драйверов…");
                    } else if ui
                        .add(egui::Button::new(RichText::new(label).strong()).fill(ACCENT_GREEN))
                        .clicked()
                    {
                        let (tx, rx) = mpsc::channel();
                        self.installer = Some(rx);
                        let ctx = ui.ctx().clone();
                        let missing = (!ds.vigembus_installed, !ds.hidhide_installed);
                        std::thread::spawn(move || {
                            let _ = tx.send(drivers::install_missing_drivers(missing.0, missing.1));
                            ctx.request_repaint();
                        });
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
        ui.horizontal(|ui| {
            for (tab, name) in [
                (Tab::Bindings, "Назначения"),
                (Tab::Lighting, "Профили"),
                (Tab::Settings, "Настройки"),
                (Tab::Drivers, "Драйверы"),
            ] {
                let active = self.tab == tab;
                let text = RichText::new(name).size(14.).color(if active {
                    ACCENT_AMBER
                } else {
                    TEXT_DIM
                });
                let response = ui.add(
                    egui::Button::new(text)
                        .frame(false)
                        .min_size(Vec2::new(98., 31.)),
                );
                if active {
                    ui.painter().hline(
                        response.rect.x_range(),
                        response.rect.bottom(),
                        Stroke::new(2., ACCENT_AMBER),
                    );
                }
                if response.clicked() {
                    self.tab = tab;
                    self.recording = None;
                }
            }
        });
        ui.add_space(4.);
        match self.tab {
            Tab::Lighting => card(ui, "Подсветка и вибрация", |ui| {
                self.rgb.show(ui)
            }),
            Tab::Drivers => self.draw_drivers_panel(ui),
            Tab::Settings => self.general(ui),
            Tab::Bindings => card(ui, "Дополнительные кнопки", |ui| {
                for btn in [ExtraBtn::L4, ExtraBtn::R4, ExtraBtn::Pl, ExtraBtn::Pr] {
                    self.draw_binding_row(ui, btn);
                    ui.add_space(6.0);
                }
            }),
        }
    }

    fn general(&mut self, ui: &mut egui::Ui) {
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
        });
    }
    fn draw_binding_row(&mut self, ui: &mut egui::Ui, btn: ExtraBtn) {
        let recording = self.recording == Some(btn);
        let mut changed = false;
        let mut toggle_record = false;
        let mut reset_record = false;
        let overlay = self.draft_cfg.overlay_hotkey.clone();
        let slot = action_mut(&mut self.draft_cfg, btn);
        let nvidia = &self.nvidia;
        ui.push_id(btn.label(), |ui| {
            egui::Frame::new()
                .fill(CARD_BG)
                .corner_radius(8)
                .stroke(Stroke::new(
                    1.,
                    if recording { EXTRA_ACTIVE } else { BORDER },
                ))
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(btn.label()).strong().color(TEXT_MAIN));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let mut kind = action_kind(slot);
                            egui::ComboBox::from_id_salt("kind")
                                .width(192.)
                                .selected_text(KINDS[kind])
                                .show_ui(ui, |ui| {
                                    for (index, label) in KINDS.iter().enumerate() {
                                        if ui.selectable_value(&mut kind, index, *label).changed() {
                                            *slot = default_action_for_kind(kind);
                                            reset_record = true;
                                            changed = true;
                                        }
                                    }
                                });
                        });
                    });
                    match slot {
                        Action::None => {}
                        Action::Screenshot => {
                            ui.weak("Снимок активного экрана в PNG и буфер обмена");
                        }
                        Action::NvidiaDirect { command } => {
                            changed |= choose(ui, command);
                            if let Some(key) = crate::nvidia::fallback(*command) {
                                let keys = nvidia.iter()
                                    .find(|(k, _)| *k == key)
                                    .and_then(|(_, s)| s.as_deref())
                                    .unwrap_or("не назначено");
                                ui.weak(format!("NVIDIA App · при лимите {keys}"));
                            } else {
                                ui.weak("NVIDIA App · только напрямую");
                            }
                        }
                        Action::Nvidia { command } => {
                            changed |= choose(ui, command);
                            if let Some((_, Some(keys))) =
                                nvidia.iter().find(|(cmd, _)| cmd == command)
                            {
                                ui.weak(format!("Через NVIDIA Overlay  ·  {keys}"));
                            } else {
                                ui.colored_label(ACCENT_AMBER, "Сочетание не найдено в NVIDIA App");
                            }
                        }
                        Action::Discord { command } => {
                            changed |= choose(ui, command);
                            ui.weak(match command {
                                Discord::Overlay => format!("Сочетание Discord · {overlay}"),
                                Discord::SmartShare => "Игра или выбор источника. Правый стик — курсор, A — выбор, B — отмена. Повторное нажатие остановит показ.".to_owned(),
                                _ => "Переключатель Discord Phoenix · без клавиатуры".to_owned(),
                            });
                        }
                        Action::GameBar { command } => {
                            changed |= choose(ui, command);
                            ui.weak(format!("Через Game Bar  ·  {}", command.code()));
                        }
                        Action::Media { command } => changed |= choose(ui, command),
                        Action::Xbox { button } => {
                            changed |= choose(ui, button);
                            ui.weak("Удерживается до отпускания кнопки");
                        }
                        Action::Hotkey { keys } => {
                            ui.horizontal(|ui| {
                                changed |= ui
                                    .add_enabled(
                                        !recording,
                                        egui::TextEdit::singleline(keys)
                                            .hint_text("Например, Ctrl+F9")
                                            .desired_width(165.),
                                    )
                                    .changed();
                                if ui
                                    .button(if recording {
                                        "Отмена (Esc)"
                                    } else {
                                        "Записать"
                                    })
                                    .clicked()
                                {
                                    toggle_record = true;
                                }
                                ui.menu_button("F13–F24", |ui| {
                                    for n in 13..=24 {
                                        let fk = format!("F{n}");
                                        if ui.selectable_label(*keys == fk, &fk).clicked() {
                                            *keys = fk;
                                            changed = true;
                                            reset_record = true;
                                            ui.close();
                                        }
                                    }
                                });
                            });
                            if recording {
                                ui.colored_label(EXTRA_ACTIVE, "Нажми сочетание клавиш");
                            } else if let Err(err) = actions::parse_hotkey(keys) {
                                ui.colored_label(ACCENT_AMBER, err);
                            } else if let Some((cmd, _)) = nvidia.iter().find(|(_, k)| {
                                k.as_ref()
                                    .is_some_and(|k| k.eq_ignore_ascii_case(keys.trim()))
                            }) {
                                let direct = match cmd {
                                    Nvidia::Record => Some(crate::bindings::Direct::Record),
                                    Nvidia::SaveReplay => Some(crate::bindings::Direct::SaveReplay),
                                    Nvidia::Replay => Some(crate::bindings::Direct::Replay),
                                    Nvidia::Stats => Some(crate::bindings::Direct::Stats),
                                    Nvidia::Screenshot => Some(crate::bindings::Direct::Screenshot),
                                    _ => None,
                                };
                                ui.horizontal_wrapped(|ui| {
                                    ui.weak(format!("NVIDIA · {}", cmd.label()));
                                    if let Some(command) = direct {
                                        if ui
                                            .small_button("Напрямую")
                                            .on_hover_text(
                                                "Заменить комбинацию прямой командой NVIDIA App",
                                            )
                                            .clicked()
                                        {
                                            *slot = Action::NvidiaDirect { command };
                                            changed = true;
                                            reset_record = true;
                                        }
                                    }
                                });
                            }
                        }
                        Action::DiscordOverlayMouse { hotkey } => {
                            ui.horizontal(|ui| {
                                let mut keys = hotkey.clone().unwrap_or_else(|| overlay.clone());
                                ui.label("Оверлей");
                                if ui
                                    .add_enabled(
                                        !recording,
                                        egui::TextEdit::singleline(&mut keys).desired_width(135.),
                                    )
                                    .changed()
                                {
                                    *hotkey = Some(keys);
                                    changed = true;
                                }
                                if ui
                                    .button(if recording {
                                        "Отмена"
                                    } else {
                                        "Записать"
                                    })
                                    .clicked()
                                {
                                    toggle_record = true;
                                }
                                if hotkey.is_some() && ui.small_button("Сброс").clicked() {
                                    *hotkey = None;
                                    changed = true;
                                    reset_record = true;
                                }
                            });
                            ui.weak("Правый стик — курсор, левый — прокрутка, A — клик, B — выход");
                        }
                        Action::Command { program, args } => {
                            changed |= ui
                                .add(
                                    egui::TextEdit::singleline(program)
                                        .hint_text("Путь к программе")
                                        .desired_width(f32::INFINITY),
                                )
                                .changed();
                            let mut remove = None;
                            for (i, arg) in args.iter_mut().enumerate() {
                                ui.horizontal(|ui| {
                                    changed |= ui
                                        .add(egui::TextEdit::singleline(arg).hint_text("Аргумент"))
                                        .changed();
                                    if ui.small_button("Удалить").clicked() {
                                        remove = Some(i);
                                    }
                                });
                            }
                            if let Some(i) = remove {
                                args.remove(i);
                                changed = true;
                            }
                            if ui.small_button("+ Аргумент").clicked() {
                                args.push(String::new());
                                changed = true;
                            }
                        }
                    }
                });
        });
        self.dirty |= changed;
        if reset_record {
            self.recording = None;
        } else if toggle_record {
            self.recording = (!recording).then_some(btn);
        }
    }

    fn draw_footer(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let save_btn = egui::Button::new(
                RichText::new(if self.dirty {
                    "Сохранить изменения"
                } else {
                    "Сохранено"
                })
                .strong()
                .color(if self.dirty { BG_DARK } else { TEXT_DIM }),
            )
            .fill(if self.dirty { ACCENT_AMBER } else { CARD_BG });

            if ui.add_enabled(self.dirty, save_btn).clicked() {
                self.save_config();
            }

            if ui
                .add_enabled(self.dirty, egui::Button::new("Отменить"))
                .clicked()
            {
                self.recording = None;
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
        .corner_radius(CornerRadius::same(12))
        .stroke(Stroke::new(1.0, BORDER))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new(title).strong().size(16.).color(TEXT_MAIN));
            ui.add_space(8.0);
            add_contents(ui);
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
        let side = 124.0;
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

fn nvidia_bindings() -> Vec<(Nvidia, Option<String>)> {
    Nvidia::ALL
        .iter()
        .map(|&cmd| (cmd, config::nvidia_keys(cmd)))
        .collect()
}

fn choose<C: Choice>(ui: &mut egui::Ui, current: &mut C) -> bool {
    let old = *current;
    egui::ComboBox::from_id_salt("operation")
        .width(ui.available_width())
        .selected_text(current.label())
        .show_ui(ui, |ui| {
            for &item in C::ALL {
                ui.selectable_value(current, item, item.label());
            }
        });
    *current != old
}

const KINDS: [&str; 11] = [
    "Отключено",
    "Скриншот",
    "Своя комбинация",
    "Discord + мышь",
    "Программа",
    "NVIDIA · напрямую",
    "Game Bar",
    "Мультимедиа",
    "Кнопка Xbox",
    "Discord",
    "NVIDIA · хоткей",
];
fn action_kind(a: &Action) -> usize {
    match a {
        Action::None => 0,
        Action::Screenshot => 1,
        Action::Hotkey { .. } => 2,
        Action::DiscordOverlayMouse { .. } => 3,
        Action::Command { .. } => 4,
        Action::NvidiaDirect { .. } => 5,
        Action::Nvidia { .. } => 10,
        Action::GameBar { .. } => 6,
        Action::Media { .. } => 7,
        Action::Xbox { .. } => 8,
        Action::Discord { .. } => 9,
    }
}
fn default_action_for_kind(kind: usize) -> Action {
    match kind {
        1 => Action::Screenshot,
        2 => Action::Hotkey {
            keys: String::new(),
        },
        3 => Action::DiscordOverlayMouse { hotkey: None },
        4 => Action::Command {
            program: String::new(),
            args: vec![],
        },
        5 => Action::NvidiaDirect {
            command: crate::bindings::Direct::Record,
        },
        10 => Action::Nvidia {
            command: Nvidia::Record,
        },
        6 => Action::GameBar {
            command: GameBar::Overlay,
        },
        7 => Action::Media {
            command: Media::PlayPause,
        },
        8 => Action::Xbox { button: XboxKey::A },
        9 => Action::Discord {
            command: Discord::Mute,
        },
        _ => Action::None,
    }
}
fn validate_bindings(cfg: &Config) -> Result<(), String> {
    let b = &cfg.bindings;
    for (label, slot) in [("L4", &b.l4), ("R4", &b.r4), ("PL", &b.pl), ("PR", &b.pr)] {
        let keys = match slot {
            Action::Hotkey { keys } => keys,
            Action::Discord {
                command: Discord::Overlay,
            } => &cfg.overlay_hotkey,
            Action::DiscordOverlayMouse { hotkey } => {
                hotkey.as_ref().unwrap_or(&cfg.overlay_hotkey)
            }
            Action::Command { program, .. } if program.trim().is_empty() => {
                return Err(format!("{label} · Укажи программу"))
            }
            _ => continue,
        };
        actions::parse_hotkey(keys).map_err(|e| format!("{label} · {e}"))?;
    }
    Ok(())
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
    fn every_binding_has_a_single_serialized_action() {
        for index in 0..KINDS.len() {
            let action = default_action_for_kind(index);
            let encoded = serde_json::to_value(&action).unwrap();
            let loaded: Action = serde_json::from_value(encoded.clone()).unwrap();
            assert_eq!(action_kind(&loaded), index);
            if index != 2 {
                assert!(encoded.get("keys").is_none());
            }
        }
        let old: Action =
            serde_json::from_value(serde_json::json!({"type":"hotkey","keys":"F14"})).unwrap();
        assert!(matches!(old,Action::Hotkey{keys} if keys=="F14"));
    }
    #[test]
    fn lighting_editor_opens_without_a_device() {
        let mut page = Gamepad::from_session(SharedState::new(Config::default()), None);
        page.tab = Tab::Lighting;
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(1120., 860.),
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
        for title in [
            "Профили",
            "Подсветка и вибрация",
            "Яркость",
            "Левый мотор",
            "Правый мотор",
            "Пресет 1",
            "Пресет 2",
            "Пресет 3",
            "24 LED",
            "Сохранить на ПК",
        ] {
            assert!(labels.contains(&title), "{title}: {labels:?}");
        }
    }
    #[test]
    fn taskbar_opens_settings_with_live_charging_flag() {
        let shared = SharedState::new(Config::default());
        shared.update_status(|s| {
            s.battery_pct = Some(100);
            s.charging = true;
        });
        let mut page = Gamepad::from_session(shared, None);
        page.select_settings();
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(1120., 820.),
                )),
                ..Default::default()
            },
            |ui| {
                page.show(ui, None, false);
            },
        );
        output.textures_delta.clear();
        for label in ["Заряд 100% · Заряжается", "Общие настройки"] {
            assert!(
                output.shapes.iter().any(|s| {
                    matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == label)
                }),
                "{label}"
            );
        }
    }
    #[test]
    fn settings_render_live_charge_and_frequency_at_both_widths() {
        let shared = SharedState::new(Config::default());
        shared.update_status(|s| s.battery_pct = Some(67));
        *shared.live_hz.lock().unwrap() = 978.;
        *shared.live_raw.lock().unwrap() = Some(RawState {
            hat: 8,
            lx: 128,
            ly: 128,
            rx: 128,
            ry: 128,
            ..Default::default()
        });
        let mut page = Gamepad::from_session(shared, None);
        for width in [600., 1120.] {
            let ctx = egui::Context::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(width, if width < 800. { 1650. } else { 820. }),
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
                "Заряд 67% · Не заряжается",
                "978 Гц",
                "Дополнительные кнопки",
                "Состояние геймпада",
                "Левый",
                "Правый",
                "Оба мотора",
            ] {
                assert!(labels.contains(&label), "{label}: {labels:?}");
            }
        }
    }
}
