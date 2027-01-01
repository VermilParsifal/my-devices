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
    for (tab, sub) in [(0, 0), (0, 1), (0, 2), (0, 3), (1, 0), (2, 0), (3, 0)] {
        let mut s = Studio {
            tab,
            sub,
            loaded: true,
            selected: 155,
            ..Default::default()
        };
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
