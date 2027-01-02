use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, Context, FontData, FontDefinitions, FontFamily, FontId, Frame,
    Layout, Margin, Painter, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2,
    ViewportCommand, pos2, vec2,
};

use crate::devices::{DEVICES, Device, Kind, Presence};
use crate::monitors::{
    self, Command, DISPLAY_LABELS, DISPLAY_NAMES, Placement, Snapshot, WHEEL_STEP,
};
use crate::panel::{Icons, Item};
use crate::tray::{Event, Tray};
mod deck;
mod fifine;
mod headphones;
mod kiyo;
mod models;
mod presets;
mod msi;
mod redmi;
mod pulsar;
mod skyfall;
mod transfer;
use crate::microphone;

const BACKGROUND: Color32 = Color32::from_rgb(16, 23, 32);
const SURFACE: Color32 = Color32::from_rgb(24, 35, 47);
const OUTLINE: Color32 = Color32::from_rgb(46, 61, 75);
const TEXT: Color32 = Color32::from_rgb(238, 242, 246);
const MUTED: Color32 = Color32::from_rgb(163, 179, 194);
const SUN: Color32 = Color32::from_rgb(255, 201, 119);
const READY: Color32 = Color32::from_rgb(141, 210, 173);
const GUTTER: f32 = 12.0;
const DEVICE_INTERVAL: Duration = Duration::from_secs(4);
const REFRESH_INTERVAL: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Deck,
    Keyboard,
    Camera,
    Mouse,
    Devices,
    Computer(Computer),
    Displays,
    Headset,
    Microphone,
    Gamepad,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Computer {
    Pc,
    Other,
    Notifications,
}

impl Computer {
    const ALL: [Self; 3] = [Self::Pc, Self::Other, Self::Notifications];

    fn name(self) -> &'static str {
        match self {
            Self::Pc => "VPN PC",
            Self::Other => "Другие девайсы",
            Self::Notifications => "Всплывающие уведомления",
        }
    }
}

pub struct Dashboard {
    deck: deck::Editor,
    keyboard: skyfall::Panel,
    camera: kiyo::CameraPage,
    transfer: transfer::Transfer,
    presets: presets::Controls,
    mouse: pulsar::Editor,
    mic: microphone::Client,
    mic_tray: crate::mic_tray::MicTray,
    meter_at: Instant,
    headset: Option<crate::battery::Battery>,
    headphones: headphones::SettingsPage,
    redmi: crate::redmi::Watch,
    gamepad: gamepad::Gamepad,
    remote: bool,
    minimize_on_start: bool,
    battery: Option<crate::battery::Battery>,
    page: Page,
    monitor_tx: Sender<Command>,
    updates: Receiver<Snapshot>,
    snapshot: Snapshot,
    loaded: bool,
    next_refresh: Instant,
    sliders: [Option<u32>; 4],
    dragging: [bool; 4],
    tray: Option<Tray>,
    events: Receiver<Event>,
    icons: Icons,
    tray_visible: bool,
    tray_wheel: bool,
    hidden: bool,
    quitting: bool,
    preference_error: bool,
}

impl Dashboard {
    pub fn new(context: &Context) -> Self {
        configure_theme(context);
        let (monitor_tx, updates) = monitors::start(context.clone());
        let icons = preference_path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|value| Icons::decode(&value))
            .unwrap_or_default();
        let remote = crate::session::remote();
        let gamepad = gamepad::Gamepad::with_remote(remote);
        let presets = presets::Controls::new(context);
        let mic = microphone::Client::start(context.clone());
        let mic_tray = crate::mic_tray::MicTray::start(context.clone());
        let mouse = pulsar::Editor::new(context.clone());
        let redmi = crate::redmi::Watch::new(context.clone());
        let (tray, events) = Tray::start(
            context.clone(),
            redmi.clone(),
            mic.clone(),
            mouse.client.shared.clone(),
            monitor_tx.clone(),
            icons,
            gamepad.shared.clone(),
        );
        let mut app = Self {
            deck: deck::Editor::new(mic.clone(), redmi.clone(), presets.commands.clone()),
            keyboard: Default::default(),
            mouse,
            mic,
            mic_tray,
            meter_at: Instant::now(),
            headset: None,
            headphones: Default::default(),
            redmi,
            transfer: Default::default(),
            presets,
            camera: kiyo::CameraPage::watching(context),
            gamepad,
            remote,
            minimize_on_start: std::env::args().any(|arg| arg == "--minimized"),
            battery: None,
            page: if !remote && std::env::args().any(|arg| arg == "--keyboard") {
                Page::Keyboard
            } else {
                Page::Devices
            },
            monitor_tx,
            updates,
            snapshot: Snapshot::default(),
            loaded: false,
            next_refresh: Instant::now() + DEVICE_INTERVAL,
            sliders: [None; 4],
            dragging: [false; 4],
            tray,
            events,
            icons,
            tray_visible: false,
            tray_wheel: false,
            hidden: false,
            quitting: false,
            preference_error: false,
        };
        if !remote && std::env::args().any(|arg| arg == "--gamepad" || arg == "--settings") {
            app.open_gamepad();
        }
        app
    }

    fn refresh(&mut self) {
        let _ = self.monitor_tx.send(Command::Refresh);
        self.next_refresh = Instant::now()
            + if self.page != Page::Displays {
                DEVICE_INTERVAL
            } else {
                REFRESH_INTERVAL
            };
    }

    fn show(&mut self, context: &Context) {
        self.hidden = false;
        context.send_viewport_cmd(ViewportCommand::Visible(true));
        context.send_viewport_cmd(ViewportCommand::Minimized(false));
        context.send_viewport_cmd(ViewportCommand::Focus);
        self.refresh();
    }

    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
            ui.painter()
                .rect_filled(rect, 12.0, Color32::from_rgb(59, 47, 35));
            sun(ui.painter(), rect.center(), 8.0, SUN);
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.label(RichText::new("Устройства").size(32.0).strong().color(TEXT));
                ui.label(RichText::new("my-devices").size(13.0).color(MUTED));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.refresh_button(ui);
                self.transfer.buttons(ui);
                if self.remote {
                    ui.add_space(8.);
                    ui.label(RichText::new("RDP").strong().size(16.).color(SUN))
                        .on_hover_text("Управление периферией доступно за локальным ПК");
                } else if crate::session::play() {
                    ui.label(RichText::new("Remote Play").strong().color(SUN))
                        .on_hover_text("Подсветка с ПК приостановлена");
                } else if !self.loaded {
                    ui.label(RichText::new("Определяем устройства…").color(MUTED));
                }
            });
        });
    }

    fn refresh_button(&mut self, ui: &mut Ui) {
        if ui
            .add(egui::Button::new("Обновить").min_size(vec2(100.0, 32.0)))
            .clicked()
        {
            if self.page == Page::Devices && !self.remote {
                self.keyboard.refresh();
                if self.headset.is_some() {
                    self.headphones.refresh(ui.ctx());
                }
            }
            self.refresh();
        }
    }

    fn section_header(&mut self, ui: &mut Ui, name: &str, refresh: bool) {
        ui.horizontal(|ui| {
            if ui
                .add(egui::Button::new("← Устройства").min_size(vec2(112.0, 32.0)))
                .clicked()
            {
                self.back_to_devices();
            }
            if refresh {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.refresh_button(ui)
                });
            }
        });
        ui.add_space(9.0);
        ui.label(RichText::new(name).size(32.0).strong().color(TEXT));
        ui.add_space(8.0);
    }

    fn computer_menu(ui: &mut Ui) -> Option<Computer> {
        let mut selected = None;
        title(ui, "Компьютер");
        ui.add_space(5.0);
        let columns = if ui.available_width() >= 780.0 { 3 } else { 1 };
        grid(ui, Computer::ALL.len(), columns, |ui, i, width| {
            let section = Computer::ALL[i];
            if navigation_tile(ui, width, section.name(), None, |painter, icon| {
                let c = icon.center();
                match section {
                    Computer::Pc => glyph(painter, c, Kind::Board),
                    Computer::Other => glyph(painter, c, Kind::Keyboard),
                    Computer::Notifications => {
                        let stroke = Stroke::new(1.25, Color32::from_rgb(176, 205, 225));
                        painter.rect_stroke(
                            Rect::from_center_size(c, vec2(19., 14.)),
                            3,
                            stroke,
                            StrokeKind::Inside,
                        );
                        for (y, end) in [(-2., 5.), (2., 1.)] {
                            painter.line_segment([c + vec2(-5., y), c + vec2(end, y)], stroke);
                        }
                    }
                }
            }) {
                selected = Some(section);
            }
        });
        selected
    }

    fn computer_page(&mut self, ui: &mut Ui, section: Computer) {
        self.section_header(ui, section.name(), section == Computer::Pc);
        if section == Computer::Pc {
            self.device_section(ui, 7..DEVICES.len(), "Комплектующие", false);
        } else if section == Computer::Other {
            if self.remote {
                ui.colored_label(MUTED, "Управление периферией недоступно по RDP");
                return;
            }
            redmi::card(ui, self.redmi.read());
            ui.add_space(GUTTER);
            msi::card(ui);
        } else {
            ui.colored_label(MUTED, "Раздел в разработке");
        }
    }

    fn display_settings(&mut self, ui: &mut Ui) {
        self.section_header(ui, "Экраны", true);
        layout_preview(ui, &self.snapshot.layout, self.loaded);
        ui.add_space(14.0);
        if self.remote {
            ui.colored_label(MUTED, "По RDP доступен только просмотр экранов сеанса");
            return;
        }
        self.monitor_section(ui);
        ui.add_space(7.0);
        self.presets.show(ui, &self.snapshot.layout);
        ui.add_space(7.0);
        self.tray_row(ui);
    }

    fn stop_mic_monitor(&self) {
        if self.page == Page::Microphone {
            let _ = self.mic.tx.send(microphone::Action::StopCheck);
        }
    }

    fn open_gamepad(&mut self) {
        self.stop_mic_monitor();
        self.gamepad.enter();
        self.page = Page::Gamepad;
        self.next_refresh = Instant::now();
    }

    fn back_to_devices(&mut self) {
        self.stop_mic_monitor();
        self.camera.close();
        self.page = Page::Devices;
        self.next_refresh = Instant::now();
        self.dragging.fill(false);
    }

    fn monitor_section(&mut self, ui: &mut Ui) {
        let adjustables = self
            .snapshot
            .displays
            .iter()
            .filter(|d| d.brightness.is_some())
            .count();
        ui.horizontal(|ui| {
            title(ui, "Яркость");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for (caption, delta) in [("+5", WHEEL_STEP), ("−5", -WHEEL_STEP)] {
                    if ui
                        .add_enabled(
                            adjustables != 0,
                            egui::Button::new(caption).min_size(vec2(44.0, 30.0)),
                        )
                        .on_hover_text("Изменить яркость трёх мониторов")
                        .clicked()
                    {
                        let _ = self.monitor_tx.send(Command::Step(delta, None));
                    }
                }
                ui.label(RichText::new("Все мониторы").color(MUTED));
            });
        });
        ui.add_space(5.0);
        let columns = if ui.available_width() >= 715.0 { 3 } else { 2 };
        grid(ui, 3, columns, |ui, index, width| {
            self.monitor_card(ui, index, width)
        });

        panel().show(ui, |ui| {
            ui.horizontal(|ui| {
                let (glyph, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                draw_monitor(ui.painter(), glyph, MUTED, false, None);
                ui.label(RichText::new("Haier TV").strong().color(TEXT));
                ui.label(RichText::new("HDMI").size(12.0).color(MUTED));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let display = self.snapshot.displays[3];
                    status(ui, self.presence(display.connected));
                });
            });
        });
    }

    fn monitor_card(&mut self, ui: &mut Ui, index: usize, width: f32) {
        let display = self.snapshot.displays[index];
        let value = self.sliders[index];
        panel().show(ui, |ui| {
            ui.set_width(width - 28.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(DISPLAY_LABELS[index]).size(12.0).color(MUTED));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    status(ui, self.presence(display.connected));
                });
            });
            ui.label(
                RichText::new(DISPLAY_NAMES[index])
                    .size(18.0)
                    .strong()
                    .color(TEXT),
            );
            let (illustration, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::hover());
            let is_wide = index == 1;
            let device_color = if value.is_some() { SUN } else { MUTED };
            draw_monitor(ui.painter(), illustration, device_color, is_wide, value);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Яркость").size(13.0).color(MUTED));
                if let Some(error) = display.error {
                    ui.label(RichText::new("Ошибка DDC/CI").size(11.0).color(SUN))
                        .on_hover_text(format!("Ответ монитора 0x{error:08X}"));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let text = value.map_or_else(|| "—".to_owned(), |value| format!("{value}%"));
                    ui.label(RichText::new(text).size(24.0).strong().color(device_color));
                });
            });
            let mut percent = value.unwrap_or(0);
            ui.spacing_mut().slider_width = ui.available_width();
            let response = ui.add_enabled(
                value.is_some(),
                egui::Slider::new(&mut percent, 0..=100)
                    .show_value(false)
                    .trailing_fill(true),
            );
            let response = if value.is_none() && display.connected {
                response.on_disabled_hover_text("Не удалось прочитать яркость монитора")
            } else {
                response.on_hover_text("Яркость монитора")
            };
            self.dragging[index] = response.dragged();
            if response.changed() {
                self.sliders[index] = Some(percent);
                let _ = self.monitor_tx.send(Command::Set {
                    slot: index,
                    percent,
                });
            }
        });
    }

    fn tray_row(&mut self, ui: &mut Ui) {
        panel().show(ui, |ui| {
            let before = self.icons;
            ui.add_enabled_ui(self.tray.is_some(), |ui| icon_menu(ui, &mut self.icons));
            if before != self.icons
                && let Some(tray) = &self.tray
            {
                tray.set_icons(self.icons);
                self.preference_error = save_preference(self.icons).is_err();
            }
            if self.icons.has(Item::Tray) && !self.tray_visible {
                ui.colored_label(SUN, "Значок в трее пока недоступен");
            } else if self.icons.any_icons() && !self.tray_wheel {
                ui.colored_label(SUN, "Колесо недоступно в этой сессии");
            }
            if self.preference_error {
                ui.label(
                    RichText::new("Не удалось сохранить выбор значков")
                        .size(12.0)
                        .color(SUN),
                );
            }
        });
    }

    fn device_section(
        &mut self,
        ui: &mut Ui,
        range: std::ops::Range<usize>,
        name: &str,
        display_tile: bool,
    ) {
        title(ui, name);
        ui.add_space(5.0);
        let columns = if ui.available_width() >= 920.0 {
            4
        } else if ui.available_width() >= 720.0 {
            3
        } else {
            2
        };
        grid(
            ui,
            range.len() + usize::from(display_tile),
            columns,
            |ui, offset, width| {
                if offset == range.len() {
                    if displays_tile(ui, width, &self.snapshot.layout, self.loaded) {
                        self.page = Page::Displays;
                        self.refresh();
                    }
                    return;
                }
                if self.remote && display_tile {
                    ui.disable();
                }
                let index = range.start + offset;
                let presence = self
                    .snapshot
                    .devices
                    .get(index)
                    .copied()
                    .unwrap_or_default();
                let mouse = self.mouse.client.shared.get();
                let presence = if matches!(DEVICES[index].kind, Kind::Mouse)
                    && matches!(presence, Presence::Connected)
                    && mouse.is_none()
                {
                    Presence::Receiver
                } else if matches!(DEVICES[index].kind, Kind::Keyboard) {
                    self.keyboard.presence(presence)
                } else {
                    presence
                };
                let battery = if matches!(DEVICES[index].kind, Kind::Keyboard) {
                    self.keyboard.power()
                } else if matches!(DEVICES[index].kind, Kind::Mouse) {
                    mouse.map(|s| s.battery)
                } else if matches!(DEVICES[index].kind, Kind::Headset) {
                    self.headset.map(crate::battery::Power::Level)
                } else {
                    self.battery.map(crate::battery::Power::Level)
                };
                if device_card(
                    ui,
                    &DEVICES[index],
                    presence,
                    width,
                    battery,
                    self.headphones.preset(),
                    self.mic.status(),
                ) {
                    if matches!(DEVICES[index].kind, Kind::Keyboard) {
                        self.page = Page::Keyboard;
                        self.keyboard.refresh();
                    } else if matches!(DEVICES[index].kind, Kind::Deck) {
                        self.page = Page::Deck;
                    } else if matches!(DEVICES[index].kind, Kind::Mouse) {
                        self.page = Page::Mouse;
                        self.mouse.refresh();
                    } else if matches!(DEVICES[index].kind, Kind::Camera) {
                        self.page = Page::Camera;
                    } else if matches!(DEVICES[index].kind, Kind::Microphone) {
                        self.page = Page::Microphone;
                        let _ = self.mic.tx.send(microphone::Action::Refresh);
                    } else if matches!(DEVICES[index].kind, Kind::Headset) {
                        self.page = Page::Headset;
                        self.headphones.refresh(ui.ctx());
                    } else {
                        self.open_gamepad();
                    }
                }
            },
        );
    }

    fn presence(&self, connected: bool) -> Presence {
        if connected {
            Presence::Connected
        } else if self.loaded {
            Presence::Absent
        } else {
            Presence::Unknown
        }
    }
}

impl eframe::App for Dashboard {
    fn logic(&mut self, context: &Context, _frame: &mut eframe::Frame) {
        if self.presets.poll() {
            self.refresh();
        }
        let remote = crate::session::remote();
        if remote != self.remote {
            self.remote = remote;
            self.gamepad.set_remote(remote);
            self.mouse.pause();
            self.back_to_devices();
            self.refresh();
        }
        if !remote {
            self.camera.poll_port();
            self.gamepad.tick();
            self.mouse.poll();
        }
        let was_hidden = self.hidden;
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::MouseSync | Event::Gamepad | Event::Shortcut(_) if remote => continue,
                Event::MouseSync => self.mouse.sync_default(),
                Event::ShowDevices => {
                    self.back_to_devices();
                    self.show(context);
                }
                Event::Gamepad => {
                    self.show(context);
                    self.open_gamepad();
                }
                Event::Shortcut(cmd) => self.gamepad.shortcut(cmd),
                Event::Battery(sample) => self.battery = sample,
                Event::Headset(sample) => self.headset = sample,
                Event::Show => self.show(context),
                Event::TaskbarCreated => self.mic_tray.taskbar_recreated(),
                Event::Exit | Event::Restart => {
                    if matches!(event, Event::Restart) {
                        crate::recovery::request_restart();
                    }
                    self.quitting = true;
                    context.send_viewport_cmd(ViewportCommand::Close);
                }
                Event::Status { visible, wheel } => {
                    if self.minimize_on_start {
                        self.minimize_on_start = false;
                        if visible {
                            self.hidden = true;
                            context.send_viewport_cmd(ViewportCommand::Visible(false));
                        } else {
                            context.send_viewport_cmd(ViewportCommand::Minimized(true));
                        }
                    }
                    self.tray_visible = visible;
                    self.tray_wheel = wheel;
                    if !visible && self.hidden && !self.quitting {
                        self.show(context);
                    }
                }
            }
        }
        if !was_hidden
            && !self.quitting
            && self.icons.has(Item::Tray)
            && self.tray_visible
            && context.input(|input| input.viewport().close_requested())
        {
            self.hidden = true;
            context.send_viewport_cmd(ViewportCommand::CancelClose);
            context.send_viewport_cmd(ViewportCommand::Visible(false));
        }
        if (!was_hidden && self.hidden)
            || self.quitting
            || context.input(|i| i.viewport().close_requested())
        {
            self.stop_mic_monitor();
        }
        for snapshot in self.updates.try_iter() {
            for (slot, display) in snapshot.displays.iter().enumerate() {
                if !self.dragging[slot] || display.brightness.is_none() {
                    self.sliders[slot] = display.brightness;
                }
            }
            self.snapshot = snapshot;
            self.loaded = true;
        }
        if self.hidden
            || self.quitting
            || self.page != Page::Camera
            || context.input(|i| i.viewport().minimized.unwrap_or(false))
        {
            self.camera.close();
        }
        if !self.quitting && !remote {
            self.keyboard.poll(context);
        }
        if !self.hidden && !self.quitting {
            if !remote {
                self.headphones.poll(context, self.page == Page::Devices, self.headset.is_some());
            }
            if Instant::now() >= self.next_refresh {
                if self.page != Page::Displays {
                    let _ = self.monitor_tx.send(Command::Devices);
                    self.next_refresh = Instant::now() + DEVICE_INTERVAL;
                } else {
                    self.refresh();
                }
            }
            context
                .request_repaint_after(self.next_refresh.saturating_duration_since(Instant::now()));
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        if self.hidden {
            self.mouse.pause();
        }
        if (matches!(
            self.page,
            Page::Displays
                | Page::Computer(_)
                | Page::Headset
                | Page::Microphone
                | Page::Camera
                | Page::Keyboard
                | Page::Deck
        ) || (self.page == Page::Mouse && !self.mouse.recording())
            || (self.page == Page::Gamepad && !self.gamepad.recording()))
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.back_to_devices();
        }
        let scroll_id = match self.page {
            Page::Computer(section) => section.name(),
            Page::Deck => "deck-settings",
            Page::Keyboard => "keyboard-settings",
            Page::Camera => "camera-settings",
            Page::Mouse => "mouse-settings",
            Page::Devices => "device-dashboard",
            Page::Displays => "display-settings",
            Page::Headset => "headset-settings",
            Page::Microphone => "microphone-settings",
            Page::Gamepad => {
                if !self.hidden
                    && self.gamepad.show(
                        ui,
                        self.battery.map(|b| (b.percent, b.charging)),
                        self.snapshot
                            .devices
                            .iter()
                            .any(|p| matches!(p, Presence::XInput)),
                    )
                {
                    self.back_to_devices();
                }
                return;
            }
        };
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BACKGROUND))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(scroll_id)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        Frame::new()
                            .inner_margin(Margin::symmetric(28, 24))
                            .show(ui, |ui| match self.page {
                                Page::Devices => {
                                    self.header(ui);
                                    ui.add_space(22.0);
                                    let title = if self.remote { "Периферия · недоступна по RDP" } else { "Периферия" };
                                    self.device_section(ui, 0..7, title, true);
                                    ui.add_space(8.0);
                                    if let Some(section) = Self::computer_menu(ui) {
                                        self.page = Page::Computer(section);
                                    }
                                }
                                Page::Computer(section) => self.computer_page(ui, section),
                                Page::Displays => self.display_settings(ui),
                                Page::Camera => {
                                    if !self.hidden
                                        && !self.quitting
                                        && !ui.input(|i| i.viewport().minimized.unwrap_or(false))
                                    {
                                        if self.camera.show(ui) {
                                            self.back_to_devices();
                                        }
                                    } else {
                                        self.camera.close();
                                    }
                                }
                                Page::Deck => {
                                    if !self.hidden && self.deck.show(ui) {
                                        self.back_to_devices();
                                    }
                                }
                                Page::Keyboard => {
                                    if !self.hidden && self.keyboard.show(ui) {
                                        self.back_to_devices()
                                    }
                                }
                                Page::Mouse => {
                                    if !self.hidden && self.mouse.show(ui) {
                                        self.back_to_devices()
                                    }
                                }
                                Page::Microphone => {
                                    if !self.hidden
                                        && fifine::show(
                                            ui,
                                            &self.mic,
                                            &self.mic_tray,
                                            &mut self.meter_at,
                                        )
                                    {
                                        self.back_to_devices()
                                    }
                                }
                                Page::Headset => {
                                    if !self.hidden && self.headphones.show(ui, self.headset) {
                                        self.back_to_devices()
                                    }
                                }
                                Page::Gamepad => unreachable!(),
                            });
                    });
            });
    }
}

#[test]
fn computer_cards_open_correct_section() {
    for width in [530., 1050.] {
        for (i, section) in Computer::ALL.into_iter().enumerate() {
            let ctx = Context::default();
            let pos = if width < 780. {
                pos2(140., 75. + 105. * i as f32)
            } else {
                pos2(150. + 350. * i as f32, 75.)
            };
            let mut selected = None;
            for pressed in [None, Some(true), Some(false)] {
                let mut events = vec![egui::Event::PointerMoved(pos)];
                if let Some(pressed) = pressed {
                    events.push(egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    });
                }
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 480.))),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        selected = Dashboard::computer_menu(ui);
                    },
                );
                output.textures_delta.clear();
            }
            assert!(selected == Some(section), "{} at {width}", section.name());
        }
    }
}

fn display_count(n: usize, tv: bool) -> String {
    if n == 0 && tv {
        return "1 ТВ".into();
    }
    let noun = match (n % 10, n % 100) {
        (_, 11..=14) => "мониторов",
        (1, _) => "монитор",
        (2..=4, _) => "монитора",
        _ => "мониторов",
    };
    format!("{n} {noun}{}", if tv { " · ТВ" } else { "" })
}
#[test]
fn display_labels() {
    assert_eq!(display_count(3, true), "3 монитора · ТВ");
    assert_eq!(display_count(1, false), "1 монитор");
    assert_eq!(display_count(0, true), "1 ТВ");
}
fn displays_tile(ui: &mut Ui, width: f32, layout: &[Placement], loaded: bool) -> bool {
    let tv = layout.iter().any(|d| d.slot == Some(3));
    let count = layout.iter().filter(|d| d.slot != Some(3)).count();
    let detail = if loaded && (crate::session::remote() || crate::session::play()) {
        screen_summary(layout.len(), crate::session::remote(), crate::session::play())
    } else if loaded {
        display_count(count, tv)
    } else {
        "Определяем…".into()
    };
    navigation_tile(ui, width, "Экраны", Some(&detail), |painter, icon| {
        draw_monitor(painter, icon, Color32::from_rgb(176, 205, 225), false, None);
    })
}

fn navigation_tile(
    ui: &mut Ui,
    width: f32,
    name: &str,
    detail: Option<&str>,
    draw_icon: impl FnOnce(&Painter, Rect),
) -> bool {
    let height = if detail.is_some() { 132.0 } else { 94.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let active = response.hovered() || response.has_focus();
    let fill = if active {
        Color32::from_rgb(34, 47, 61)
    } else {
        SURFACE
    };
    let border = if active { SUN } else { OUTLINE };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    ui.painter()
        .rect(rect, 12, fill, Stroke::new(1.0, border), StrokeKind::Inside);
    let icon = Rect::from_min_size(rect.min + vec2(14.0, 14.0), Vec2::splat(29.0));
    ui.painter()
        .rect_filled(icon, 8, Color32::from_rgb(36, 51, 65));
    draw_icon(ui.painter(), icon);
    if let Some(detail) = detail {
        ui.painter().text(
            rect.min + vec2(14., 91.),
            Align2::LEFT_TOP,
            detail,
            FontId::proportional(12.),
            MUTED,
        );
    }
    ui.painter().text(
        rect.min + vec2(14.0, 57.0),
        Align2::LEFT_TOP,
        name,
        FontId::proportional(16.0),
        TEXT,
    );
    let arrow = pos2(
        rect.right() - 23.0,
        if detail.is_some() {
            rect.center().y
        } else {
            icon.center().y
        },
    );
    ui.painter().line(
        vec![
            arrow + vec2(-3.0, -5.0),
            arrow + vec2(2.0, 0.0),
            arrow + vec2(-3.0, 5.0),
        ],
        Stroke::new(1.5, if active { SUN } else { MUTED }),
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn screen_summary(count: usize, rdp: bool, play: bool) -> String {
    let noun = match (count % 100, count % 10) {
        (11..=14, _) => "экранов",
        (_, 1) => "экран",
        (_, 2..=4) => "экрана",
        _ => "экранов",
    };
    let suffix = if rdp { " · RDP" } else if play { " · Remote Play" } else { "" };
    format!("{count} {noun}{suffix}")
}

#[test]
fn session_screen_counts() {
    assert_eq!(screen_summary(4, false, false), "4 экрана");
    assert_eq!(screen_summary(1, false, true), "1 экран · Remote Play");
    assert_eq!(screen_summary(2, true, true), "2 экрана · RDP");
}

fn layout_preview(ui: &mut Ui, displays: &[Placement], loaded: bool) {
    panel().fill(Color32::from_rgb(19, 29, 40)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(if loaded {
                    format!("Расположение в Windows · {}", screen_summary(displays.len(), crate::session::remote(), crate::session::play()))
                } else { "Расположение в Windows".into() })
                    .size(15.0)
                    .strong()
                    .color(TEXT),
            );
            if displays.iter().any(|display| display.primary) {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new("Основной экран").size(12.0).color(SUN));
                    let (mark, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                    ui.painter().circle_filled(mark.center(), 3.0, SUN);
                });
            }
        });
        if displays.is_empty() {
            ui.label(
                RichText::new(if loaded {
                    "Нет активных дисплеев"
                } else {
                    "Определяем расположение…"
                })
                .color(MUTED),
            );
            return;
        }

        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 156.0), Sense::hover());
        let desktop = displays
            .iter()
            .map(display_rect)
            .reduce(Rect::union)
            .unwrap();
        let inner = area.shrink(11.0);
        let scale = (inner.width() / desktop.width()).min(inner.height() / desktop.height());
        for (index, display) in displays.iter().enumerate() {
            let source = display_rect(display);
            let center = inner.center() + (source.center() - desktop.center()) * scale;
            let rect = Rect::from_center_size(center, source.size() * scale);
            let fill = if display.primary {
                Color32::from_rgb(63, 48, 31)
            } else {
                SURFACE
            };
            ui.painter().rect(
                rect,
                4,
                fill,
                Stroke::new(1.0, if display.primary { SUN } else { MUTED }),
                StrokeKind::Inside,
            );

            let remote_name = format!("RDP {}", index + 1);
            let short = if crate::session::remote() {
                remote_name.as_str()
            } else {
                display.slot.map_or_else(
                    || display.source.trim_start_matches(r"\\.\"),
                    |slot| match slot {
                        1 => "2E Gaming",
                        3 => "Haier TV",
                        _ => DISPLAY_LABELS[slot],
                    },
                )
            };
            let name = display.slot.map_or(short, |slot| DISPLAY_NAMES[slot]);
            let label =
                ui.painter()
                    .layout_no_wrap(short.to_owned(), FontId::proportional(13.0), TEXT);
            if label.size().x + 8.0 <= rect.width() && label.size().y + 4.0 <= rect.height() {
                ui.painter()
                    .galley(rect.center() - label.size() / 2.0, label, TEXT);
            }
            ui.interact(
                rect,
                ui.scope_id().with(("desktop-display", index)),
                Sense::hover(),
            )
            .on_hover_text(format!("{name}\n{} × {}", source.width(), source.height()));
        }
    });
}

fn display_rect(display: &Placement) -> Rect {
    let [left, top, right, bottom] = display.bounds;
    Rect::from_min_max(
        pos2(left as f32, top as f32),
        pos2(right as f32, bottom as f32),
    )
}

fn device_columns(ui: &mut Ui, model: impl FnOnce(&mut Ui), controls: impl FnOnce(&mut Ui)) {
    ui.separator();
    ui.add_space(6.);
    if ui.available_width() >= 820. {
        ui.columns(2, |cols| {
            panel().show(&mut cols[0], model);
            controls(&mut cols[1]);
        });
    } else {
        panel().show(ui, model);
        ui.add_space(GUTTER);
        controls(ui);
    }
}
fn device_tab(ui: &mut Ui, name: &str, active: bool) -> bool {
    let response = ui.add(
        egui::Button::new(
            RichText::new(name)
                .size(14.)
                .color(if active { SUN } else { MUTED }),
        )
        .frame(false)
        .min_size(vec2(88., 31.)),
    );
    if active || response.hovered() {
        ui.painter().line_segment(
            [response.rect.left_bottom(), response.rect.right_bottom()],
            Stroke::new(2., if active { SUN } else { OUTLINE }),
        );
    }
    response.clicked()
}
fn panel() -> Frame {
    Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0, OUTLINE))
        .corner_radius(12)
        .inner_margin(Margin::same(13))
}

fn grid(ui: &mut Ui, count: usize, columns: usize, mut card: impl FnMut(&mut Ui, usize, f32)) {
    let width = (ui.available_width() - (columns - 1) as f32 * GUTTER) / columns as f32;
    for start in (0..count).step_by(columns) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = GUTTER;
            for index in start..(start + columns).min(count) {
                ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
                    card(ui, index, width);
                });
            }
        });
        ui.add_space(6.0);
    }
}

fn title(ui: &mut Ui, name: &str) {
    ui.label(RichText::new(name).size(21.0).strong().color(TEXT));
}

fn device_card(
    ui: &mut Ui,
    device: &Device,
    presence: Presence,
    width: f32,
    battery: Option<crate::battery::Power>,
    preset: Option<&str>,
    mic: microphone::Status,
) -> bool {
    let card = panel().show(ui, |ui| {
        ui.set_width(width - 28.0);
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(29.0), Sense::hover());
            ui.painter()
                .rect_filled(rect, 8, Color32::from_rgb(36, 51, 65));
            glyph(ui.painter(), rect.center(), device.kind);
            ui.add_space(2.0);
            ui.label(RichText::new(device.category).size(12.0).color(MUTED));
        });
        ui.add_space(4.0);
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 41.0),
            Layout::top_down(Align::Min),
            |ui| {
                ui.label(RichText::new(device.name).size(16.0).strong().color(TEXT));
            },
        );
        ui.horizontal(|ui| match (device.kind, presence) {
            (Kind::Gamepad, Presence::Receiver) => status_label(ui, "На док-станции", SUN),
            (Kind::Mouse, Presence::Receiver) => status_label(ui, "В режиме сна", SUN),
            (Kind::Keyboard, Presence::Receiver) => status_label(ui, "Виден приёмник", SUN),
            (Kind::Keyboard, Presence::Connected) if battery.is_none() => {
                status_label(ui, "Подключено · USB", READY)
            }
            (Kind::Keyboard, Presence::Connected) => {
                status_label(ui, "Подключено · 2,4 ГГц", READY)
            }
            _ => status(ui, presence),
        });
        if (matches!(device.kind, Kind::Gamepad)
            && matches!(presence, Presence::Connected | Presence::XInput))
            || (matches!(device.kind, Kind::Headset | Kind::Mouse | Kind::Keyboard)
                && battery.is_some())
        {
            let mut label = battery.map_or_else(
                || "Заряд —".to_owned(),
                |power| {
                    let crate::battery::Power::Level(b) = power else {
                        return "Заряжается".to_owned();
                    };
                    if matches!(device.kind, Kind::Gamepad) {
                        return gamepad::charge_label(b.percent, b.charging);
                    }
                    format!(
                        "Заряд {}%{}",
                        b.percent,
                        if b.charging && matches!(device.kind, Kind::Mouse) {
                            if b.percent == 100 {
                                " · На питании"
                            } else {
                                " · На зарядке"
                            }
                        } else if b.charging {
                            " · Заряжается"
                        } else {
                            ""
                        }
                    )
                },
            );
            match (device.kind, presence) {
                (Kind::Mouse, _) => label.push_str(" · 2,4 ГГц"),
                (Kind::Gamepad, Presence::Connected) => label.push_str(" · D-Input"),
                (Kind::Gamepad, Presence::XInput) => label.push_str(" · XInput"),
                (Kind::Headset, _) => {
                    label.push_str(" · EQ ");
                    label.push_str(preset.unwrap_or("—"));
                }
                _ => {}
            }
            if matches!(device.kind, Kind::Keyboard)
                && battery.is_some_and(crate::battery::Power::charging)
            {
                ui.horizontal(|ui| {
                    skyfall::bolt(ui, 14.);
                    ui.label(RichText::new(label).size(11.).color(SUN));
                });
            } else {
                ui.label(RichText::new(label).size(11.0).color(
                    if battery.is_some_and(crate::battery::Power::charging) {
                        READY
                    } else {
                        MUTED
                    },
                ));
            }
        } else if matches!(device.kind, Kind::Keyboard) {
            ui.label(
                RichText::new("Заряд и частота опроса")
                    .size(11.)
                    .color(MUTED),
            );
        } else if matches!(device.kind, Kind::Microphone) {
            let (text, color) = fifine::summary(mic);
            ui.label(RichText::new(text).size(11.).color(color));
        } else if !device.detail.is_empty() {
            ui.label(RichText::new(device.detail).size(11.0).color(MUTED));
        } else {
            ui.add_space(14.0);
        }
    });
    if !matches!(
        device.kind,
        Kind::Gamepad
            | Kind::Headset
            | Kind::Microphone
            | Kind::Mouse
            | Kind::Camera
            | Kind::Keyboard
            | Kind::Deck
    ) {
        return false;
    }
    let rect = card.response.rect;
    let response = ui
        .interact(rect, card.response.id.with(device.category), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            true,
            format!("Настройки · {}", device.name),
        )
    });
    let active = response.hovered() || response.has_focus();
    if active {
        ui.painter()
            .rect_stroke(rect, 12, Stroke::new(1., SUN), StrokeKind::Inside);
    }
    ui.painter().text(
        rect.right_center() - vec2(18., 0.),
        Align2::CENTER_CENTER,
        "›",
        FontId::proportional(23.),
        if active { SUN } else { MUTED },
    );
    response.clicked()
}

fn status(ui: &mut Ui, presence: Presence) {
    let (text, color) = match presence {
        Presence::Connected => ("Обнаружено", READY),
        Presence::XInput => ("Подключён", READY),
        Presence::Receiver => ("Виден приёмник", SUN),
        Presence::Absent => ("Нет подключения", MUTED),
        Presence::Unknown => ("Определение", MUTED),
    };
    status_label(ui, text, color);
}

fn status_label(ui: &mut Ui, text: &str, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(6.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 2.5, color);
    ui.label(RichText::new(text).size(11.0).color(color));
}

fn draw_monitor(
    painter: &Painter,
    rect: Rect,
    color: Color32,
    wide: bool,
    brightness: Option<u32>,
) {
    let size = if rect.height() < 30.0 {
        vec2(17.0, 12.0)
    } else if wide {
        vec2(108.0, 40.0)
    } else {
        vec2(78.0, 40.0)
    };
    let screen = Rect::from_center_size(rect.center() - vec2(0.0, 4.0), size);
    let level = brightness.unwrap_or(0) as f32 / 100.0;
    let fill = Color32::from_rgb((23.0 + 48.0 * level) as u8, (32.0 + 21.0 * level) as u8, 36);
    painter.rect(
        screen,
        4,
        fill,
        Stroke::new(1.4, color.gamma_multiply(0.8)),
        StrokeKind::Inside,
    );
    let base = screen.center_bottom() + vec2(0.0, 4.0);
    painter.line_segment([screen.center_bottom(), base], Stroke::new(1.2, color));
    painter.line_segment(
        [
            base - vec2(size.x * 0.15, 0.0),
            base + vec2(size.x * 0.15, 0.0),
        ],
        Stroke::new(1.2, color),
    );
    if brightness.is_some() {
        sun(painter, screen.center(), 5.0, color);
    }
}

fn sun(painter: &Painter, center: Pos2, radius: f32, color: Color32) {
    let stroke = Stroke::new(1.5, color);
    painter.circle_stroke(center, radius, stroke);
    for ray in 0..8 {
        let angle = ray as f32 * std::f32::consts::FRAC_PI_4;
        let direction = vec2(angle.cos(), angle.sin());
        painter.line_segment(
            [
                center + direction * (radius + 3.0),
                center + direction * (radius + 6.0),
            ],
            stroke,
        );
    }
}

fn glyph(painter: &Painter, center: Pos2, kind: Kind) {
    let p = |x, y| pos2(center.x + x, center.y + y);
    let ink = Stroke::new(1.25, Color32::from_rgb(176, 205, 225));
    let outline = |x, y, w, h, round| {
        painter.rect_stroke(
            Rect::from_min_size(p(x, y), vec2(w, h)),
            round,
            ink,
            StrokeKind::Inside,
        )
    };
    let line = |a, b| painter.line_segment([a, b], ink);
    match kind {
        Kind::Keyboard => {
            outline(-10.0, -6.0, 20.0, 12.0, 2.0);
            for x in [-6.0, -2.0, 2.0, 6.0] {
                painter.circle_filled(p(x, -2.0), 0.8, ink.color);
            }
            line(p(-5.0, 2.0), p(5.0, 2.0));
        }
        Kind::Mouse => {
            outline(-6.0, -10.0, 12.0, 20.0, 6.0);
            line(p(0.0, -9.0), p(0.0, -3.0));
        }
        Kind::Gamepad => {
            outline(-10.0, -6.0, 20.0, 12.0, 5.0);
            line(p(-7.0, 0.0), p(-1.0, 0.0));
            line(p(-4.0, -3.0), p(-4.0, 3.0));
            painter.circle_filled(p(4.0, 1.0), 1.1, ink.color);
            painter.circle_filled(p(7.0, -2.0), 1.1, ink.color);
        }
        Kind::Headset => {
            painter.line(
                vec![
                    p(-8.0, 4.0),
                    p(-8.0, -3.0),
                    p(-5.0, -7.0),
                    p(0.0, -9.0),
                    p(5.0, -7.0),
                    p(8.0, -3.0),
                    p(8.0, 4.0),
                ],
                ink,
            );
            outline(-9.0, 0.0, 5.0, 8.0, 2.0);
            outline(4.0, 0.0, 5.0, 8.0, 2.0);
        }
        Kind::Microphone => {
            outline(-3.5, -9.0, 7.0, 13.0, 4.0);
            painter.line(
                vec![
                    p(-6.0, -1.0),
                    p(-6.0, 3.0),
                    p(-3.0, 6.0),
                    p(3.0, 6.0),
                    p(6.0, 3.0),
                    p(6.0, -1.0),
                ],
                ink,
            );
            line(p(0.0, 6.0), p(0.0, 9.0));
        }
        Kind::Deck => {
            for x in [-7.0, 0.0, 7.0] {
                for y in [-5.0, 3.0] {
                    outline(x - 2.5, y - 2.5, 5.0, 5.0, 1.0);
                }
            }
        }
        Kind::Camera => {
            outline(-10.0, -6.0, 20.0, 12.0, 4.0);
            painter.circle_stroke(center, 3.0, ink);
            line(p(-4.0, 8.0), p(4.0, 8.0));
        }
        Kind::Board | Kind::Cpu => {
            outline(-7.0, -7.0, 14.0, 14.0, 2.0);
            outline(-3.0, -3.0, 6.0, 6.0, 1.0);
            for side in [-4.0, 0.0, 4.0] {
                line(p(side, -7.0), p(side, -10.0));
                line(p(side, 7.0), p(side, 10.0));
            }
        }
        Kind::Gpu | Kind::Ram | Kind::Disk => {
            outline(-9.0, -6.0, 18.0, 12.0, 2.0);
            for x in [-5.0, 0.0, 5.0] {
                line(p(x, 0.0), p(x, 3.0));
            }
        }
    }
}

fn configure_theme(context: &Context) {
    let mut fonts = FontDefinitions::default();
    if let Some(windows) = std::env::var_os("SystemRoot") {
        let font = PathBuf::from(windows).join("Fonts").join("segoeui.ttf");
        if let Ok(data) = std::fs::read(font) {
            fonts
                .font_data
                .insert("Segoe UI".into(), FontData::from_owned(data).into());
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "Segoe UI".into());
            context.set_fonts(fonts);
        }
    }
    let mut style = (*context.global_style()).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.panel_fill = BACKGROUND;
    style.visuals.selection.bg_fill = Color32::from_rgb(39, 76, 100);
    style.visuals.selection.stroke = Stroke::new(1.5, TEXT);
    style.visuals.widgets.inactive.bg_fill = Color32::from_rgb(39, 53, 67);
    style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(55, 68, 81);
    style.visuals.widgets.active.bg_fill = Color32::from_rgb(48, 86, 109);
    style.visuals.widgets.active.fg_stroke = Stroke::new(1.5, TEXT);
    style.spacing.item_spacing = vec2(7.0, 5.0);
    context.set_global_style(style);
}

fn preference_path() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("my-devices")
            .join("tray-enabled"),
    )
}

fn save_preference(icons: Icons) -> std::io::Result<()> {
    let path =
        preference_path().ok_or_else(|| std::io::Error::other("LOCALAPPDATA not available"))?;
    std::fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, icons.encode())?;
    std::fs::rename(tmp, path)
}

fn disclosure(
    ui: &mut Ui,
    key: &str,
    label: &str,
    note: &str,
    action: &str,
    icon: impl FnOnce(&Painter, Pos2),
) -> bool {
    let id = ui.make_persistent_id(key);
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    let accent = if response.hovered() || open {
        SUN
    } else {
        MUTED
    };
    let p = ui.painter();
    icon(p, r.left_center() + vec2(14., 0.));
    p.text(
        r.min + vec2(36., 0.),
        Align2::LEFT_TOP,
        label,
        FontId::proportional(14.),
        TEXT,
    );
    p.text(
        r.min + vec2(36., 21.),
        Align2::LEFT_TOP,
        note,
        FontId::proportional(12.),
        MUTED,
    );
    let arrow = r.right_center() - vec2(12., 0.);
    p.text(
        arrow - vec2(16., 0.),
        Align2::RIGHT_CENTER,
        if open {
            "Свернуть"
        } else {
            action
        },
        FontId::proportional(13.),
        accent,
    );
    let dy = if open { -2.5 } else { 2.5 };
    for x in [-5., 5.] {
        p.line_segment(
            [arrow + vec2(x, -dy), arrow + vec2(0., dy)],
            Stroke::new(1.5, accent),
        );
    }
    open
}

fn icon_menu(ui: &mut Ui, icons: &mut Icons) {
    let count = icons.panel_count();
    let note = if count == 0 {
        "Все значки на плашке скрыты".into()
    } else {
        format!("Выбрано значков на плашке · {count} из 9")
    };
    let open = disclosure(ui, "taskbar-icons", "Панель задач · Устройства и яркость", &note, "Настроить",
        |p, c| sun(p, c, 5., SUN));
    if !open {
        return;
    }
    ui.separator();
    let items = [
        (
            Item::Msi,
            "MSI",
            "FORCE GC30 V2. Значок виден в течение минуты после ввода.",
        ),
        (
            Item::Gamepad,
            "8BitDo",
            "Заряд 8BitDo. На доке остаётся значок без процентов.",
        ),
        (
            Item::Mouse,
            "Мышь",
            "Заряд Pulsar. Клик применяет выбранную ступень DPI.",
        ),
        (
            Item::Keyboard,
            "Клавиатура",
            "Заряд Skyfall. Молния показывает вероятную зарядку. Во время зарядки процент недоступен.",
        ),
        (
            Item::Headset,
            "HATOR",
            "Заряд HATOR. Точка отмечает основной выход Windows. Колесо меняет громкость, клик переключает звук.",
        ),
        (
            Item::Redmi,
            "Redmi Buds",
            "Заряд L и R. Колесо меняет громкость Redmi, клик переключает звук. Точка отмечает основной выход Windows.",
        ),
        (
            Item::Mic,
            "Микрофон",
            "Колесо меняет уровень Fifine, клик переключает звук.",
        ),
        (
            Item::Camera,
            "Камера",
            "Появляется, когда приложение использует Virtual Kiyo. Клик переключает заставку.",
        ),
        (
            Item::Brightness,
            "Яркость",
            "Колесо меняет яркость мониторов, клик переключает 0% и 100%.",
        ),
    ];
    let columns = if ui.available_width() >= 1050. {
        9
    } else {
        3
    };
    for row in items.chunks(columns) {
        ui.columns(columns, |cols| {
            for (col, &(item, label, tip)) in cols.iter_mut().zip(row) {
                let mut checked = icons.has(item);
                if col
                    .checkbox(&mut checked, label)
                    .on_hover_text(tip)
                    .changed()
                {
                    icons.toggle(item);
                }
            }
        });
    }
    ui.separator();
    let mut dividers = icons.dividers();
    if ui.checkbox(&mut dividers, "Разделители между значками").changed() {
        icons.toggle_dividers();
    }
    let mut tray = icons.has(Item::Tray);
    if ui.checkbox(&mut tray, "Значок приложения в трее").changed() {
        icons.toggle(Item::Tray);
    }
    ui.label(
        RichText::new(if tray {
            "При закрытии окна приложение свернётся в трей."
        } else {
            "Без значка в трее закрытие окна завершит приложение."
        })
        .size(12.)
        .color(MUTED),
    );
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn icon_menu_expands_and_changes_one_icon_at_a_time() {
        for width in [440., 1040.] {
            let ctx = Context::default();
            configure_theme(&ctx);
            let mut icons = Icons::default();
            let mut height = 0.;
            let mut click = |pos: Pos2| {
                for pressed in [None, Some(true), Some(false)] {
                    let mut input = egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 280.))),
                        ..Default::default()
                    };
                    input.events.push(egui::Event::PointerMoved(pos));
                    if let Some(pressed) = pressed {
                        input.events.push(egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        });
                    }
                    let mut output = ctx.run_ui(input, |ui| {
                        icon_menu(ui, &mut icons);
                        assert!(ui.min_rect().width() <= width + 1.);
                        height = ui.min_rect().height();
                    });
                    output.textures_delta.clear();
                }
                (height, icons)
            };
            let head = pos2(width - 16., 20.);
            let (expanded, initial) = click(head);
            assert!(expanded > 90.);
            assert_eq!(initial, Icons::default());
            let (_, selected) = click(pos2(9., 60.));
            let mut expected = Icons::default();
            expected.toggle(Item::Msi);
            assert_eq!(selected, expected);
            let (collapsed, selected) = click(head);
            assert!(collapsed < 50.);
            assert_eq!(selected, expected);
        }
    }

    #[test]
    fn interactive_device_cards_open_settings() {
        for (index, expected) in [
            (1, true),
            (2, true),
            (3, true),
            (4, true),
            (0, true),
            (7, false),
        ] {
            let ctx = Context::default();
            let mut clicked = false;
            for pressed in [None, Some(true), Some(false)] {
                let pos = pos2(86., 64.);
                let mut input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360., 220.))),
                    ..Default::default()
                };
                input.events.push(egui::Event::PointerMoved(pos));
                if let Some(pressed) = pressed {
                    input.events.push(egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
                let mut output = ctx.run_ui(input, |ui| {
                    clicked |= device_card(
                        ui,
                        &DEVICES[index],
                        Presence::Absent,
                        260.,
                        None,
                        None,
                        microphone::Status::Missing,
                    );
                });
                output.textures_delta.clear();
            }
            assert_eq!(clicked, expected);
        }
    }
}
