use super::super::super::layout::{index, standard};
use super::*;
use crate::encoder;
type Bind = [u8; 4];
const MAP: [Bind; 3] = [[0, 0, 109, 0], [0, 0, 110, 0], [0, 0, 111, 0]];
fn positions() -> [usize; 3] {
    [152, 153, 154].map(index)
}
fn active(l: &Link) -> Res<()> {
    if l.simple(132)?[1] != 0 || l.simple(132)?[1] != 0 {
        return Err("Выбери аппаратный профиль 1. Запись отменена.");
    }
    Ok(())
}
fn check(map: &[Bind], install: bool) -> Res<[Bind; 3]> {
    let pos = positions();
    let original = pos.map(|i| standard(0, i));
    for (i, &v) in map.iter().enumerate() {
        if let Some(k) = pos.iter().position(|&j| j == i) {
            if v != original[k] && v != MAP[k] {
                return Err("Обнаружено стороннее назначение энкодера. Запись отменена.");
            }
        } else if install && v[0] == 0 && (109..=111).contains(&v[2]) {
            return Err("F18–F20 уже используются в профиле 1.");
        }
    }
    Ok(original)
}
pub(super) fn apply(l: &Link, install: bool) -> Res<Output> {
    active(l)?;
    let before = l.layer(0)?;
    let pos = positions();
    let defaults = check(&before, install)?;
    let target = if install { MAP } else { defaults };
    if install {
        encoder::check_hotkeys()?;
        for layer in 1..5 {
            if l.layer(layer)?
                .iter()
                .any(|v| v[0] == 0 && (109..=111).contains(&v[2]))
            {
                return Err("F18–F20 используются в другом слое.");
            }
        }
    }
    write_group(
        l,
        before,
        &pos,
        &defaults,
        &target,
        "encoder-original-v104.json",
        install,
        encoder::enable,
    )
}

const M_KEYS: [Bind; 2] = [[0, 0, 112, 0], [0, 0, 113, 0]];
pub(super) fn m_keys(l: &Link, install: bool) -> Res<Output> {
    active(l)?;
    let pos = [index(150), index(151)];
    let defaults = pos.map(|i| standard(0, i));
    let before = l.layer(0)?;
    let target = if install { M_KEYS } else { defaults };
    for (k, i) in pos.iter().copied().enumerate() {
        if before[i] != defaults[k] && before[i] != M_KEYS[k] {
            return Err("На M1 или M2 уже есть другое назначение. Запись отменена.");
        }
    }
    if install {
        encoder::check_mic_key()?;
        for layer in 0..5 {
            let map = if layer == 0 {
                before.clone()
            } else {
                l.layer(layer)?
            };
            for (i, v) in map.iter().enumerate() {
                if layer == 0 && pos.contains(&i) {
                    continue;
                }
                if matches!(v[0], 0 | 24) && v[1..].iter().any(|b| matches!(b, 112 | 113)) {
                    return Err("F21 или F22 уже назначена в другом месте.");
                }
            }
        }
    }
    write_group(
        l,
        before,
        &pos,
        &defaults,
        &target,
        "m1-m2-original-v104.json",
        install,
        encoder::enable_mic,
    )
}

// Only verified factory assignments are accepted as the initial backup.
fn write_group(
    l: &Link,
    before: Vec<Bind>,
    pos: &[usize],
    defaults: &[Bind],
    target: &[Bind],
    filename: &str,
    install: bool,
    enable: fn(bool) -> Res<()>,
) -> Res<Output> {
    let path = encoder::dir().join(filename);
    let original = serde_json::json!({"model":3057,"version":104,"profile":0,"positions":pos,"bindings":defaults});
    if !path.exists() && install && pos.iter().map(|&i| before[i]).eq(defaults.iter().copied()) {
        encoder::save(&path, &original)?;
    }
    if std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        != Some(original)
    {
        return Err("Нет проверенной копии исходных назначений.");
    }
    let mut expected = before.clone();
    let result = (|| {
        for (k, i) in pos.iter().copied().enumerate() {
            if before[i] == target[k] {
                continue;
            }
            active(l)?;
            let page = l.key_block(0, (i / 16) as u8)?;
            let offset = i / 16 * 16;
            if page != expected[offset..offset + 16].as_flattened() {
                return Err("Слой изменился во время настройки.");
            }
            l.bind(0, i as u8, target[k])?;
            expected[i] = target[k];
        }
        active(l)?;
        if l.layer(0)? != expected {
            return Err("Не совпала проверка профиля 1.");
        }
        enable(install)?;
        Ok(())
    })();
    if let Err(e) = result {
        for (k, i) in pos.iter().copied().enumerate().rev() {
            if before[i] == target[k] {
                continue;
            }
            active(l)?;
            let page = l.key_block(0, (i / 16) as u8)?;
            let x = i % 16 * 4;
            if page[x..x + 4] == target[k] {
                l.bind(0, i as u8, before[i])?;
            }
        }
        if l.layer(0)? != before {
            return Err("Проверь профиль 1 и восстанови назначения из копии.");
        }
        return Err(e);
    }
    Ok(Output::Keys(0, expected))
}

#[test]
fn encoder_guard() {
    let mut map = (0..128).map(|i| standard(0, i)).collect::<Vec<_>>();
    assert_eq!(
        check(&map, true).unwrap(),
        [[3, 0, 234, 0], [3, 0, 226, 0], [3, 0, 233, 0]]
    );
    map[0] = MAP[2];
    assert!(check(&map, true).is_err());
    map[positions()[1]] = [0; 4];
    assert!(check(&map, false).is_err());
}
#[test]
#[ignore = "physical Skyfall, explicit operation required"]
fn physical_encoder() {
    let op = std::env::var("SKYFALL_ENCODER").unwrap();
    let l = checked_link().unwrap();
    let p = l.simple(132).unwrap()[1];
    println!("3057 v104 profile index {p}");
    active(&l).unwrap();
    let pos = positions();
    let snapshot = |n| l.layer(n).unwrap();
    let orig = snapshot(0);
    println!(
        "positions {pos:?}, before {:?}, free {:?}",
        pos.map(|i| orig[i]),
        encoder::check_hotkeys()
    );
    check(&orig, true).unwrap();
    let other = [snapshot(1), snapshot(2)];
    if op == "install" {
        apply(&l, true).unwrap();
        let new = snapshot(0);
        assert_eq!(pos.map(|i| new[i]), MAP);
        assert!((0..128).all(|i| pos.contains(&i) || orig[i] == new[i]));
        assert_eq!(other, [snapshot(1), snapshot(2)]);
        println!(
            "verified {:?}, other keys and profiles unchanged",
            pos.map(|i| new[i])
        );
    }
}

#[test]
#[ignore = "physical Skyfall, explicit M1/M2 operation required"]
fn physical_m_keys() {
    let op = std::env::var("SKYFALL_M_KEYS").unwrap();
    let l = checked_link().unwrap();
    active(&l).unwrap();
    let pos = [index(150), index(151)];
    let orig = l.layer(0).unwrap();
    let other = [l.layer(1).unwrap(), l.layer(2).unwrap()];
    println!(
        "3057 v104 profile 0 positions {pos:?}, before {:?}, encoder {:?}",
        pos.map(|i| orig[i]),
        positions().map(|i| orig[i])
    );
    if op == "install" {
        m_keys(&l, true).unwrap();
        let new = l.layer(0).unwrap();
        assert_eq!(pos.map(|i| new[i]), M_KEYS);
        assert!((0..128).all(|i| pos.contains(&i) || orig[i] == new[i]));
        assert_eq!(other, [l.layer(1).unwrap(), l.layer(2).unwrap()]);
        active(&l).unwrap();
        super::super::super::studio::remember_keys(&new);
        println!(
            "verified {:?}, all 126 other keys and profiles 2/3 unchanged",
            pos.map(|i| new[i])
        );
    }
}
