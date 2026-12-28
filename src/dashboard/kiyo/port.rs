use super::*;
use std::sync::mpsc;
unsafe extern "C" {
    fn kiyo_port(out: *mut u16, capacity: u32) -> i32;
    fn kiyo_sync_port(expected: *const u16) -> i32;
}

pub(in crate::dashboard) fn current_path() -> Option<String> {
    let mut buf = [0u16; 1024];
    if unsafe { kiyo_port(buf.as_mut_ptr(), buf.len() as u32) } != 0 {
        return None;
    }
    Some(String::from_utf16_lossy(
        &buf[..buf.iter().position(|&b| b == 0)?],
    ))
}

#[derive(Debug)]
pub(super) enum Update {
    Changing,
    Absent,
    Ready(i32),
}
#[derive(Default)]
struct Arrival {
    path: Vec<u16>,
    settled: bool,
}
impl Arrival {
    fn observe(&mut self, path: Vec<u16>) -> bool {
        if self.path != path {
            self.path = path;
            self.settled = false;
            return false;
        }
        if self.path.is_empty() || self.settled {
            return false;
        }
        self.settled = true;
        true
    }
}

pub(super) fn watch(ctx: Context) -> Receiver<Update> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let send = |event| {
            let sent = tx.send(event).is_ok();
            ctx.request_repaint();
            sent
        };
        let mut arrival = Arrival::default();
        let mut previous = None;
        let mut tries = 0;
        loop {
            let mut buf = [0u16; 1024];
            let hr = unsafe { kiyo_port(buf.as_mut_ptr(), buf.len() as u32) };
            let path = if hr == 0 {
                buf[..=buf.iter().position(|&c| c == 0).unwrap()].to_vec()
            } else {
                Vec::new()
            };
            if previous != Some(hr) || arrival.path != path {
                previous = Some(hr);
                tries = 0;
                if !send(match hr {
                    0 => Update::Changing,
                    1 => Update::Absent,
                    _ => Update::Ready(hr),
                }) {
                    break;
                }
            }
            if arrival.observe(path) {
                let result = unsafe { kiyo_sync_port(arrival.path.as_ptr()) };
                if result < 0 && tries < 3 {
                    tries += 1;
                    arrival.settled = false;
                } else if !send(Update::Ready(result)) {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(if arrival.settled || hr != 0 {
                2000
            } else {
                850
            }));
        }
    });
    rx
}
#[test]
fn rebind_only_after_stable_arrival() {
    let mut a = Arrival::default();
    let actions = [1, 1, 1, 2, 2, 2, 0, 2, 2, 2]
        .into_iter()
        .filter(|&p| a.observe(if p == 0 { vec![] } else { vec![p] }))
        .collect::<Vec<_>>();
    assert_eq!(actions, [1, 2, 2]);
}

#[test]
#[ignore = "requires installed Virtual Kiyo on an already bound port"]
fn live_rebind() {
    let rx = watch(Context::default());
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(4)),
        Ok(Update::Changing)
    ));
    let result = rx.recv_timeout(Duration::from_secs(12));
    assert!(matches!(result, Ok(Update::Ready(0))), "{result:?}");
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(3)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
}
