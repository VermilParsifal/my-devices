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

#[test]
fn editor_fits_dashboard() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let client = worker::Client::start(microphone::Client::new(tx));
    // Keep the worker idle, even when a real AKP153R is attached.
    let mut b = blank();
    for _ in 1..6 {
        b.add(Some(0));
    }
    let page = b.pages.get_mut("0").unwrap();
    page[0].action = "rotate".into();
    page[0].image = "tabler:camera".into();
    page[1].action = "hotkey".into();
    page[1].value = "Insert".into();
    let mut editor = Editor::with_book(client, b, "offline".into());
    let ctx = Context::default();
    configure_theme(&ctx);
    for width in [600., 896., 920., 1104., 1440.] {
        for (idx, icons) in [(0, false), (1, false), (5, false), (5, true), (2, false)] {
            editor.backgrounds = idx == 2;
            editor.idx = idx;
            editor.widgets = idx % 6 == 5;
            editor.icons = icons;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1400.))),
                ..Default::default()
            };
            let mut bounds = Rect::NOTHING;
            let mut out = ctx.run_ui(input, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        Frame::new()
                            .inner_margin(Margin::symmetric(28, 24))
                            .show(ui, |ui| {
                                editor.show(ui);
                                bounds = ui.min_rect();
                            });
                    });
            });
            out.textures_delta.clear();
            assert!(bounds.right() <= width - 26., "{width}: {bounds:?}");
            let label = |name: &str| {
                out.shapes
                    .iter()
                    .find_map(|s| {
                        if let egui::Shape::Text(t) = &s.shape
                            && t.galley.text() == name
                        {
                            Some(t.pos)
                        } else {
                            None
                        }
                    })
                    .unwrap_or_else(|| panic!("missing {name} at {width}"))
            };
            if idx == 2 && width >= 920. {
                label("Блокировка");
                label("Боковой экран…");
                label("Вся панель…");
            }
            let profile = label("Профиль");
            let pages = label("Страница");
            let brightness = label("Яркость");
            let settings = label("Фон ячейки · 85 × 85 · 1∶1");
            if idx == 0 {
                assert!(label("Цвет иконки").y < settings.y);
            }
            let save = label("Сохранить профиль");
            let library = label("Библиотека");
            if width >= 920. && idx == 5 && !icons {
                let cpu = label("CPU");
                let network = label("Сеть");
                assert!(network.y > cpu.y + 110.);
                assert!(out.shapes.iter().any(|shape|shape.clip_rect.height()>=490. && matches!(&shape.shape,egui::Shape::Text(t) if t.galley.text()=="CPU")));
            }
            assert!(library.x > width * 0.55 && library.y < pages.y);
            assert!(pages.y > profile.y + 100. && brightness.y > pages.y);
            assert!(settings.y > save.y && save.y > brightness.y && settings.x < width * 0.5);
        }
    }
}

fn offline_editor() -> Editor {
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut b = blank();
    b.add(Some(0));
    let ks = b.pages.get_mut("0").unwrap();
    ks[0] = Key {
        action: "hotkey".into(),
        value: "Insert".into(),
        image: "speaker".into(),
        ..Default::default()
    };
    ks[5].action = "cpu".into();
    ks[11].action = "rx".into();
    Editor::with_book(
        worker::Client::start(microphone::Client::new(tx)),
        b,
        "offline".into(),
    )
}

#[test]
fn drag_slots_and_reject_invalid_swaps() {
    let mut e = offline_editor();
    let pos = e.pos;
    let ctx = Context::default();
    let start = pos2(40., 40.);
    let end = pos2(128., 40.);
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    use egui::Event::PointerMoved as mv;
    for events in [
        vec![mv(start)],
        vec![press(start, true)],
        vec![mv(pos2(65., 40.))],
        vec![mv(end)],
        vec![press(end, false)],
    ] {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(540., 300.))),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| e.tiles(ui, &Default::default()));
        out.textures_delta.clear();
    }
    assert!(e.book.keys(pos)[0] == Key::default());
    assert_eq!(e.book.keys(pos)[1].value, "Insert");
    assert_eq!(e.book.keys(pos)[1].image, "speaker");
    e.place(Drag::Slot(pos, 5), 11);
    assert_eq!(e.book.keys(pos)[5].action, "rx");
    assert_eq!(e.book.keys(pos)[11].action, "cpu");
    assert!(!e.can_drop(Drag::Slot(pos, 1), 5));
    assert!(!e.can_drop(Drag::Slot(pos, 5), 1));
    e.place(Drag::Slot(pos, 5), 0);
    assert_eq!(e.book.keys(pos)[0].action, "rx");
    assert!(e.book.keys(pos)[5] == Key::default());
    e.place(Drag::Action("date"), 5);
    assert_eq!(e.book.keys(pos)[5].action, "date");
}

#[test]
fn shortcuts_across_hardware_navigation_preserve_draft() {
    let mut e = offline_editor();
    let ctx = Context::default();
    let frame = |e: &mut Editor, events| {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1050., 900.))),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            e.show(ui);
        });
        out.textures_delta.clear();
    };
    frame(&mut e, vec![egui::Event::Copy]);
    e.place(Drag::Action("time"), 2);
    {
        let mut status = e.client.status.lock().unwrap();
        status.navigation += 1;
        status.pos = (0, 1);
    }
    frame(&mut e, vec![]);
    assert_eq!(e.pos, (0, 1));
    assert!(e.dirty);
    assert_eq!(e.book.keys((0, 0))[2].action, "time");
    frame(&mut e, vec![egui::Event::Paste("AJAZZ · 1".into())]);
    assert!(e.book.keys(e.pos)[2] == e.book.keys((0, 0))[0]);
    frame(
        &mut e,
        vec![egui::Event::Key {
            key: egui::Key::Delete,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }],
    );
    assert!(e.book.keys(e.pos)[2] == Key::default());
}

#[test]
fn single_clock_strip_preserves_three_underlying_slots() {
    let mut e = offline_editor();
    e.book.backgrounds.entry("0".into()).or_default().strip = "clock".into();
    let b: Book = serde_json::from_slice(&serde_json::to_vec(&e.book).unwrap()).unwrap();
    for (i, a) in [(5, "clock_h"), (11, "clock_m"), (17, "date")] {
        assert!(e.covered(i));
        assert!(!e.can_drop(Drag::Action("memory"), i));
        let key = b.visual(e.pos, i);
        assert_eq!(key.action, a);
        assert!(stats::dynamic(a));
        let stock = render::display(&b, &key, "12", false);
        assert_eq!(stock.get_pixel(0, 0).0, [0; 3]);
        assert!(stock.pixels().any(|p| p.0 != [0; 3]));
        assert_ne!(render::tile(&b, &key, "12").get_pixel(0, 0).0, [0; 3]);
    }
    assert_eq!(b.keys(e.pos)[5].action, "cpu");
    assert_eq!(b.keys(e.pos)[11].action, "rx");
}

#[test]
fn editing_text_keeps_slot_intact() {
    let ctx = Context::default();
    let mut editor = offline_editor();
    let mut text = String::from("hello");
    for events in [
        vec![],
        vec![egui::Event::Key {
            key: egui::Key::Delete,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }],
    ] {
        let mut out = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                editor.shortcuts(ui);
                ui.text_edit_singleline(&mut text).request_focus();
            },
        );
        out.textures_delta.clear();
    }
    assert!(!editor.dirty);
    assert_eq!(editor.book.keys(editor.pos)[0].value, "Insert");
}
#[test]
fn clock_and_memory_values() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let mic = microphone::Client::new(tx);
    let stats = stats::Stats::default();
    let mut t = stats::now();
    t.wHour = 1;
    t.wMinute = 8;
    t.wDay = 5;
    t.wMonth = 9;
    for (id, want) in [("clock_h", "01"), ("clock_m", "08"), ("date", "05.09")] {
        assert_eq!(stats.value(id, &mic, &t), want);
    }
    assert!(stats.value("free_ram", &mic, &t).parse::<f64>().is_ok());
    assert!(stats.value("uptime", &mic, &t).contains(':'));
}

#[test]
fn osd_native_geometry_and_packet_boundaries() {
    let mut info = [0; 32];
    assert!(osd::version(&info).is_err());
    info[..15].copy_from_slice(&[3, 79, 83, 68, 49, 1, 1, 0, 0, 224, 1, 86, 3, 16, 15]);
    assert!(osd::version(&info).is_ok());
    let img = image::RgbImage::from_pixel(85, 85, image::Rgb([255, 0, 0]));
    let mut edge = 35;
    for i in 0..18 {
        let bytes = osd::blit(i, &img, true);
        let field = |n: usize| u16::from_le_bytes([bytes[n], bytes[n + 1]]);
        let (x, y, w, h) = (field(1), field(3), field(5), field(7));
        if i % 6 == 5 {
            assert_eq!((x, y, h), (edge, 10, 85));
            edge += w;
        } else {
            assert_eq!(
                (x, y, w, h),
                (
                    38 + 149 * (i / 6) as u16,
                    730 - 148 * (i % 6) as u16,
                    103,
                    103
                )
            );
        }
        assert_eq!(bytes.len(), 9 + w as usize * h as usize * 2);
        assert_eq!(bytes[9..11], [0, 248]);
        let mut data = vec![];
        osd::send(&mut data, &bytes).unwrap();
        let mut raw = vec![];
        for (n, r) in data.chunks_exact(1024).enumerate() {
            assert_eq!(r[0], 2);
            let len = u16::from_le_bytes([r[1], r[2]]);
            assert_eq!(len & 0x8000 != 0, n == 0);
            raw.extend_from_slice(&r[3..3 + (len & 0x7fff) as usize]);
        }
        assert_eq!(raw, bytes);
    }
    assert_eq!(edge, 441);
}
#[test]
fn osd_edges_chords_and_errors() {
    let mut state = osd::State::default();
    let mut r = [0; 19];
    r[0] = 1;
    r[1] = 1;
    r[2] = 64;
    assert_eq!(state.process(&r).unwrap(), Some(0));
    assert_eq!(state.take(), Some(16));
    assert_eq!(state.process(&r).unwrap(), None);
    r[1] = 0;
    r[2] = 0;
    assert_eq!(state.process(&r).unwrap(), None);
    r[8] = 1;
    assert!(state.process(&r).is_err());
}

#[test]
fn endpoints_restore_without_guessing() {
    let device = |id: &str, name: &str, c: &str| {
        (
            String::from(id),
            audio::Identity {
                name: name.into(),
                container: c.into(),
            },
        )
    };
    let old = device("old", "Наушники (HATOR)", "usb");
    let mut list = vec![
        device("new", "Наушники (2- HATOR)", "usb"),
        device("other", "Realtek", "pc"),
    ];
    let key = Key {
        action: "toggle".into(),
        value: "old|other".into(),
        outputs: [old.1.clone(), list[1].1.clone()],
        ..Default::default()
    };
    assert_eq!(audio::state(&key, &("new".into(), list.clone())), "A");
    assert_eq!(audio::state(&key, &("other".into(), list.clone())), "B");
    list.push(device("second", "Наушники (HATOR)", "usb2"));
    assert_eq!(audio::resolve(&list, "old", &old.1).unwrap().0, "new");
    let mut no_hint = old.1;
    no_hint.container.clear();
    assert!(audio::resolve(&list, "old", &no_hint).is_none());
    assert_ne!(
        render::tile(&blank(), &key, "A"),
        render::tile(&blank(), &key, "B")
    );
}

#[test]
fn imported_pages_and_targets() {
    let mut b = Book {
        brightness: 70,
        ..Default::default()
    };
    for name in ["backup", "sound", "stream", "web", "софт", "спотифай"] {
        let mut pr = Profile {
            name: name.into(),
            pages: vec![],
        };
        for _ in 0..6 {
            let id = format!("b{}", b.pages.len());
            b.pages.insert(id.clone(), Default::default());
            pr.pages.push(id);
        }
        b.profiles.push(pr);
    }
    b.add(None);
    let page = b.pages.get_mut("b0").unwrap();
    for (i, destination) in [3, 6].into_iter().enumerate() {
        page[i] = Key {
            action: "rotate".into(),
            destination,
            page: if i == 0 { 1 } else { 0 },
            ..Default::default()
        }
    }
    b.merge_import();
    b.merge_import();
    b.validate().unwrap();
    assert_eq!(b.profiles.len(), 2);
    assert_eq!(b.navigate((0, 0), &b.keys((0, 0))[0]), Some((0, 19)));
    assert_eq!(b.navigate((0, 0), &b.keys((0, 0))[1]), Some((1, 0)));
    assert_eq!(b.group((0, 19)), 18..24);
    assert_eq!(b.add_after_group((0, 0)), 6);
    assert_eq!(b.navigate((0, 0), &b.keys((0, 0))[0]), Some((0, 20)));
    assert_eq!(b.profiles[0].pages[20], "b19");
}

#[test]
fn images_survive_serialization() {
    let mut b = blank();
    b.images.insert("wall-cell".into(), vec![42; 85 * 85 * 3]);
    let bg = b.backgrounds.entry("0".into()).or_default();
    for n in [1, 3] {
        bg.cells.insert(n, "wall-cell".into());
    }
    b.pages.get_mut("0").unwrap()[3].image = "tabler:camera".into();
    let b: Book = serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap();
    let tile = |i| render::tile(&b, &b.visual((0, 0), i), "");
    assert_eq!(tile(3).get_pixel(0, 0).0, [42; 3]);
    assert_ne!(tile(1), tile(3));
    assert_ne!(tile(1), tile(2));
}

#[test]
fn palette_works_on_selected_icons_and_skips_empty_slots() {
    let mut e = offline_editor();
    let keys = e.book.pages.get_mut("0").unwrap();
    keys[0].image = "tabler:camera".into();
    keys[1].action = "mute".into();
    keys[3].image = "tabler:camera".into();
    e.selection = 0b111;
    let ctx = Context::default();
    let color = [74, 230, 158];
    let mut frame = |alt, events| {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(340., 160.))),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| e.icon_palette(ui, alt));
        out.textures_delta.clear();
        out.shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Circle(c) if c.fill == Color32::from_rgb(74, 230, 158) => {
                    Some(c.center)
                }
                _ => None,
            })
            .unwrap()
    };
    let pos = frame(false, vec![]);
    for pressed in [true, false] {
        frame(
            false,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ],
        );
    }
    assert!(e.dirty);
    let keys = e.book.keys(e.pos);
    assert_eq!(keys[0].icon_color, Some(color));
    assert_eq!(keys[1].icon_color, Some(color));
    assert_eq!(keys[1].alternate_color, None);
    assert!(keys[2] == Key::default());
    assert_eq!(keys[3].icon_color, None);
    let tile = render::tile(&e.book, &e.book.visual(e.pos, 0), "");
    assert!(tile.pixels().any(|p| p.0 == color));
    e.place(Drag::Slot(e.pos, 0), 2);
    assert_eq!(e.book.keys(e.pos)[2].icon_color, Some(color));
}

#[test]
fn icon_tint_preserves_alpha_state_and_source() {
    let mut b = blank();
    let mut pixels = vec![0; 85 * 85 * 4];
    pixels[..8].copy_from_slice(&[12, 24, 36, 255, 12, 24, 36, 128]);
    b.images.insert("icon".into(), pixels.clone());
    let k = &mut b.pages.get_mut("0").unwrap()[0];
    k.image = "icon".into();
    k.alternate = "icon".into();
    k.action = "toggle".into();
    k.icon_color = Some([255, 0, 0]);
    k.alternate_color = Some([0, 255, 0]);
    let mut b: Book = serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap();
    let k = b.visual((0, 0), 0);
    for (state, ink) in [("A", [255, 0, 0]), ("B", [0, 255, 0])] {
        let base = image::RgbImage::from_pixel(85, 85, image::Rgb([40, 20, 10]));
        let img = render::display_on(&b, &k, state, true, Some(base));
        assert_eq!(img[(0, 0)].0, ink);
        assert_eq!(
            img[(1, 0)].0,
            if state == "A" {
                [147, 9, 4]
            } else {
                [19, 137, 4]
            }
        );
        assert_eq!(img[(2, 0)].0, [40, 20, 10]);
    }
    b.pages.get_mut("0").unwrap()[0].icon_color = None;
    let k = b.visual((0, 0), 0);
    assert_eq!(render::tile(&b, &k, "A")[(0, 0)].0, [12, 24, 36]);
    assert_eq!(b.images["icon"], pixels);
}

#[test]
fn tint_handles_vendor_masks_and_opaque_uploads() {
    let mut b = blank();
    let mut mask = vec![0; 85 * 85 * 4];
    mask[..4].copy_from_slice(&[250, 200, 240, 255]);
    b.masks.insert("vendor1".into(), Arc::new(mask));
    b.backgrounds.entry("0".into()).or_default().color = [10, 20, 30];
    let key = &mut b.pages.get_mut("0").unwrap()[0];
    key.image = "vendor1".into();
    key.icon_color = Some([0, 0, 255]);
    let img = render::tile(&b, &b.visual((0, 0), 0), "");
    assert_eq!(img[(0, 0)].0, [0, 0, 255]);
    assert_eq!(img[(1, 0)].0, [10, 20, 30]);
    let mut rgb = vec![255; 85 * 85 * 4];
    rgb[..3].fill(85);
    b.images.insert("image-1".into(), rgb);
    b.pages.get_mut("0").unwrap()[0].image = "image-1".into();
    let img = render::tile(&b, &b.visual((0, 0), 0), "");
    assert_eq!(img[(0, 0)].0, [0, 0, 85]);
    assert_eq!(img[(1, 0)].0, [0, 0, 255]);
}

#[test]
fn transparent_toggle_keeps_background_to_bottom_edge() {
    let mut b = blank();
    let k = &mut b.pages.get_mut("0").unwrap()[0];
    k.action = "toggle".into();
    k.alternate = "neon:preview".into();
    let mut pixels = vec![0; 85 * 85 * 4];
    pixels[..4].copy_from_slice(&[255, 255, 255, 255]);
    b.images.insert(k.alternate.clone(), pixels);
    b.backgrounds.entry("0".into()).or_default().color = [12, 34, 56];
    let k = b.visual((0, 0), 0);
    let tile = render::tile(&b, &k, "B");
    assert_eq!(tile[(0, 0)].0, [255; 3]);
    assert_eq!(tile[(42, 84)].0, [12, 34, 56]);
    assert_ne!(tile, render::tile(&b, &k, "A"));
}

#[test]
fn addon_catalog_and_shortcuts() {
    let unique: std::collections::BTreeSet<_> = ACTIONS.iter().map(|v| v.0).collect();
    assert_eq!(unique.len(), ACTIONS.len());
    assert_eq!(shadow::IDS.len(), 19);
    assert_eq!(
        shadow::IDS
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        19
    );
    assert_eq!(unique.iter().filter(|v| monitor::supports(v)).count(), 12);
    assert_eq!(
        unique.iter().filter(|v| v.starts_with("soundpad")).count(),
        7
    );
    for &a in shadow::IDS {
        assert!(unique.contains(a));
        let k = Key {
            action: a.into(),
            value: "Ctrl+F15".into(),
            ..Default::default()
        };
        assert_eq!(
            shadow::keys(&k, &Default::default()).unwrap(),
            vec![17, 126]
        );
    }
    let k = Key {
        action: "record".into(),
        ..Default::default()
    };
    assert_eq!(
        shadow::keys(&k, &serde_json::json!({"RecordToggle":[125]})).unwrap(),
        vec![125]
    );
    assert!(shadow::keys(&k, &serde_json::json!({"RecordToggle":[]})).is_err());
    assert!(shadow::keys(&k, &serde_json::json!({"RecordToggle":[0,1000]})).is_err());
    for a in unique.iter().filter(|a| monitor::supports(a)) {
        assert!(stats::dynamic(a));
    }
}
fn load_lock_gif(ed: &mut Editor, area: media::LockTarget) {
    ed.dirty = false;
    let ctx = Context::default();
    let mut gif = Some(media::demo(6)[4..].to_vec());
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(8) {
        let mut out = ctx.run_ui(Default::default(), |ui| {
            if let Some(bytes) = gif.take() {
                ed.assets.apply(
                    ui,
                    String::new(),
                    assets::Target::Lock(area),
                    bytes,
                    [50, 50, 0],
                );
                ed.pos = (1, 0);
            }
            ed.poll_assets(ui);
        });
        out.textures_delta.clear();
        if !ed.assets.busy() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(ed.dirty, "{}", ed.message);
}

#[test]
fn lock_background_is_global_and_survives_asset_cleanup_and_reload() {
    let mut ed = offline_editor();
    ed.book.add(None);
    let bg = ed.book.backgrounds.entry("0".into()).or_default();
    bg.strip = "clock".into();
    bg.cells.insert(0, "colorff0000".into());
    ed.book.backgrounds.entry("1".into()).or_default().strip = "hidden".into();
    let before = ed.book.backgrounds.clone();
    load_lock_gif(&mut ed, media::LockTarget::Panel);
    assert!(ed.book.backgrounds == before);
    let id = ed.book.lock_image.clone();
    assert!(ed.book.movies[&id].animated());
    ed.book.prune_media();
    let mut loaded: Book =
        serde_json::from_slice(&serde_json::to_vec(&ed.snapshot()).unwrap()).unwrap();
    loaded.prepare_media().unwrap();
    assert_eq!(loaded.lock_image, id);
    let movie = &loaded.movies[&id];
    for pos in [(0, 0), (0, 1), (1, 0)] {
        let view = loaded.background_only(pos);
        assert!(view.animated(pos));
        assert!(view.keys(pos).iter().all(|k| *k == Key::default()));
        assert_eq!(view.visual(pos, 0).layer, Some((id.clone(), 0, 0)));
        let corner = movie.button(0, 0);
        assert_eq!(
            render::display(&view, &view.visual(pos, 0), "", true),
            corner
        );
        let side = media::canvas(&view, pos, &Default::default(), 0);
        assert!(side.pixels().all(|p| p == corner.get_pixel(0, 0)));
    }
    assert_eq!(loaded.visual((0, 0), 5).action, "clock_h");
    loaded.lock_image.clear();
    loaded.prune_media();
    assert!(!loaded.movies.contains_key(&id) && !loaded.images.contains_key(&id));
    assert_eq!(
        loaded.background_only((0, 0)).visual((0, 0), 0).image,
        "colorff0000"
    );
}

#[test]
fn separate_lock_gifs_survive_save_reset_and_panorama_replacement() {
    use media::LockTarget::*;
    let mut ed = offline_editor();
    ed.book.add(None);
    load_lock_gif(&mut ed, Panel);
    let panel = ed.book.lock_image.clone();
    load_lock_gif(&mut ed, Side);
    let side = ed.book.lock_side.clone();
    assert_eq!(ed.book.lock_sources(), [Some(&panel), Some(&side)]);
    load_lock_gif(&mut ed, Buttons);
    let buttons = ed.book.lock_buttons.clone();
    let mut book: Book =
        serde_json::from_slice(&serde_json::to_vec(&ed.snapshot()).unwrap()).unwrap();
    book.prepare_media().unwrap();
    for pos in [(0, 0), (0, 1), (1, 0)] {
        let view = book.background_only(pos);
        assert_eq!(view.movies.len(), 2);
        assert!(view.keys(pos).iter().all(|k| *k == Key::default()));
        let mut key = view.visual(pos, 16);
        assert_eq!(key.layer, Some((buttons.clone(), 16, 0)));
        key.layer.as_mut().unwrap().2 = 1;
        let img = render::display(&view, &key, "", true);
        assert_eq!(img, book.movies[&buttons].button(1, 16));
        let strip = media::canvas(&view, pos, &Default::default(), 2);
        assert_eq!(strip.dimensions(), (85, 406));
        assert_ne!(strip[(0, 0)], img[(0, 0)]);
        assert!(strip.pixels().all(|p| p == &strip[(0, 0)]));
    }
    book.set_lock_image(Buttons, String::new());
    book.prune_media();
    assert_eq!(book.lock_sources(), [Some(&panel), Some(&side)]);
    assert!(!book.images.contains_key(&buttons));
    book.set_lock_image(Panel, panel.clone());
    book.prune_media();
    assert_eq!(book.lock_sources(), [Some(&panel), Some(&panel)]);
    assert!(!book.images.contains_key(&side));
}

#[test]
fn independent_lock_override_preserves_unselected_page_background() {
    use media::LockTarget::*;
    let mut ed = offline_editor();
    ed.book.add(None);
    let bg = ed.book.backgrounds.entry("0".into()).or_default();
    bg.color = [17, 34, 51];
    bg.cells.insert(0, "colorff0000".into());
    bg.cells.insert(11, "color00ff00".into());
    bg.strip = "clock".into();
    let pos = (0, 0);
    load_lock_gif(&mut ed, Buttons);
    let view = ed.book.background_only(pos);
    assert!(view.visual(pos, 0).layer.is_some());
    assert_eq!(view.visual(pos, 5).image, "color112233");
    assert_eq!(view.visual(pos, 11).image, "color00ff00");
    load_lock_gif(&mut ed, Side);
    ed.book.set_lock_image(Buttons, String::new());
    let view = ed.book.background_only(pos);
    assert_eq!(view.visual(pos, 0).image, "colorff0000");
    assert!(view.movie(pos).unwrap().animated());
    assert!(view.visual(pos, 11) == Key::default());
    ed.book.set_lock_image(Side, String::new());
    assert!(ed.book.background_only(pos).movie(pos).is_none());
    assert_eq!(ed.book.visual(pos, 11).action, "clock_m");
}

#[test]
fn lock_panel_previews_static_image_and_keeps_it_after_page_replacement() {
    let mut ed = offline_editor();
    let mut png = std::io::Cursor::new(vec![6, 50, 50, 0]);
    png.set_position(4);
    image::RgbImage::from_pixel(16, 9, image::Rgb([41, 66, 90]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let id = "media-lock".to_string();
    ed.book.lock_image = id.clone();
    ed.book.images.insert(id.clone(), png.into_inner());
    ed.book.prepare_media().unwrap();
    ed.book.backgrounds.entry("0".into()).or_default().image = id.clone();
    ed.book.backgrounds.remove("0");
    ed.book.prune_media();
    assert!(!ed.book.movies[&id].animated());
    let view = ed.book.background_only((0, 1));
    assert_eq!(
        media::canvas(&view, (0, 1), &Default::default(), 0)[(0, 0)].0,
        [41, 66, 90]
    );
    ed.lock_panel.open = true;
    let ctx = Context::default();
    let mut out = ctx.run_ui(Default::default(), |ui| {
        ui.set_width(270.);
        ed.appearance(ui);
    });
    out.textures_delta.clear();
    assert!(out.shapes.iter().any(|s| matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()=="Вернуть фон текущей страницы")));
    assert!(ed.book.backgrounds.is_empty());
}

#[test]
fn icons_async_keep_original_page() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let client = worker::Client::start(microphone::Client::new(tx));
    let mut b = blank();
    b.add(Some(0));
    let mut ed = Editor::with_book(client, b, "offline".into());
    let ctx = Context::default();
    let mut started = false;
    let file = PathBuf::from("src/dashboard/deck/tabler.png");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(8) {
        let _ = ctx
            .run_ui(Default::default(), |ui| {
                if !started {
                    started = true;
                    ed.assets.apply(
                        ui,
                        "0".into(),
                        assets::Target::Icon(0, false, Key::default()),
                        fs::read(&file).unwrap(),
                        [50, 50, 0],
                    );
                    ed.pos = (0, 1);
                }
                ed.poll_assets(ui);
            })
            .textures_delta
            .clear();
        if ed.assets.image.is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10))
    }
    assert!(!ed.book.keys((0, 0))[0].image.is_empty(), "{}", ed.message);
    assert!(ed.book.keys((0, 1))[0].image.is_empty());
}

#[test]
fn audio_and_sound_options_persist() {
    let mut b = blank();
    let k = &mut b.pages.get_mut("0").unwrap()[0];
    k.action = "set".into();
    k.options.input = true;
    k.options.exact = true;
    k.options.communications = true;
    k.value = "old|".into();
    k.outputs[0].name = "USB".into();
    let list = vec![("new".to_owned(), k.outputs[0].clone())];
    assert!(audio::chosen(&list, "old", k, 0).is_none());
    k.options.exact = false;
    assert!(audio::chosen(&list, "old", k, 0).is_some());
    let sp = &mut b.pages.get_mut("0").unwrap()[1];
    sp.action = "soundpadplay".into();
    sp.options.hold = true;
    sp.options.show_name = true;
    sp.options.sound_title = "Test".into();
    let clone: Book = serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap();
    assert!(clone.pages == b.pages);
}

#[test]
fn speaker_mask_drops_turquoise_and_keeps_white_glyph() {
    let mut b = blank();
    let k = &mut b.pages.get_mut("0").unwrap()[0];
    k.action = "soundpadplay".into();
    k.image = "vendor-test".into();
    let mut data = [49, 175, 145].repeat(85 * 85);
    data[0..3].fill(255);
    data[3..6].fill(0);
    b.images.insert("vendor-test".into(), data.clone());
    b.prepare_media().unwrap();
    let mask = &b.masks["vendor-test"];
    assert_eq!(&mask[..4], &[255; 4]);
    assert_eq!(mask[7], 0);
    assert_eq!(mask[11], 0);
    assert_eq!(b.images["vendor-test"], data);
}

#[test]
fn dense_logo_keeps_open_lines_when_recolored() {
    let mut b = blank();
    let blank = image::RgbImage::new(85, 85);
    let mut src = blank.clone();
    for x in 10..76 {
        for y in 10..76 {
            src[(x, y)] = if (35..40).contains(&x) {
                image::Rgb([120, 110, 130])
            } else {
                image::Rgb([255; 3])
            };
        }
    }
    let mask = neon::isolate(&src, &blank);
    b.masks
        .insert("vendor-test".into(), Arc::new(mask.into_raw()));
    let k = Key {
        image: "clear:vendor-test".into(),
        icon_color: Some([0, 255, 0]),
        underlay: "colorffffff".into(),
        ..Default::default()
    };
    let tile = render::tile(&b, &k, "");
    assert_eq!(tile[(34, 40)].0, [0, 255, 0]);
    assert_eq!(tile[(37, 40)].0, [255; 3]);
    assert_eq!(tile[(35, 40)].0, [85; 3]);
}

#[test]
fn open_picker_and_cancel_removal_without_mutating_book() {
    let mut e = offline_editor();
    let ctx = Context::default();
    configure_theme(&ctx);
    let render = |e: &mut Editor, events| {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1104., 850.))),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            e.show(ui);
        });
        out.textures_delta.clear();
        out.shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let escape = || {
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }]
    };
    let before = serde_json::to_vec(&e.book.pages).unwrap();
    e.colors = Some(colors::Picker::new(e.pos));
    render(&mut e, vec![]);
    let labels = render(&mut e, vec![]);
    assert!(labels.iter().any(|s| s == "Весь профиль"));
    render(&mut e, escape());
    assert!(e.colors.is_none());
    e.removal = Some(removal::Pending::for_test(e.pos));
    render(&mut e, vec![]);
    let labels = render(&mut e, vec![]);
    assert!(labels.iter().any(|s| s == "Удалить страницу?"));
    render(&mut e, escape());
    assert!(e.removal.is_none());
    assert_eq!(serde_json::to_vec(&e.book.pages).unwrap(), before);
    assert!(!e.dirty);
}
