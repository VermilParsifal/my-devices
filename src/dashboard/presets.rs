mod steam;
use super::deck as audio;
use super::*;
use crate::monitors::presets::{
    Layout as Screens,
    Preset::{self, *},
};
use std::{fs, sync::mpsc, thread};

type Result<T> = std::result::Result<T, String>;
const OPTIONS: [Preset; 3] = [All, Tv, Dell];
fn label(p: Preset) -> &'static str {
    match p {
        All => "Все мониторы",
        Tv => "Только Haier TV",
        Dell => "Только Dell 1",
    }
}
fn active(layout: &[Placement]) -> Option<Preset> {
    match layout {
        [p] if p.slot == Some(3) => Some(Tv),
        [p] if p.slot == Some(0) => Some(Dell),
        list if list.len() == 4
            && (0..4).all(|i| {
                list.iter()
                    .any(|p| p.slot == Some(i) && p.primary == (i == 1))
            }) =>
        {
            Some(All)
        }
        _ => None,
    }
}
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

enum CommandRequest {
    Select(Preset),
    Toggle,
}
impl CommandRequest {
    fn target(self, count: usize) -> Preset {
        match self {
            Self::Select(p) => p,
            Self::Toggle if count > 1 => Tv,
            Self::Toggle => All,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Controller {
    tx: mpsc::Sender<CommandRequest>,
    busy: Arc<AtomicBool>,
}
impl Controller {
    fn submit(&self, command: CommandRequest) -> bool {
        if self.busy.swap(true, Ordering::AcqRel) {
            return false;
        }
        if self.tx.send(command).is_err() {
            self.busy.store(false, Ordering::Release);
            return false;
        }
        true
    }
    pub fn toggle(&self) -> bool {
        self.submit(CommandRequest::Toggle)
    }
}

enum Update {
    LayoutChanged,
    Busy,
    Done(Result<String>),
}
#[derive(Default)]
pub(super) struct Controls {
    pub(super) commands: Option<Controller>,
    updates: Option<Receiver<Update>>,
    pending: bool,
    status: Option<Result<String>>,
}
impl Controls {
    pub fn new(ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel::<CommandRequest>();
        let busy = Arc::new(AtomicBool::new(false));
        let commands = Controller {
            tx,
            busy: busy.clone(),
        };
        let (send, updates) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let mut saved = None;
            let mut monitor = steam::Monitor::default();
            let mut handled = 0;
            let mut count = crate::monitors::active_count();
            let mut local = None;
            let mut sample = Instant::now() - Duration::from_secs(10);
            let notify = |update| {
                let _ = send.send(update);
                ctx.request_repaint();
            };
            loop {
                // WM_DISPLAYCHANGE may precede the final topology after a session handoff.
                let current = crate::monitors::active_count();
                if current != count {
                    count = current;
                    notify(Update::LayoutChanged);
                }
                let active = monitor.scan();
                if crate::session::set_play(active) {
                    ctx.request_repaint();
                }
                if !crate::session::remote()
                    && !crate::session::locked(crate::session::generation())
                {
                    if active && handled != monitor.started && !busy.swap(true, Ordering::AcqRel) {
                        handled = monitor.started;
                        notify(Update::Busy);
                        let result = steam::enter(&mut monitor, &mut saved, local.as_ref());
                        busy.store(false, Ordering::Release);
                        notify(Update::Done(result));
                    } else if !active && sample.elapsed() >= Duration::from_secs(5) {
                        sample = Instant::now();
                        if let Ok(current) = audio::render_defaults()
                            && steam::physical(&current)
                        {
                            local = Some(current);
                        }
                    }
                }
                match rx.recv_timeout(Duration::from_millis(750)) {
                    Ok(command) => {
                        notify(Update::Busy);
                        let preset = command.target(crate::monitors::active_count());
                        let result = switch(preset, &mut saved, false).and_then(|msg| {
                            if preset == All {
                                steam::restore()?;
                            }
                            Ok(msg)
                        });
                        busy.store(false, Ordering::Release);
                        notify(Update::Done(result));
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        });
        Self {
            commands: Some(commands),
            updates: Some(updates),
            ..Default::default()
        }
    }
    pub fn poll(&mut self) -> bool {
        let mut refresh = false;
        if let Some(rx) = &self.updates {
            for update in rx.try_iter() {
                match update {
                    Update::LayoutChanged => refresh = true,
                    Update::Busy => {
                        self.pending = true;
                        self.status = None;
                    }
                    Update::Done(result) => {
                        self.pending = false;
                        self.status = Some(result);
                        refresh = true;
                    }
                }
            }
        }
        refresh
    }
    pub fn show(&mut self, ui: &mut Ui, layout: &[Placement]) {
        let current = active(layout);
        let note = if self.pending {
            "Переключение экранов…"
        } else {
            current.map(label).unwrap_or("Другое расположение экранов")
        };
        panel().show(ui, |ui| {
            if !disclosure(
                ui,
                "monitor-presets",
                "Пресеты",
                note,
                "Выбрать",
                |p, c| {
                    draw_monitor(
                        p,
                        Rect::from_center_size(c, vec2(24., 22.)),
                        SUN,
                        false,
                        None,
                    );
                },
            ) {
                return;
            }
            ui.separator();
            let cols = if ui.available_width() >= 660. { 3 } else { 1 };
            ui.add_enabled_ui(!self.pending, |ui| {
                grid(ui, 3, cols, |ui, i, w| {
                    let preset = OPTIONS[i];
                    let detail = match preset {
                        All => "4 экрана · основной 2E Gaming",
                        Tv => "4K · звук через телевизор",
                        Dell => "Full HD · верхний справа",
                    };
                    let selected = current == Some(preset);
                    let mut text = egui::text::LayoutJob::default();
                    text.append(
                        label(preset),
                        0.,
                        egui::TextFormat {
                            font_id: FontId::proportional(15.),
                            color: if selected { SUN } else { TEXT },
                            ..Default::default()
                        },
                    );
                    text.append(
                        &format!("\n{detail}"),
                        0.,
                        egui::TextFormat {
                            font_id: FontId::proportional(12.),
                            color: MUTED,
                            ..Default::default()
                        },
                    );
                    let button = egui::Button::new(text)
                        .min_size(vec2(w, 60.))
                        .corner_radius(8.);
                    let button = if selected {
                        button
                            .fill(Color32::from_rgb(59, 47, 35))
                            .stroke(Stroke::new(1., SUN))
                    } else {
                        button
                    };
                    if ui.add(button).clicked() && !self.pending {
                        if self
                            .commands
                            .as_ref()
                            .is_some_and(|tx| tx.submit(CommandRequest::Select(preset)))
                        {
                            self.pending = true;
                            self.status = None;
                        } else {
                            self.status = Some(Err("Служба экранов недоступна".into()));
                        }
                    }
                });
            });
            if self.pending {
                ui.spinner();
            }
            if let Some(result) = &self.status {
                match result {
                    Ok(msg) => ui.colored_label(READY, msg),
                    Err(msg) => ui.colored_label(SUN, msg),
                };
            }
        });
    }
}

fn audio_file() -> Result<PathBuf> {
    preference_path()
        .map(|p| p.with_file_name("before-tv.json"))
        .ok_or("Нет папки настроек".into())
}
fn save_audio(defaults: &audio::Defaults) -> Result<()> {
    let file = audio_file()?;
    let tmp = file.with_extension("tmp");
    fs::create_dir_all(file.parent().unwrap())
        .and_then(|_| fs::write(&tmp, serde_json::to_vec(defaults)?))
        .and_then(|_| fs::rename(tmp, file))
        .map_err(|e| format!("Не удалось сохранить аудиовыходы ({e})"))
}
fn enable_tv_sound() -> Result<()> {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if crate::session::remote() {
            return Err("Подключён RDP".into());
        }
        if let Ok(list) = audio::endpoints(false) {
            let mut tv = list.into_iter().filter(|v| {
                v.1.name
                    .eq_ignore_ascii_case("HAIER TV (NVIDIA High Definition Audio)")
            });
            if let Some(device) = tv.next()
                && tv.next().is_none()
                && audio::set_render_defaults(&std::array::from_fn(|_| Some(device.clone())))?
            {
                return Ok(());
            }
        }
        thread::sleep(Duration::from_millis(250));
    }
    Err("Аудиовыход Haier TV недоступен".into())
}
fn switch(preset: Preset, saved: &mut Option<Screens>, play: bool) -> Result<String> {
    if !crate::session::local_console() {
        return Err("Переключение доступно только за ПК".into());
    }
    let before = Screens::current()?;
    let full = before.extended(saved.as_ref())?;
    let target = full.target(preset)?;
    target.validate()?;
    *saved = Some(full);
    let sound = if preset == Tv {
        audio::render_defaults().map_err(|_| "Не удалось прочитать аудиовыходы Windows")?
    } else {
        Default::default()
    };
    let file = audio_file()?;
    let entering = preset == Tv && !before.tv();
    if entering {
        save_audio(&sound)?;
    }
    let changed = !before.same(&target);
    let result = (|| -> Result<()> {
        if changed {
            target.apply(preset == All)?;
        }
        if preset == Tv {
            enable_tv_sound()?;
        }
        Ok(())
    })();
    if let Err(mut err) = result {
        if changed && let Err(e) = before.apply(false) {
            err.push_str(&format!(" · Ошибка возврата экранов ({e})"));
        }
        if preset == Tv
            && crate::session::local_console()
            && !matches!(audio::set_render_defaults(&sound), Ok(true))
        {
            err.push_str(" · Проверьте аудиовыход Windows");
        }
        return Err(err);
    }
    if !play && preset != Tv && before.tv() && file.exists() {
        let prev: audio::Defaults = fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or("Экраны переключены. Не удалось прочитать прошлый аудиовыход")?;
        if !crate::session::local_console()
            || !matches!(audio::set_render_defaults(&prev), Ok(true))
        {
            return Err("Экраны переключены. Прежний аудиовыход недоступен.".into());
        }
        let _ = fs::remove_file(file);
    }
    Ok(format!("Включено · {}", label(preset)))
}

#[test]
fn preset_indication() {
    let mut displays: Vec<_> = (0..4)
        .map(|i| Placement {
            slot: Some(i),
            source: String::new(),
            bounds: [0; 4],
            primary: i == 1,
        })
        .collect();
    assert_eq!(active(&displays), Some(All));
    assert_eq!(active(&displays[3..]), Some(Tv));
    assert_eq!(active(&displays[..1]), Some(Dell));
    assert_eq!(active(&displays[2..3]), None);
    displays[1].primary = false;
    assert_eq!(active(&displays), None);
}

#[test]
#[ignore = "read active Windows audio endpoints without changes"]
fn live_presets_audio_read_only() {
    let defaults = audio::render_defaults().unwrap();
    assert!(defaults.iter().all(Option::is_some));
    let encoded = serde_json::to_vec(&defaults).unwrap();
    let decoded: audio::Defaults = serde_json::from_slice(&encoded).unwrap();
    assert!(decoded == defaults);
    let outputs = audio::endpoints(false).unwrap();
    assert_eq!(
        outputs
            .iter()
            .filter(|v| v
                .1
                .name
                .eq_ignore_ascii_case("HAIER TV (NVIDIA High Definition Audio)"))
            .count(),
        1
    );
}
#[test]
fn disclosure_opens_and_closes_without_switching() {
    for width in [510., 1040.] {
        let ctx = Context::default();
        let mut controls = Controls::default();
        let mut heights = Vec::new();
        let pos = pos2(100., 30.);
        for pressed in [
            None,
            Some(true),
            Some(false),
            None,
            Some(true),
            Some(false),
            None,
        ] {
            let mut events = vec![egui::Event::PointerMoved(pos)];
            if let Some(pressed) = pressed {
                events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let mut height = 0.;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    controls.show(ui, &[]);
                    height = ui.min_rect().height();
                },
            );
            output.textures_delta.clear();
            heights.push(height);
        }
        assert!(heights[3] > heights[0] + 50., "{heights:?}");
        assert_eq!(heights[0], heights[6]);
        assert!(!controls.pending);
    }
}

#[test]
fn deck_uses_current_desktop_and_ignores_repeat_during_switch() {
    let (tx, rx) = mpsc::channel();
    let c = Controller {
        tx,
        busy: Default::default(),
    };
    assert!(c.toggle());
    assert!(!c.clone().toggle());
    assert_eq!(rx.recv().unwrap().target(4), Tv);
    assert!(rx.try_recv().is_err());
    assert_eq!(CommandRequest::Toggle.target(1), All);
    assert_eq!(CommandRequest::Select(Dell).target(4), Dell);
}
