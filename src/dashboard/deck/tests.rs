use super::*;
#[test]
fn pages() {
    let mut b = blank();
    b.add(Some(0));
    b.add(None);
    let k = Key {
        action: "previous".into(),
        ..Default::default()
    };
    assert_eq!(b.navigate((0, 0), &k), Some((0, 1)));
    let k = Key {
        action: "rotate".into(),
        destination: 1,
        ..Default::default()
    };
    assert_eq!(b.navigate((0, 0), &k), Some((1, 0)));
    b.pages.get_mut("0").unwrap()[0] = k;
    let clone: Book = serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap();
    clone.validate().unwrap();
    assert_eq!(clone.keys((0, 0))[0].destination, 1);
    b.pages.clear();
    assert!(b.validate().is_err());
}
#[test]
fn render_label() {
    let b = blank();
    let k = Key {
        title: "Звук".into(),
        ..Default::default()
    };
    let img = render::tile(&b, &k, "");
    assert!(img.pixels().any(|v| v[0] > 200));
    let data = render::encode(&img);
    assert!(data.len() < 65536);
    assert_eq!(image::load_from_memory(&data).unwrap().width(), 85)
}
#[test]
#[ignore = "physical AKP153R display and input only"]
fn hardware() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let client = worker::Client::start(microphone::Client::new(tx));
    let mut b = blank();

    let first = b.pages.get_mut("0").unwrap();
    for (i, k) in first.iter_mut().enumerate() {
        k.title = test_label(i);
    }
    b.add(Some(0));
    let mut other = b.keys((0, 0)).clone();
    other[0].title = "OK".into();
    b.pages.insert("1".into(), other);
    client
        .tx
        .send(Request::Apply(Arc::new(b.clone()), (0, 0)))
        .unwrap();
    let status = || client.status.lock().unwrap().clone();
    let wait = |pos| {
        for _ in 0..100 {
            let s = status();
            if s.packets > 0 && s.pos == pos {
                return s;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("connection: {}", status().info)
    };
    let s = wait((0, 0));
    println!("{} full {} packets {} ms", s.info, s.packets, s.last_ms);
    for i in 0..6 {
        let before = status().packets;
        client.tx.send(Request::Page((0, 1 - i % 2))).unwrap();
        let p = wait((0, 1 - i % 2));
        println!("diff {} packets {} ms", p.packets - before, p.last_ms);
    }
    let n = status().packets;
    println!("static");
    std::thread::sleep(Duration::from_secs(12));
    assert_eq!(n, status().packets);
    println!("static OK, last {:?}", status().pressed);
    for (id, a) in [(5, "memory"), (11, "cpu"), (17, "Cpu_Clock")] {
        b.pages.get_mut("0").unwrap()[id] = Key {
            action: a.into(),
            ..Default::default()
        };
    }
    client.tx.send(Request::Apply(Arc::new(b), (0, 0))).unwrap();
    std::thread::sleep(Duration::from_secs(38));
    let s = status();
    println!("dynamic {:?}, {} packets", s.values, s.packets - n);
    drop(client);
    std::thread::sleep(Duration::from_millis(300));
}

#[test]
#[ignore = "press all 15 physical switches"]
fn switches() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let client = worker::Client::start(microphone::Client::new(tx));
    client.tx.send(Request::Test(true)).unwrap();
    client
        .tx
        .send(Request::Apply(Arc::new(blank()), (0, 0)))
        .unwrap();
    let mut mask = 0;
    for _ in 0..900 {
        std::thread::sleep(Duration::from_millis(100));
        let s = client.status.lock().unwrap();
        if s.tested != mask {
            mask = s.tested;
            println!("seen {mask:015b} last {:?}", s.pressed.map(test_label));
        }
        if mask == 0x7fff {
            break;
        }
    }
    drop(client);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(mask, 0x7fff);
}

#[test]
fn strip_overlay_preserves_widgets_and_button_bindings() {
    let mut b = blank();
    let page = b.pages.get_mut("0").unwrap();
    page[5].action = "memory".into();
    page[4].action = "mute".into();
    page[4].image = "speaker".into();
    b.backgrounds.insert(
        "0".into(),
        Backdrop {
            image: "wall-test".into(),
            strip: "wall-side".into(),
            ..Default::default()
        },
    );
    assert_eq!(b.visual((0, 0), 4).image, "speaker");
    assert_eq!(b.visual((0, 0), 4).action, "mute");
    assert_eq!(b.visual((0, 0), 3).image, "wall-test-3");
    for i in [5, 11, 17] {
        assert_eq!(b.visual((0, 0), i).image, format!("wall-side-{}", i / 6));
    }
    b.backgrounds.get_mut("0").unwrap().strip.clear();
    assert_eq!(b.visual((0, 0), 5).action, "memory");
}
