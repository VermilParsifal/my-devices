use crate::actions;
use crate::config::{self, Action, Config};
use crate::hid::{
    self, HidDeviceInfo, HidRumbleDevice, InputSource, RawInputReader, RawState, ReadFallbackGuard,
};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use vigem_rust::{Client, X360Button, X360Report};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BridgePhase {
    VigemMissing,
    WaitingController,
    Connected,
    Paused,
    MouseMode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusSnapshot {
    pub phase: BridgePhase,
    pub battery_pct: Option<u8>,
    pub charging: bool,
    #[serde(default)]
    pub input_source: Option<String>,
    pub last_error: Option<String>,
    pub last_note: Option<String>,
}

impl Default for StatusSnapshot {
    fn default() -> Self {
        Self {
            phase: BridgePhase::WaitingController,
            battery_pct: None,
            charging: false,
            input_source: None,
            last_error: None,
            last_note: None,
        }
    }
}

pub struct SharedState {
    pub(crate) picker: std::sync::atomic::AtomicUsize,
    pub config: Mutex<Config>,
    pub status: Mutex<StatusSnapshot>,
    pub live_raw: Mutex<Option<RawState>>,
    pub live_hz: Mutex<f32>,
    pub paused: AtomicBool,
    pub autostart: AtomicBool,
    pub quit: AtomicBool,
    pub(crate) test_rumble: Mutex<Option<crate::motors::Pulse>>,
}

impl SharedState {
    pub fn new(config: Config) -> Arc<Self> {
        let autostart = config::is_autostart_enabled();
        Arc::new(Self {
            picker: Default::default(),
            config: Mutex::new(config),
            status: Mutex::new(StatusSnapshot::default()),
            live_raw: Mutex::new(None),
            live_hz: Mutex::new(0.0),
            paused: AtomicBool::new(false),
            autostart: AtomicBool::new(autostart),
            quit: AtomicBool::new(false),
            test_rumble: Mutex::new(None),
        })
    }

    pub fn request_exit(&self) {
        self.quit.store(true, Ordering::Relaxed);
    }

    pub fn update_status(&self, f: impl FnOnce(&mut StatusSnapshot)) {
        let mut s = self.status.lock().unwrap();
        f(&mut s);
    }

    pub fn snapshot(&self) -> StatusSnapshot {
        self.status.lock().unwrap().clone()
    }

    pub fn live_telemetry(&self) -> (Option<RawState>, f32) {
        let raw = *self.live_raw.lock().unwrap();
        let hz = *self.live_hz.lock().unwrap();
        (raw, hz)
    }

    pub fn config_clone(&self) -> Config {
        self.config.lock().unwrap().clone()
    }

    pub fn set_config(&self, cfg: Config) {
        *self.config.lock().unwrap() = cfg;
    }
}

struct ActionJob {
    action: Action,
    cfg: Config,
}

pub fn spawn_bridge(shared: Arc<SharedState>) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("u2bridge-loop".to_string())
        .spawn(move || {
            let (action_tx, action_rx) = mpsc::channel::<ActionJob>();
            let shared_worker = Arc::clone(&shared);
            let discord = crate::discord::worker(shared.clone());
            // Slow overlay responses must not hold up input or the other actions.
            let (nv_tx, nv_rx) = mpsc::sync_channel(1);
            let overlay = shared.clone();
            thread::Builder::new()
                .name("nvidia-actions".into())
                .spawn(move || {
                    while let Ok(command) = nv_rx.recv() {
                        if overlay.quit.load(Ordering::Relaxed) {
                            break;
                        }
                        let note = crate::nvidia::execute(command)
                            .unwrap_or_else(|e| format!("NVIDIA · {e}"));
                        overlay.update_status(|s| s.last_note = Some(note));
                    }
                })
                .expect("NVIDIA worker");
            thread::Builder::new()
                .name("u2bridge-actions".to_string())
                .spawn(move || {
                    while let Ok(job) = action_rx.recv() {
                        if let Action::Discord { command } = job.action {
                            if discord.try_send((command, job.cfg.overlay_hotkey)).is_err() {
                                shared_worker.update_status(|s| {
                                    s.last_note = Some("Discord занят, повтори нажатие".into())
                                });
                            }
                        } else if let Action::NvidiaDirect { command } = job.action {
                            if nv_tx.try_send(command).is_err() {
                                shared_worker.update_status(|s| {
                                    s.last_note = Some("NVIDIA занята, действие пропущено".into())
                                });
                            }
                        } else if let Some(note) =
                            actions::execute_non_toggle(&job.action, &job.cfg)
                        {
                            shared_worker.update_status(|s| s.last_note = Some(note));
                        }
                    }
                })
                .expect("spawn action worker");

            let raw_reader = hid::spawn_raw_input_reader();
            let mut logged_vigem_err = false;
            let mut last_silent_log: Option<Instant> = None;

            while !shared.quit.load(Ordering::Relaxed) {
                if shared.paused.load(Ordering::Relaxed) {
                    shared.update_status(|s| {
                        s.phase = BridgePhase::Paused;
                        s.last_error = None;
                        s.battery_pct = None;
                        s.charging = false;
                        s.input_source = None;
                    });
                    thread::sleep(Duration::from_millis(150));
                    continue;
                }

                // 1. Ensure physical D-Input controller (2DC8:6012) is connected
                let Some(info) = hid::find_ultimate2_dinput() else {
                    last_silent_log = None;
                    shared.update_status(|s| {
                        s.phase = BridgePhase::WaitingController;
                        s.battery_pct = None;
                        s.charging = false;
                        s.input_source = None;
                        s.last_error = None;
                    });
                    thread::sleep(Duration::from_millis(400));
                    continue;
                };

                // 2. Wait for actual packet flow before plugging virtual Xbox 360
                //    (Raw Input first -> re-register -> ReadFile fallback).
                let Some((first_state, first_source, fallback)) =
                    wait_for_first_packet(&shared, &raw_reader, &info, &mut last_silent_log)
                else {
                    shared.update_status(|s| {
                        s.phase = BridgePhase::WaitingController;
                        s.battery_pct = None;
                        s.charging = false;
                        s.input_source = None;
                        s.last_note = Some(
                            "2DC8:6012 найден, но нет данных (проверь питание/переподключи)"
                                .to_string(),
                        );
                    });
                    thread::sleep(Duration::from_millis(1200));
                    continue;
                };
                last_silent_log = None;

                // 3. Connect to ViGEmBus driver
                let client = match Client::connect() {
                    Ok(c) => {
                        logged_vigem_err = false;
                        c
                    }
                    Err(e) => {
                        if let Some(fb) = fallback {
                            fb.stop();
                        }
                        if !logged_vigem_err {
                            crate::log_line(&format!("ViGEmBus connect error: {e:?}"));
                            logged_vigem_err = true;
                        }
                        shared.update_status(|s| {
                            s.phase = BridgePhase::VigemMissing;
                            s.last_error = Some("ViGEmBus driver not found".to_string());
                        });
                        thread::sleep(Duration::from_millis(1500));
                        continue;
                    }
                };

                // 4. Open physical HID device (output-only for rumble)
                let mut dev = match HidRumbleDevice::open(&info) {
                    Ok(d) => d,
                    Err(e) => {
                        if let Some(fb) = fallback {
                            fb.stop();
                        }
                        crate::log_line(&format!("HID rumble open error: {e}"));
                        shared.update_status(|s| {
                            s.phase = BridgePhase::WaitingController;
                            s.last_error = Some(e);
                        });
                        thread::sleep(Duration::from_millis(500));
                        continue;
                    }
                };

                // 5. Plug virtual Xbox 360 target
                let pad = match client
                    .new_x360_target()
                    .plug()
                    .and_then(|t| t.wait_for_ready())
                {
                    Ok(p) => p,
                    Err(e) => {
                        if let Some(fb) = fallback {
                            fb.stop();
                        }
                        crate::log_line(&format!("ViGEm X360 plug error: {e:?}"));
                        shared.update_status(|s| {
                            s.phase = BridgePhase::VigemMissing;
                            s.last_error = Some(format!("ViGEm plug error: {e:?}"));
                        });
                        thread::sleep(Duration::from_millis(1000));
                        continue;
                    }
                };

                // 6. Subscribe to rumble notifications on a side channel
                let (rumble_tx, rumble_rx) = mpsc::channel::<(u8, u8)>();
                if let Ok(notifications) = pad.register_notification() {
                    thread::Builder::new()
                        .name("u2bridge-rumble".to_string())
                        .spawn(move || {
                            while let Ok(n) = notifications.recv() {
                                if rumble_tx.send((n.large_motor, n.small_motor)).is_err() {
                                    break;
                                }
                            }
                        })
                        .ok();
                }

                crate::log_line(&format!(
                    "Connected 2DC8:6012 (in={}B out={}B writable={} source={})",
                    info.in_len,
                    info.out_len,
                    dev.can_write,
                    first_source.as_str()
                ));
                shared.update_status(|s| {
                    s.phase = BridgePhase::Connected;
                    s.input_source = Some(first_source.as_str().to_string());
                    s.last_error = None;
                });

                run_session(
                    &shared,
                    &raw_reader,
                    &info,
                    &mut dev,
                    &pad,
                    &rumble_rx,
                    &action_tx,
                    first_state,
                    first_source,
                    fallback,
                );

                // Cleanly stop rumble; `pad` drops and unplugs the virtual Xbox 360 automatically
                *shared.live_raw.lock().unwrap() = None;
                *shared.live_hz.lock().unwrap() = 0.0;
                *shared.test_rumble.lock().unwrap() = None;
                dev.send_rumble(0, 0);
                let _ = pad.update(&X360Report::default());
                shared.update_status(|s| {
                    s.input_source = None;
                    s.battery_pct = None;
                    s.charging = false;
                });
                crate::log_line("Controller session ended (virtual Xbox 360 unplugged)");
            }
        })
        .expect("spawn bridge thread")
}

fn wait_for_packet_window(
    shared: &Arc<SharedState>,
    raw_reader: &Arc<RawInputReader>,
    max_wait: Duration,
) -> Option<(RawState, InputSource)> {
    let deadline = Instant::now() + max_wait;
    while Instant::now() < deadline {
        if shared.quit.load(Ordering::Relaxed) || shared.paused.load(Ordering::Relaxed) {
            return None;
        }
        let rem = deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(50));
        if let Some(pkt) = raw_reader.queue.pop_timeout(rem) {
            return Some(pkt);
        }
    }
    None
}

fn wait_for_first_packet(
    shared: &Arc<SharedState>,
    raw_reader: &Arc<RawInputReader>,
    info: &HidDeviceInfo,
    last_silent_log: &mut Option<Instant>,
) -> Option<(RawState, InputSource, Option<ReadFallbackGuard>)> {
    raw_reader.queue.clear();

    // Fast path: Raw Input normally arrives within 1-5 ms
    if let Some((st, src)) = wait_for_packet_window(shared, raw_reader, Duration::from_millis(450))
    {
        return Some((st, src, None));
    }
    if shared.quit.load(Ordering::Relaxed) || shared.paused.load(Ordering::Relaxed) {
        return None;
    }

    let should_log = last_silent_log.is_none_or(|t| t.elapsed() >= Duration::from_secs(15));
    if should_log {
        crate::log_line(&format!(
            "No RawInput packet in 450ms ({}); {}",
            raw_reader.stats_summary(),
            hid::describe_raw_input_devices()
        ));
    }

    // Retry: force Raw Input re-registration (clears device cache & re-subscribes)
    raw_reader.re_register();
    if let Some((st, src)) = wait_for_packet_window(shared, raw_reader, Duration::from_millis(650))
    {
        return Some((st, src, None));
    }
    if shared.quit.load(Ordering::Relaxed) || shared.paused.load(Ordering::Relaxed) {
        return None;
    }

    // Fallback: overlapped ReadFile (handles post-reboot / HidHide RawInput quirks)
    let fb = hid::spawn_read_fallback(info.clone(), Arc::clone(raw_reader));
    if let Some((st, src)) = wait_for_packet_window(shared, raw_reader, Duration::from_millis(1200))
    {
        if src == InputSource::RawInput {
            fb.stop();
            return Some((st, src, None));
        }
        return Some((st, src, Some(fb)));
    }

    fb.stop();
    if should_log {
        *last_silent_log = Some(Instant::now());
        crate::log_line("2DC8:6012 present but silent on both RawInput and ReadFile; waiting...");
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn run_session(
    shared: &Arc<SharedState>,
    raw_reader: &Arc<RawInputReader>,
    info: &HidDeviceInfo,
    dev: &mut HidRumbleDevice,
    pad: &vigem_rust::TargetHandle<vigem_rust::Xbox360, vigem_rust::Ready>,
    rumble_rx: &mpsc::Receiver<(u8, u8)>,
    action_tx: &mpsc::Sender<ActionJob>,
    first_state: RawState,
    first_source: InputSource,
    mut fallback: Option<ReadFallbackGuard>,
) {
    let mut prev_l4 = false;
    let mut prev_r4 = false;
    let mut prev_pl = false;
    let mut prev_pr = false;
    let mut prev_guide = false;
    let mut guide_down_at: Option<Instant> = None;
    let mut prev_bat: Option<(u8, bool)> = None;

    let mut game_rumble = (0u8, 0u8);
    let mut sent_rumble = (0u8, 0u8);
    let mut haptic_until: Option<Instant> = None;

    let mut mouse_mode = false;
    let mut choosing = false;
    let mut wait_release = false;
    let mut active_overlay_hotkey: Option<String> = None;
    let mut prev_mouse_a = false;
    let mut prev_mouse_b = false;
    let mut mx_acc = 0.0f32;
    let mut my_acc = 0.0f32;
    let mut scroll_acc = 0.0f32;
    let mut last_tick = Instant::now();
    let mut neutral_sent_for_mouse = false;
    let mut last_cfg_poll = Instant::now();
    let mut cfg = shared.config_clone();
    let mut hz_t0 = Instant::now();
    let mut hz_count: u32 = 0;
    let mut last_packet_at = Instant::now();
    let mut last_presence_check = Instant::now();
    let mut pending_first = Some((first_state, first_source));
    let mut active_source = first_source;
    let mut reregistered_this_stall = false;
    let mut reregister_at = Instant::now();

    while !shared.quit.load(Ordering::Relaxed) && !shared.paused.load(Ordering::Relaxed) {
        if last_cfg_poll.elapsed() >= Duration::from_millis(200) {
            cfg = shared.config_clone();
            last_cfg_poll = Instant::now();
        }

        // Drain incoming game rumble notifications, keeping the latest state
        while let Ok(r) = rumble_rx.try_recv() {
            game_rumble = r;
        }

        let pkt_opt = pending_first
            .take()
            .or_else(|| raw_reader.queue.pop_timeout(Duration::from_millis(12)));

        let now = Instant::now();
        let dt = (now - last_tick).as_secs_f32().clamp(0.0, 0.05);
        last_tick = now;

        // Apply haptic tick or game rumble (deduplicated)
        let test = shared
            .test_rumble
            .lock()
            .unwrap()
            .and_then(|pulse| pulse.output(now));
        let desired_rumble = if let Some(levels) = test {
            levels
        } else if let Some(until) = haptic_until {
            if now < until {
                (90, 60)
            } else {
                haptic_until = None;
                if cfg.enable_rumble {
                    game_rumble
                } else {
                    (0, 0)
                }
            }
        } else if cfg.enable_rumble {
            game_rumble
        } else {
            (0, 0)
        };
        if desired_rumble != sent_rumble {
            if dev.send_rumble(desired_rumble.0, desired_rumble.1) {
                sent_rumble = desired_rumble;
            }
        }

        let Some((state, source)) = pkt_opt else {
            let silent = now.duration_since(last_packet_at);
            if silent >= Duration::from_millis(600)
                && last_presence_check.elapsed() >= Duration::from_millis(400)
            {
                last_presence_check = now;
                if hid::find_ultimate2_dinput().is_none() {
                    crate::log_line("2DC8:6012 disappeared (sleep/disconnect)");
                    break;
                }
                *shared.live_hz.lock().unwrap() = 0.0;
            }
            if silent >= Duration::from_millis(1200) && fallback.is_none() {
                if !reregistered_this_stall {
                    reregistered_this_stall = true;
                    reregister_at = now;
                    crate::log_line(&format!(
                        "Input stall (1.2s, src={}); re-registering RawInput ({})",
                        active_source.as_str(),
                        raw_reader.stats_summary()
                    ));
                    raw_reader.re_register();
                } else if now.duration_since(reregister_at) >= Duration::from_millis(1200) {
                    crate::log_line(
                        "RawInput still silent after re-register; activating ReadFile fallback",
                    );
                    fallback = Some(hid::spawn_read_fallback(
                        info.clone(),
                        Arc::clone(raw_reader),
                    ));
                }
            }
            continue;
        };
        last_packet_at = now;
        reregistered_this_stall = false;

        if source == InputSource::RawInput && fallback.is_some() {
            if let Some(fb) = fallback.take() {
                fb.stop();
            }
            crate::log_line("Switched input back to RawInput");
        }
        if source != active_source {
            active_source = source;
            shared.update_status(|s| s.input_source = Some(source.as_str().to_string()));
        }

        // Keep live telemetry fresh for the settings GUI (cheap mutex write)
        hz_count += 1;
        *shared.live_raw.lock().unwrap() = Some(state);
        let hz_dt = hz_t0.elapsed().as_secs_f32();
        if hz_dt >= 0.4 {
            *shared.live_hz.lock().unwrap() = hz_count as f32 / hz_dt;
            hz_count = 0;
            hz_t0 = now;
        }

        // Update battery status in tray only on change
        if let Some(pct) = state.battery_pct {
            let cur_bat = (pct, state.charging);
            if prev_bat != Some(cur_bat) {
                prev_bat = Some(cur_bat);
                shared.update_status(|s| {
                    s.battery_pct = Some(pct);
                    s.charging = state.charging;
                });
            }
        }

        let picker = shared.picker.load(Ordering::Acquire);
        if choosing
            && (picker == 0
                || unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }
                    as usize
                    != picker)
        {
            shared.picker.store(0, Ordering::Release);
            if prev_mouse_a {
                actions::mouse_left(false);
                prev_mouse_a = false;
            }
            choosing = false;
            mouse_mode = false;
            wait_release = true;
            shared.update_status(|s| s.phase = BridgePhase::Connected);
        } else if !mouse_mode
            && picker != 0
            && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }
                as usize
                == picker
        {
            choosing = true;
            mouse_mode = true;
            neutral_sent_for_mouse = false;
            prev_mouse_b = true;
            wait_release = true;
            shared.update_status(|s| s.phase = BridgePhase::MouseMode);
        }
        if wait_release {
            if state.a || state.b {
                if !neutral_sent_for_mouse {
                    let _ = pad.update(&X360Report::default());
                    neutral_sent_for_mouse = true;
                }
                continue;
            }
            wait_release = false;
        }

        // Detect rising edges of L4 / R4 / PL / PR
        let edges = [
            (state.l4 && !prev_l4, &cfg.bindings.l4),
            (state.r4 && !prev_r4, &cfg.bindings.r4),
            (state.pl && !prev_pl, &cfg.bindings.pl),
            (state.pr && !prev_pr, &cfg.bindings.pr),
        ];
        prev_l4 = state.l4;
        prev_r4 = state.r4;
        prev_pl = state.pl;
        prev_pr = state.pr;

        for (pressed, action) in edges {
            if !pressed || choosing {
                continue;
            }
            if cfg.haptic_feedback && !matches!(action, Action::None) {
                haptic_until = Some(now + Duration::from_millis(45));
            }
            match action {
                Action::DiscordOverlayMouse { hotkey } => {
                    let hk = hotkey.as_deref().unwrap_or(&cfg.overlay_hotkey).to_string();
                    if mouse_mode {
                        exit_mouse_mode(
                            &mut mouse_mode,
                            &mut prev_mouse_a,
                            active_overlay_hotkey.as_deref().unwrap_or(&hk),
                            action_tx,
                            &cfg,
                            shared,
                        );
                        active_overlay_hotkey = None;
                    } else {
                        mouse_mode = true;
                        neutral_sent_for_mouse = false;
                        active_overlay_hotkey = Some(hk.clone());
                        mx_acc = 0.0;
                        my_acc = 0.0;
                        scroll_acc = 0.0;
                        prev_mouse_a = false;
                        prev_mouse_b = true; // ignore if held
                        let _ = action_tx.send(ActionJob {
                            action: Action::Hotkey { keys: hk },
                            cfg: cfg.clone(),
                        });
                        shared.update_status(|s| s.phase = BridgePhase::MouseMode);
                    }
                }
                Action::None | Action::Xbox { .. } => {}
                other => {
                    let _ = action_tx.send(ActionJob {
                        action: other.clone(),
                        cfg: cfg.clone(),
                    });
                }
            }
        }

        if mouse_mode {
            if !neutral_sent_for_mouse {
                let _ = pad.update(&X360Report::default());
                neutral_sent_for_mouse = true;
            }
            // Right stick -> mouse cursor
            let rx = stick_to_unit(state.rx, cfg.deadzone_percent);
            let ry = stick_to_unit(state.ry, cfg.deadzone_percent);
            mx_acc += rx * cfg.overlay_mouse_speed * dt;
            my_acc += ry * cfg.overlay_mouse_speed * dt;
            let dx = mx_acc.trunc() as i32;
            let dy = my_acc.trunc() as i32;
            mx_acc -= dx as f32;
            my_acc -= dy as f32;
            actions::mouse_move(dx, dy);

            // Left stick Y -> scroll wheel (up = positive delta)
            let ly = -stick_to_unit(state.ly, cfg.deadzone_percent);
            scroll_acc += ly * cfg.overlay_scroll_speed * 120.0 * dt;
            let wheel = scroll_acc.trunc() as i32;
            scroll_acc -= wheel as f32;
            actions::mouse_wheel(wheel);

            // A -> left click
            if choosing && state.a && !prev_mouse_a {
                use windows_sys::Win32::UI::WindowsAndMessaging::*;
                unsafe {
                    let mut pt = std::mem::zeroed();
                    if GetCursorPos(&mut pt) == 0
                        || GetAncestor(WindowFromPoint(pt), GA_ROOT) as usize != picker
                    {
                        continue;
                    }
                }
            }
            if state.a != prev_mouse_a {
                prev_mouse_a = state.a;
                actions::mouse_left(state.a);
            }

            // B -> close overlay & return to game
            if state.b && !prev_mouse_b {
                if choosing {
                    shared.picker.store(0, Ordering::Release);
                    let _ = actions::send_hotkey("Esc");
                    continue;
                }
                let hk = active_overlay_hotkey
                    .take()
                    .unwrap_or_else(|| cfg.overlay_hotkey.clone());
                exit_mouse_mode(
                    &mut mouse_mode,
                    &mut prev_mouse_a,
                    &hk,
                    action_tx,
                    &cfg,
                    shared,
                );
            } else {
                prev_mouse_b = state.b;
            }
            continue;
        }

        // Optional Game Bar toggle: short-press Home (< 450 ms) sends Win+G (reliable open/close on Win11)
        if cfg.home_toggles_game_bar {
            if state.guide && !prev_guide {
                guide_down_at = Some(now);
            } else if !state.guide && prev_guide {
                if let Some(t_down) = guide_down_at.take() {
                    if !mouse_mode && now.duration_since(t_down) < Duration::from_millis(450) {
                        let _ = action_tx.send(ActionJob {
                            action: Action::Hotkey {
                                keys: "Win+G".to_string(),
                            },
                            cfg: cfg.clone(),
                        });
                    }
                }
            }
        } else {
            guide_down_at = None;
        }
        prev_guide = state.guide;

        let report = to_x360_report(&state, &cfg);
        if let Err(e) = pad.update(&report) {
            crate::log_line(&format!("ViGEm update error: {e:?}"));
            break;
        }
    }

    shared.picker.store(0, Ordering::Release);
    if let Some(fb) = fallback {
        fb.stop();
    }
    if prev_mouse_a {
        actions::mouse_left(false);
    }
}

fn exit_mouse_mode(
    mouse_mode: &mut bool,
    prev_mouse_a: &mut bool,
    hotkey: &str,
    action_tx: &mpsc::Sender<ActionJob>,
    cfg: &Config,
    shared: &Arc<SharedState>,
) {
    if *prev_mouse_a {
        actions::mouse_left(false);
        *prev_mouse_a = false;
    }
    *mouse_mode = false;
    let _ = action_tx.send(ActionJob {
        action: Action::Hotkey {
            keys: hotkey.to_string(),
        },
        cfg: cfg.clone(),
    });
    shared.update_status(|s| s.phase = BridgePhase::Connected);
}

fn stick_to_unit(raw: u8, deadzone_pct: u8) -> f32 {
    let centered = (raw as f32 - 127.0) / 128.0;
    let dz = (deadzone_pct as f32) / 100.0;
    let abs = centered.abs();
    if abs <= dz {
        0.0
    } else {
        centered.signum() * ((abs - dz) / (1.0 - dz)).clamp(0.0, 1.0)
    }
}

fn stick_to_i16(raw: u8, invert: bool, deadzone_pct: u8) -> i16 {
    let mut v = stick_to_unit(raw, deadzone_pct);
    if invert {
        v = -v;
    }
    (v * 32767.0).round().clamp(-32768.0, 32767.0) as i16
}

fn to_x360_report(s: &RawState, cfg: &Config) -> X360Report {
    let mut r = X360Report::default();
    // Xbox bindings follow the physical button, including holds. They never
    // enter the one-shot command queue.
    let bindings = &cfg.bindings;
    for (held, action) in [
        (s.l4, &bindings.l4),
        (s.r4, &bindings.r4),
        (s.pl, &bindings.pl),
        (s.pr, &bindings.pr),
    ] {
        if let (true, Action::Xbox { button }) = (held, action) {
            r.buttons.insert(button.code());
        }
    }

    if s.a {
        r.buttons.insert(X360Button::A);
    }
    if s.b {
        r.buttons.insert(X360Button::B);
    }
    if s.x {
        r.buttons.insert(X360Button::X);
    }
    if s.y {
        r.buttons.insert(X360Button::Y);
    }
    if s.lb {
        r.buttons.insert(X360Button::LEFT_SHOULDER);
    }
    if s.rb {
        r.buttons.insert(X360Button::RIGHT_SHOULDER);
    }
    if s.back {
        r.buttons.insert(X360Button::BACK);
    }
    if s.start {
        r.buttons.insert(X360Button::START);
    }
    if s.guide && !cfg.home_toggles_game_bar {
        r.buttons.insert(X360Button::GUIDE);
    }
    if s.l3 {
        r.buttons.insert(X360Button::LEFT_THUMB);
    }
    if s.r3 {
        r.buttons.insert(X360Button::RIGHT_THUMB);
    }

    match s.hat {
        0 => r.buttons.insert(X360Button::DPAD_UP),
        1 => {
            r.buttons.insert(X360Button::DPAD_UP);
            r.buttons.insert(X360Button::DPAD_RIGHT);
        }
        2 => r.buttons.insert(X360Button::DPAD_RIGHT),
        3 => {
            r.buttons.insert(X360Button::DPAD_DOWN);
            r.buttons.insert(X360Button::DPAD_RIGHT);
        }
        4 => r.buttons.insert(X360Button::DPAD_DOWN),
        5 => {
            r.buttons.insert(X360Button::DPAD_DOWN);
            r.buttons.insert(X360Button::DPAD_LEFT);
        }
        6 => r.buttons.insert(X360Button::DPAD_LEFT),
        7 => {
            r.buttons.insert(X360Button::DPAD_UP);
            r.buttons.insert(X360Button::DPAD_LEFT);
        }
        _ => {}
    }

    r.left_trigger = s.lt;
    r.right_trigger = s.rt;
    // D-Input HID uses 0=up, 255=down; XInput uses +32767=up, -32768=down.
    // So negate by default, and skip negation if the user explicitly wants game-level Y inversion.
    r.thumb_lx = stick_to_i16(s.lx, false, cfg.deadzone_percent);
    r.thumb_ly = stick_to_i16(s.ly, !cfg.invert_left_y, cfg.deadzone_percent);
    r.thumb_rx = stick_to_i16(s.rx, false, cfg.deadzone_percent);
    r.thumb_ry = stick_to_i16(s.ry, !cfg.invert_right_y, cfg.deadzone_percent);
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn xbox_assignment_holds_and_releases_without_masking_native_input() {
        let mut cfg = Config::default();
        cfg.bindings.l4 = Action::Xbox {
            button: crate::bindings::XboxKey::A,
        };
        let mut s = RawState {
            l4: true,
            hat: 8,
            ..Default::default()
        };
        assert!(to_x360_report(&s, &cfg).buttons.contains(X360Button::A));
        s.l4 = false;
        assert!(to_x360_report(&s, &cfg).buttons.is_empty());
        s.a = true;
        assert!(to_x360_report(&s, &cfg).buttons.contains(X360Button::A));
    }
    #[test]
    fn extra_buttons_are_local_and_triggers_remain_analog() {
        let mut report = [0u8; 34];
        report[..11].copy_from_slice(&[1, 8, 128, 128, 128, 128, 213, 41, 0x24, 0, 3]);
        report[14] = 0x80 | 72;
        let state = hid::decode_report(&report).unwrap();
        assert!(state.l4 && state.r4 && state.pl && state.pr);
        assert_eq!((state.battery_pct, state.charging), (Some(72), true));
        let xbox = to_x360_report(&state, &Config::default());
        assert!(xbox.buttons.is_empty());
        assert_eq!((xbox.left_trigger, xbox.right_trigger), (41, 213));
        assert_eq!((xbox.thumb_lx, xbox.thumb_ly), (0, 0));
    }

    #[test]
    fn y_inversion_and_deadzone() {
        let mut cfg = Config::default();
        let mut state = RawState {
            ly: 0,
            ry: 255,
            ..Default::default()
        };
        let normal = to_x360_report(&state, &cfg);
        assert!(normal.thumb_ly > 32000 && normal.thumb_ry < -32000);
        cfg.invert_left_y = true;
        assert!(to_x360_report(&state, &cfg).thumb_ly < -32000);
        cfg.deadzone_percent = 15;
        state.ly = 138;
        assert_eq!(to_x360_report(&state, &cfg).thumb_ly, 0);
    }
}
