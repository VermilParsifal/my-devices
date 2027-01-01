use super::super::super::waves::*;
use super::*;
use std::{sync::mpsc::Receiver, time::Instant};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

// Windows logical keys only. The receiver consumes Fn and lighting buttons.
fn vk(h: u8) -> Option<i32> {
    Some(match h {
        4..=29 => h + 61,
        30..=38 => h + 19,
        39 => 48,
        40 => 13,
        41 => 27,
        42 => 8,
        43 => 9,
        44 => 32,
        45..=56 => [189, 187, 219, 221, 220, 226, 186, 222, 192, 188, 190, 191][(h - 45) as usize],
        57 => 20,
        58..=69 => h + 54,
        70..=87 => [
            44, 145, 19, 45, 36, 33, 46, 35, 34, 39, 37, 40, 38, 144, 111, 106, 109, 107,
        ][(h - 70) as usize],
        88 => 13,
        89..=97 => h + 8,
        98 => 96,
        99 => 110,
        224..=230 => [162, 160, 164, 91, 163, 161, 165][(h - 224) as usize],
        _ => return None,
    } as i32)
}
fn chunks(frame: &Frame, last: Option<&Frame>) -> Vec<Packet> {
    let mut result = Vec::new();
    for (page, bytes) in frame.as_flattened().chunks(56).enumerate() {
        let start = page * 56;
        if last.is_some_and(|old| &old.as_flattened()[start..start + bytes.len()] == bytes) {
            continue;
        }
        result.push(packet(&[15, 1, page as u8, 56], bytes));
    }
    // Commit the last dirty page even if page 6 did not change.
    if let Some(end) = result.last_mut() {
        end[4] = 1;
        check(end);
    }
    result
}
pub(super) fn play(
    l: &Link,
    fx: Effects,
    monitor: Monitor,
    points: [Point; 126],
    stop: Receiver<()>,
) -> Res<()> {
    if !fx.valid() {
        return Err("Проверь настройки эффекта.");
    }
    let mut inputs: Vec<_> = keys()
        .filter_map(|h| Some((vk(h)?, pixel(h), false)))
        .collect();
    let mut hits = Vec::new();
    let clock = Instant::now();
    let mut last = None;
    let mut refreshed = clock;
    let mut epoch = crate::session::generation();
    let mut sent = clock;
    'frames: loop {
        if !matches!(stop.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)) {
            return Ok(());
        }
        if epoch != crate::session::generation() || crate::session::locked(epoch) {
            epoch = crate::session::generation();
            last = None;
            hits.clear();
            if let Ok(mut view) = monitor.lock() {
                *view = None;
            }
            thread::sleep(Duration::from_millis(60));
            continue;
        }
        let mut sample = |hits: &mut Vec<(usize, f64)>| {
            if fx.kind == Kind::Breath || crate::session::generation() != epoch {
                return;
            }
            let now = clock.elapsed().as_secs_f64();
            hits.retain(|&(_, start)| now - start < fx.lifetime() as f64);
            for (key, pos, held) in &mut inputs {
                let down = unsafe { GetAsyncKeyState(*key) } < 0;
                if down && !*held {
                    if hits.len() >= 128 {
                        hits.remove(0);
                    }
                    hits.push((*pos, now));
                }
                *held = down;
            }
        };
        sample(&mut hits);
        let frame = fx.render(&points, clock.elapsed().as_secs_f64(), &hits);
        let full = refreshed.elapsed() >= Duration::from_secs(2) || last.is_none();
        let mut packets = chunks(&frame, if full { None } else { last.as_ref() });
        if packets.is_empty() {
            if sent.elapsed() < Duration::from_millis(120) {
                thread::sleep(Duration::from_millis(6));
                continue;
            }
            packets.push(packet(&[15, 1, 0, 56, 1], &frame.as_flattened()[..56]));
        }
        for p in packets {
            let wait = Instant::now();
            loop {
                if !matches!(stop.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)) {
                    return Ok(());
                }
                sample(&mut hits);
                if crate::session::generation() != epoch {
                    continue 'frames;
                }
                if wait.elapsed() > Duration::from_secs(2) {
                    return Err("Нет связи для эффекта. Разбуди клавиатуру и запусти снова.");
                }
                let Ok(_lock) = BUS.try_lock() else {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                };
                let s = exchange(&l.0, &[247], true, 1, 1).ok_or(ERR)?;
                battery(&s).ok_or(ERR)?;
                if s[0] != 0 {
                    return Err("Приёмник занят. Закрой SyncHUB.");
                }
                if s[5] == 1 {
                    if crate::session::generation() != epoch {
                        continue 'frames;
                    }
                    exchange(&l.0, &p, false, 1, 1).ok_or(ERR)?;
                    break;
                }
            }
        }
        if full {
            refreshed = Instant::now();
        }
        if let Ok(mut view) = monitor.lock() {
            *view = Some(frame);
        }
        last = Some(frame);
        sent = Instant::now();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn last_dirty_commits() {
        let old = [[0; 3]; 126];
        let mut f = old;
        assert_eq!(chunks(&old, None).len(), 7);
        assert!(chunks(&old, Some(&old)).is_empty());
        f[18] = [1, 2, 3];
        let p = chunks(&f, Some(&old));
        assert_eq!(p.len(), 2);
        assert_eq!(p[0][4], 0);
        assert_eq!(p[1][4], 1);
        assert_eq!(&p[0][62..], &[1, 2]);
        assert_eq!(p[1][8], 3);
        for part in p {
            assert_eq!(part[..8].iter().copied().fold(0u8, u8::wrapping_add), 255);
        }
    }
}
