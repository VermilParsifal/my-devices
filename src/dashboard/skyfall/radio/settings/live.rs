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
// Apply each changed band immediately. Prioritise the new key, then
// service the oldest dirty band. A split RGB triple can span two pages.
fn choose(dirty: &[Packet], key: Option<usize>, ages: &[Instant; 7]) -> usize {
    let oldest = || (0..7).min_by_key(|i| ages[*i]).unwrap();
    let preferred = key.map(|i| (i * 3 + 1) / 56);
    dirty
        .iter()
        .map(|p| p[2] as usize)
        .min_by_key(|&i| (Some(i) != preferred, ages[i]))
        .unwrap_or_else(oldest)
}
pub(super) fn play(
    l: &Link,
    fx: &mut Effects,
    monitor: &Monitor,
    points: &[Point; 126],
    stop: &Receiver<()>,
) -> Res<()> {
    if !fx.valid() {
        return Err("Проверь настройки эффекта.");
    }
    let mut inputs: Vec<_> = keys()
        .filter_map(|h| Some((vk(h)?, pixel(h), false)))
        .collect();
    let mut hits = Pulses::default();
    let clock = Instant::now();
    let mut activity = clock;
    let mut paused = false;
    let mut last = None;

    let mut ages = [clock; 7];
    let mut priority = None;
    let mut pending_since = None;
    let mut epoch = crate::session::lighting_epoch();
    let mut idle = fx.render(points, 0., &Pulses::default());
    let mut sent = clock;
    #[cfg(test)]
    let mut pulse = 0;
    #[cfg(test)]
    let mut sends = 0;
    'frames: loop {
        if !matches!(stop.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)) {
            return Ok(());
        }
        if epoch != crate::session::lighting_epoch() || crate::session::locked(epoch) {
            epoch = crate::session::lighting_epoch();
            last = None;
            priority = None;
            pending_since = None;
            hits.clear();
            if let Ok(mut view) = monitor.lock() {
                view.frame = None;
                view.latency_ms = None;
            }
            thread::sleep(Duration::from_millis(60));
            continue;
        }
        let (edit, timeout) = monitor
            .lock()
            .map(|mut v| (v.edit.take(), v.timeout))
            .unwrap_or_default();
        if let Some(next) = edit {
            activity = Instant::now();
            if !next.valid() {
                return Err("Проверь настройки эффекта.");
            }
            if next.kind != fx.kind
                || next.style().source != fx.style().source
                || next.style().colors != fx.style().colors
            {
                hits.clear();
                priority = None;
                last = None;
            }
            *fx = next;
            idle = fx.render(points, 0., &Pulses::default());
        }
        let mut sample =
            |hits: &mut Pulses, priority: &mut Option<usize>, activity: &mut Instant| {
                if crate::session::lighting_epoch() != epoch {
                    return;
                }
                let now = clock.elapsed().as_secs_f64();
                hits.expire(fx, now);
                #[cfg(test)]
                if std::env::var_os("SKY_TEST_BANDS").is_some() {
                    if now > 0.5 + pulse as f64 * 0.61 {
                        pulse += 1;
                        hits.push(fx, pixel(10), now);
                        *priority = Some(pixel(10));
                    }
                    return;
                }
                for (key, pos, held) in &mut inputs {
                    let down = unsafe { GetAsyncKeyState(*key) } < 0;
                    if down {
                        *activity = Instant::now();
                    }
                    if fx.kind != Kind::Breath && down && !*held {
                        hits.push(fx, *pos, now);
                        *priority = Some(*pos);
                    }
                    *held = down;
                }
            };
        sample(&mut hits, &mut priority, &mut activity);
        let inactive =
            activity.elapsed() >= Duration::from_secs(timeout.unwrap_or(180).max(1) as u64);
        if paused != inactive {
            paused = inactive;
            last = None;
            pending_since = None;
            if let Ok(mut view) = monitor.lock() {
                view.paused = paused;
                view.frame = None;
                view.latency_ms = None;
            }
        }
        if paused {
            // No LED packets or readiness polling. Normal tray polling remains.
            thread::sleep(Duration::from_millis(12));
            continue;
        }
        // Wait before rendering: do not queue an animation computed while
        // the previous packet was still in flight.
        if hits.items.is_empty()
            && fx.kind != Kind::Breath
            && last.is_some()
            && (hits
                .base
                .map_or_else(|| last.as_ref() == Some(&idle), |c| last == Some([fx.dim(c); 126])))
            && sent.elapsed() < Duration::from_millis(110)
        {
            thread::sleep(Duration::from_millis(2));
            continue;
        }

        let mut frame;
        loop {
            if !matches!(stop.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)) {
                return Ok(());
            }
            sample(&mut hits, &mut priority, &mut activity);
            if crate::session::lighting_epoch() != epoch {
                continue 'frames;
            }
            let Ok(_lock) = BUS.try_lock() else {
                thread::sleep(Duration::from_millis(2));
                continue;
            };
            if !l.wired {
                let s = exchange(&l.file, &[247], true, 0, 0).ok_or(ERR)?;
                let level = battery(&s).ok_or(ERR)?;
                if let Ok(mut cache) = LIVE_LEVEL.lock() {
                    *cache = Some((Instant::now(), level));
                }
                if s[0] != 0 || s[5] != 1 {
                    drop(_lock);
                    if pending_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(2)
                    {
                        return Err(ERR);
                    }
                    thread::sleep(Duration::from_millis(if s[0] != 0 { 15 } else { 2 }));
                    continue;
                }
            }
            pending_since = None;
            if sent.elapsed() > Duration::from_millis(350) {
                last = None;
            }
            let now = clock.elapsed().as_secs_f64();
            // The first shadow sample would otherwise round down to black.
            let ahead = if priority.is_some() && fx.kind == Kind::Shadow {
                0.018
            } else {
                0.
            };
            frame = fx.render(points, now + ahead, &hits);
            if l.wired {
                // USB has no receiver handshake. Commit once per frame.
                let mut pages = chunks(&frame, last.as_ref());
                if pages.is_empty() {
                    if sent.elapsed() < Duration::from_millis(110) {
                        drop(_lock);
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    pages.push(chunks(&frame, None).pop().unwrap());
                }
                for p in pages {
                    if crate::session::lighting_epoch() != epoch {
                        last = None;
                        continue 'frames;
                    }
                    exchange(&l.file, &p, false, 1, 0).ok_or(ERR)?;
                }
                if priority.take().is_some()
                    && let Some((_, start, _)) = hits.items.last()
                    && let Ok(mut view) = monitor.lock()
                {
                    view.latency_ms = Some((clock.elapsed().as_secs_f64() - start) * 1000.);
                }
            } else if last.is_none() || fx.kind == Kind::Breath {
                // Initialise all pages together. Breathing must be phase-locked.

                let pages = chunks(&frame, None);
                for p in pages {
                    if crate::session::lighting_epoch() != epoch {
                        continue 'frames;
                    }
                    if p[2] != 0 {
                        let start = Instant::now();
                        loop {
                            if !matches!(stop.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty))
                            {
                                return Ok(());
                            }
                            if crate::session::lighting_epoch() != epoch {
                                continue 'frames;
                            }
                            sample(&mut hits, &mut priority, &mut activity);
                            thread::sleep(Duration::from_millis(2));
                            let st = exchange(&l.file, &[247], true, 0, 0).ok_or(ERR)?;
                            battery(&st).ok_or(ERR)?;
                            if st[0] == 0 && st[5] == 1 {
                                break;
                            }
                            if start.elapsed() > Duration::from_secs(2) {
                                return Err(ERR);
                            }
                        }
                    }
                    exchange(&l.file, &p, false, 0, 0).ok_or(ERR)?;
                }
                ages.fill(Instant::now());
            } else {
                let old = last.as_ref().unwrap();
                let dirty = chunks(&frame, Some(old));
                let key = priority.take();
                if dirty.is_empty() && sent.elapsed() < Duration::from_millis(110) {
                    drop(_lock);
                    thread::sleep(Duration::from_millis(3));
                    continue 'frames;
                }
                let page = choose(&dirty, key, &ages);
                let start = page * 56;
                let end = (start + 56).min(378);
                let mut next = *old;
                next.as_flattened_mut()[start..end]
                    .copy_from_slice(&frame.as_flattened()[start..end]);
                let p = packet(
                    &[15, 1, page as u8, 56, 1],
                    &frame.as_flattened()[start..end],
                );
                if crate::session::lighting_epoch() != epoch {
                    continue 'frames;
                }
                exchange(&l.file, &p, false, 0, 0).ok_or(ERR)?;
                #[cfg(test)]
                {
                    sends += 1;
                }
                if let Some(i) = key
                    && (i * 3 + 1) / 56 == page
                    && next[i] != old[i]
                    && let Some((_, start, _)) = hits.items.last()
                {
                    let ms = (clock.elapsed().as_secs_f64() - start) * 1000.;
                    if let Ok(mut view) = monitor.lock() {
                        view.latency_ms = Some(ms);
                    }
                    #[cfg(test)]
                    println!("pulse {pulse} ms {ms:.2} updates {sends} at {now:.3}");
                }
                ages[page] = Instant::now();
                frame = next;
            }
            break;
        }

        if let Ok(mut view) = monitor.lock() {
            view.frame = Some(frame);
        }
        last = Some(frame);
        sent = Instant::now();
        if l.wired {
            thread::sleep(Duration::from_millis(8));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn key_priority_and_round_robin() {
        let now = Instant::now();
        let mut ages = [now; 7];
        ages[2] = now - Duration::from_millis(10);
        let all = chunks(&[[12; 3]; 126], None);
        assert_eq!(choose(&all, Some(pixel(10)), &ages), 3);
        assert_eq!(choose(&all, None, &ages), 2);
        assert_eq!(choose(&[], None, &ages), 2);
    }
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
