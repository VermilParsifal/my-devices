use super::*;
use std::sync::{
    Arc, Mutex,
    mpsc::{self, Receiver, Sender},
};
use std::{io, thread};
type Tiles = [Vec<u8>; 18];
#[derive(Default, Clone)]
pub struct Status {
    pub info: String,
    pub notice: String,
    pub pos: Pos,
    pub pressed: Option<usize>,
    pub tested: u16,
    pub asleep: bool,
    pub values: [String; 18],
    pub packets: u64,
    pub last_ms: f32,
}
pub enum Request {
    Shutdown,
    Apply(Arc<Book>, Pos),
    Stop,
    Page(Pos),
    Light(u8),
    Sleep(bool),
    Test(bool),
    Refresh,
}
pub struct Client {
    pub tx: Sender<Request>,
    pub status: Arc<Mutex<Status>>,
    done: Receiver<()>,
}
impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.tx.send(Request::Shutdown);
        let _ = self.done.recv_timeout(Duration::from_millis(150));
    }
}
impl Client {
    pub fn start(mic: microphone::Client) -> Self {
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(Mutex::new(Status::default()));
        let out = status.clone();
        let (finish, done) = mpsc::channel::<()>();
        thread::spawn(move || {
            let _completion = finish;
            let mut w = Runtime {
                out,
                book: None,
                pos: (0, 0),
                test: false,
                mic,
                cache: Default::default(),
                light: 70,
            };
            loop {
                if w.book.is_none() {
                    let Ok(r) = rx.recv() else { return };
                    if matches!(r, Request::Shutdown) {
                        return;
                    }
                    w.apply(r);
                    continue;
                }
                let err = match w.connected(&rx) {
                    Ok(false) => return,
                    Ok(true) => continue,
                    Err(e) => e,
                };
                w.out.lock().unwrap().info = format!("Ожидание AKP153R · {err}");
                match rx.recv_timeout(Duration::from_secs(2)) {
                    Ok(Request::Shutdown) => return,
                    Ok(r) => w.apply(r),
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    _ => {}
                }
            }
        });
        Self { tx, status, done }
    }
}
struct Runtime {
    out: Arc<Mutex<Status>>,
    book: Option<Arc<Book>>,
    pos: Pos,
    test: bool,
    mic: microphone::Client,
    cache: std::collections::HashMap<Pos, Tiles>,
    light: u8,
}
impl Runtime {
    fn apply(&mut self, r: Request) {
        match r {
            Request::Apply(b, pos) => {
                self.light = b.brightness;
                self.book = Some(b);
                self.pos = pos;
                self.cache.clear();
            }
            Request::Stop => {
                self.book = None;
                self.cache.clear();
                self.test = false;
                *self.out.lock().unwrap() = Status::default();
            }
            Request::Page(pos) => {
                if self
                    .book
                    .as_ref()
                    .and_then(|b| b.profiles.get(pos.0))
                    .is_some_and(|p| pos.1 < p.pages.len())
                {
                    self.pos = pos
                }
            }
            Request::Test(t) => {
                self.test = t;
                let mut s = self.out.lock().unwrap();
                s.tested = 0;
                s.pressed = None;
            }
            Request::Light(n) => self.light = n.clamp(1, 100),
            _ => {}
        }
    }
    fn connected(&mut self, rx: &Receiver<Request>) -> io::Result<bool> {
        let mut pad = hid::Pad::connect()?;
        let version = pad.firmware();
        self.out.lock().unwrap().info = format!("Подключён · {version}");
        let mut dirty = true;
        let mut sent: Tiles = Default::default();
        let mut prev_light = 0;
        let mut stats = stats::Stats::default();
        let mut last_input = Instant::now();
        let mut alive = Instant::now();
        let mut tick = Instant::now();
        let mut asleep = false;
        let mut pending = None;
        loop {
            let mut sleep = asleep;
            loop {
                match pending.take().map(Ok).unwrap_or_else(|| rx.try_recv()) {
                    Ok(Request::Shutdown) => {
                        let _ = pad.cmd(b"HAN");
                        return Ok(false);
                    }
                    Ok(r) => {
                        match r {
                            Request::Sleep(state) => sleep = state,
                            Request::Refresh => {
                                sent = Default::default();
                                dirty = true;
                                sleep = false;
                                prev_light = 0;
                            }
                            Request::Apply(..) | Request::Page(..) | Request::Test(_) => {
                                dirty = true;
                                sleep = false
                            }
                            Request::Light(_) => sleep = false,
                            _ => {}
                        }
                        last_input = Instant::now();
                        self.apply(r);
                        if self.book.is_none() {
                            let _ = pad.cmd(b"HAN");
                            return Ok(true);
                        }
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        let _ = pad.cmd(b"HAN");
                        return Ok(false);
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            let book = self.book.as_ref().unwrap();
            let keys = book.keys(self.pos);
            if book.sleep_min > 0
                && last_input.elapsed().as_secs() >= u64::from(book.sleep_min) * 60
            {
                sleep = true
            }
            if asleep != sleep {
                asleep = sleep;
                if asleep {
                    pad.cmd(b"HAN")?;
                    stats = Default::default();
                } else {
                    pad.cmd(b"DIS")?;
                    dirty = true;
                    prev_light = 0;
                    sent = Default::default()
                }
            }
            self.out.lock().unwrap().asleep = asleep;
            if !asleep {
                if alive.elapsed().as_secs() >= 8 {
                    pad.cmd(b"CONNECT")?;
                    alive = Instant::now()
                }
                if self.light != prev_light {
                    pad.cmd(&[b'L', b'I', b'G', 0, 0, self.light])?;
                    prev_light = self.light;
                }
                if dirty || tick.elapsed() >= Duration::from_secs(1) {
                    let start = Instant::now();
                    if dirty {
                        stats = if self.test {
                            Default::default()
                        } else {
                            stats::Stats::new(keys)
                        };
                        if self.cache.len() > 32 {
                            self.cache.clear()
                        }
                    }
                    stats.sample();
                    let mut values: [String; 18] = Default::default();
                    let mut count = 0;
                    let cache = self.cache.entry(self.pos).or_default();
                    let prev = self.out.lock().unwrap().values.clone();
                    for (i, k) in keys.iter().enumerate() {
                        let dynamic = stats::dynamic(&k.action);
                        if !self.test && dynamic {
                            values[i] = stats.value(&k.action, &self.mic)
                        }
                        if !dirty && (!dynamic || prev[i] == values[i]) {
                            continue;
                        }
                        if self.test {
                            let fake = Key {
                                title: test_label(i),
                                ..Default::default()
                            };
                            sent[i] = render::encode(&render::tile(book, &fake, ""));
                        } else {
                            if cache[i].is_empty() || dynamic {
                                cache[i] = render::encode(&render::tile(book, k, &values[i]))
                            }
                            if sent[i] == cache[i] {
                                continue;
                            }
                            sent[i].clone_from(&cache[i]);
                        }
                        pad.draw(i, &sent[i])?;
                        count += 1 + sent[i].len().div_ceil(512) as u64;
                    }
                    if count != 0 {
                        pad.cmd(b"STP")?;
                    }
                    let mut s = self.out.lock().unwrap();
                    s.pos = self.pos;
                    s.values = values;
                    if count != 0 {
                        s.packets += count + 1;
                        s.last_ms = start.elapsed().as_secs_f32() * 1000.;
                    }
                    tick = Instant::now();
                    dirty = false;
                }
            }
            if let Some(i) = pad.read()? {
                // Do not dispatch a stale binding while entering test mode or stopping.
                if let Ok(r) = rx.try_recv() {
                    let invalidate = matches!(
                        r,
                        Request::Shutdown
                            | Request::Stop
                            | Request::Test(_)
                            | Request::Apply(..)
                            | Request::Page(_)
                            | Request::Sleep(_)
                    );
                    pending = Some(r);
                    if invalidate {
                        continue;
                    }
                }
                last_input = Instant::now();
                if asleep {
                    pad.cmd(b"DIS")?;
                    dirty = true;
                    asleep = false;
                    prev_light = 0;
                    sent = Default::default();
                    continue;
                }
                {
                    let mut s = self.out.lock().unwrap();
                    s.pressed = Some(i);
                    if self.test {
                        s.tested |= 1 << (i / 6 * 5 + i % 6);
                    }
                    s.notice.clear();
                }
                if self.test {
                    continue;
                }
                let k = &keys[i];
                if let Some(pos) = book.navigate(self.pos, k) {
                    self.pos = pos;
                    dirty = true;
                } else if k.action == "sleep" {
                    pad.cmd(b"HAN")?;
                    asleep = true;
                    stats = Default::default()
                } else if k.action == "brightness" {
                    self.light = k.value.parse::<u8>().unwrap_or(70).clamp(1, 100)
                } else if let Err(e) = actions::run(k, &self.mic) {
                    self.out.lock().unwrap().notice = e;
                }
            }
        }
    }
}
