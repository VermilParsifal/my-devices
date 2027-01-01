use super::*;
#[test]
fn layout_is_unique() {
    let mut positions = std::collections::HashSet::new();
    for &h in ROWS.iter().flat_map(|r| r.iter()) {
        assert!(positions.insert(index(h)), "{h}");
    }
    assert_eq!(index(155), 59);
    assert_eq!(index(156), 65);
    for (h, i) in [(150, 0), (151, 1)] {
        assert_eq!(standard(0, index(h)), [13, 6, i, 0]);
        for layer in 3..=4 {
            assert_eq!(standard(layer, index(h)), [13, 6, i + 2, 0])
        }
    }
}
#[test]
fn captured_colors() {
    for (side, b) in [
        (false, [135, 1, 4, 4, 7, 30, 204, 240]),
        (true, [136, 4, 3, 4, 8, 255, 255, 255]),
        (false, [135, 13, 2, 4, 0, 0, 200, 200]),
    ] {
        let mut p = [0; 64];
        p[..8].copy_from_slice(&b);
        let l = Light::decode(&p);
        l.validate(side).unwrap();
        assert_eq!(&l.header(side)[1..], &b[1..]);
    }
}
#[test]
fn macro_bytes() {
    let mut m = Sequence {
        slot: 0,
        name: String::new(),
        repeat: 3,
        steps: vec![Step {
            key: 4,
            down: true,
            ms: 35,
            x: 0,
            y: 0,
        }],
    };
    assert!(m.encode().is_err());
    m.steps.push(Step {
        key: 4,
        down: false,
        ms: 500,
        x: 0,
        y: 0,
    });
    assert_eq!(m.encode().unwrap(), [3, 0, 4, 163, 4, 0, 244, 1]);
}
#[test]
fn all_views() {
    for (tab, sub) in [
        (0, 0),
        (0, 1),
        (0, 2),
        (0, 3),
        (0, 4),
        (1, 0),
        (1, 1),
        (1, 2),
        (2, 0),
        (3, 0),
    ] {
        let mut s = Studio {
            tab,
            sub,
            loaded: true,
            selected: 155,
            ..Default::default()
        };
        s.data.config.timers = Some(Timers {
            bluetooth: 180,
            radio: 180,
            sleep: 300,
        });
        s.data.macros.push(Sequence {
            slot: 0,
            name: "Пример".to_string(),
            repeat: 1,
            steps: vec![],
        });
        let mut r = Context::default().run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1080., 730.))),
                ..Default::default()
            },
            |ui| {
                s.show(ui, "88%".to_owned(), Some(1000), None, true);
                assert!(ui.min_rect().width() <= 1081.);
            },
        );
        r.textures_delta.clear();
    }
}
#[test]
#[ignore = "requires awake HTK3100UA with SyncHUB closed"]
fn live_config_and_layers() {
    assert!(matches!(radio::execute(Job::Read), Ok(Output::Settings(_))));
    for l in 0..5 {
        match radio::execute(Job::ReadKeys(l)) {
            Ok(Output::Keys(_, keys)) => println!(
                "layer {l} differences {}",
                keys.iter()
                    .enumerate()
                    .filter(|(i, k)| **k != standard(l, *i))
                    .count()
            ),
            Err(e) => panic!("{e}"),
            _ => panic!(),
        }
    }
}

#[test]
fn timers_preserve_hidden_field() {
    let mut p = [0; 64];
    p[8..16].copy_from_slice(&[180, 0, 180, 0, 44, 1, 176, 4]);
    let mut t = Timers::decode(&p);
    assert_eq!(
        t,
        Timers {
            bluetooth: 180,
            radio: 180,
            sleep: 300
        }
    );
    t.radio = 60;
    t.sleep = 600;
    t.patch(&mut p);
    assert_eq!(&p[8..16], &[180, 0, 60, 0, 88, 2, 176, 4]);
}
#[test]
fn macro_read_roundtrip() {
    let mut data = [0; 256];
    data[..12].copy_from_slice(&[1, 0, 104, 130, 249, 60, 255, 1, 104, 0, 255, 1]);
    let m = Sequence::decode(3, &data).unwrap();
    assert_eq!(m.steps[1].x, -1);
    assert_eq!(m.steps[2].ms, 511);
    assert_eq!(m.encode().unwrap(), data[..12]);
    assert!(Sequence::decode(0, &data[..10]).is_err());
    assert!(Sequence::decode(0, &[0; 256]).is_err());
}

#[test]
fn effects_keep_own_parameters() {
    let mut w = Workspace::default();
    let main = w.config.lights[0];
    w.select_effect(true, 4);
    w.config.lights[1].speed = 3;
    w.select_effect(true, 1);
    assert_eq!(w.config.lights[1].speed, 0);
    w.select_effect(true, 4);
    assert_eq!(w.config.lights[1].speed, 3);
    assert!(w.config.lights[0] == main);
    assert!(w.valid());
}

#[test]
#[ignore = "requires permission for screen or playback sampling and temporary light change"]
fn live_pc_light() {
    let mode = match std::env::var("SKYFALL_LIVE").as_deref() {
        Ok("screen") => 21,
        Ok("rhythm") => 22,
        _ => panic!("select effect"),
    };
    crate::session::refresh();
    assert!(!crate::session::locked(crate::session::generation()));
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(62));
        drop(tx);
    });
    let light = Light {
        mode,
        rainbow: true,
        ..Default::default()
    };
    assert!(matches!(
        radio::execute(Job::Stream(light, false, rx)).unwrap(),
        Output::Saved
    ));
}
#[test]
fn strip_legacy_and_gallery() {
    let mut json = serde_json::to_value(Workspace::default()).unwrap();
    json.as_object_mut().unwrap().remove("strip");
    let mut w: Workspace = serde_json::from_value(json).unwrap();
    assert_eq!(w.strip.len(), 38);
    w.gallery.push(("old".into(), w.pics[0].clone()));
    w.gallery
        .push(("new".into(), [w.pics[0].clone(), w.strip.clone()].concat()));
    assert!(w.valid());
    w.strip.pop();
    assert!(!w.valid());
}

#[test]
#[ignore = "temporary radio animation on a physical keyboard"]
fn live_bands() {
    assert!(std::env::var_os("SKY_TEST_BANDS").is_some());
    crate::session::refresh();
    assert!(!crate::session::locked(crate::session::generation()));
    for kind in [waves::Kind::Ripple, waves::Kind::Shadow] {
        let mut fx = waves::Effects::default();
        fx.kind = kind;
        fx.ripple.radius = 4;
        fx.ripple.full = false;
        fx.ripple.speed = 15;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(14));
            drop(tx);
        });
        let view = waves::Monitor::default();
        println!("starting effect");
        radio::execute(Job::Custom(
            fx,
            view.clone(),
            Box::new(keyboard::centers()),
            rx,
        ))
        .unwrap();
    }
}

#[test]
fn local_resume_is_opt_in() {
    let mut json = serde_json::to_value(Workspace::default()).unwrap();
    json.as_object_mut().unwrap().remove("resume_effect");
    let mut w: Workspace = serde_json::from_value(json).unwrap();
    assert!(!w.resume_effect);
    w.resume_effect = true;
    w.waves.kind = waves::Kind::Shadow;
    let saved: Workspace = serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
    assert!(saved.resume_effect && saved.waves.kind == waves::Kind::Shadow);
}

#[test]
fn change_running_effect_without_stopping() {
    let mut s = Studio {
        loaded: true,
        sub: 4,
        ..Default::default()
    };
    s.data.waves.kind = waves::Kind::Ripple;
    s.data.resume_effect = true;
    let (_worker, rx) = std::sync::mpsc::channel();
    let (stop, _rx) = std::sync::mpsc::channel();
    s.animation = Some(rx);
    s.stream = Some(stop);
    let ctx = Context::default();
    let mut draw = |events| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1080., 730.))),
                events,
                ..Default::default()
            },
            |ui| {
                s.show(ui, "44%".into(), None, None, true);
            },
        );
        output.textures_delta.clear();
    };
    draw(vec![]);
    draw(vec![]);
    let pos = ctx.data(|d| d.get_temp::<Pos2>(egui::Id::new("shadow-control")).unwrap());
    for pressed in [true, false] {
        draw(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            },
        ]);
    }
    assert!(s.pending.is_none() && s.stream.is_some() && s.animation.is_some());
    assert!(
        s.monitor
            .lock()
            .unwrap()
            .edit
            .as_ref()
            .is_some_and(|v| v.kind == waves::Kind::Shadow)
    );
}

#[test]
fn radio_timer_limits_animation() {
    let mut s = Studio::default();
    for (radio, sleep, want) in [(180, 300, 180), (0, 300, 300), (600, 300, 300)] {
        s.data.config.timers = Some(Timers {
            bluetooth: 60,
            radio,
            sleep,
        });
        s.sync_timeout();
        assert_eq!(s.monitor.lock().unwrap().timeout, Some(want));
    }
}
