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
    pub continuous: bool,
    pub notice: String,
    pub pos: Pos,
    pub navigation: u64,
    pub pressed: Option<usize>,
    pub holding: Option<usize>,
    pub tested: u16,
    pub values: [String; 18],
    pub packets: u64,
    pub last_ms: f32,
}
pub enum Request {
    Shutdown,
    Apply(Arc<Book>, Pos),
    Page(Pos),
    Light(u8),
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
        let _ = self.done.recv_timeout(Duration::from_millis(1200));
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
                    Ok(()) => return,
                    Err(e) => e,
                };
                w.out.lock().unwrap().holding = None;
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
                // Images are immutable by id during editing. Keep unmodified
                // tiles when a single binding changes, even in a live draft.
                if let Some(old) = &self.book {
                    self.cache.retain(|&position, tiles| {
                        let Some(pr) = b.profiles.get(position.0) else {
                            return false;
                        };
                        if position.1 >= pr.pages.len() {
                            return false;
                        }
                        for (i, tile) in tiles.iter_mut().enumerate() {
                            if old.visual(position, i) != b.visual(position, i) {
                                tile.clear();
                            }
                        }
                        true
                    });
                }
                self.book = Some(b);
                self.pos = pos;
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
    fn connected(&mut self, rx: &Receiver<Request>) -> io::Result<()> {
        let mut pad = hid::Pad::connect()?;
        let custom = pad.osd.is_some();
        self.cache.clear();
        let mut was_joined = false;
        let version = pad.firmware();
        let dra = !custom && version == "V2.293S.00.003";
        let mut strip = Vec::new();
        {
            let mut status = self.out.lock().unwrap();
            status.info = format!("Подключён · {version}");
            status.continuous = custom || dra;
        }
        let mut dirty = true;
        let mut sent: Tiles = Default::default();
        let mut prev_light = 0;
        let mut stats = stats::Stats::default();
        let mut alive = Instant::now();
        let mut tick = Instant::now();
        let mut pending = None;
        let mut hold: Option<actions::Hold> = None;
        loop {
            loop {
                match pending.take().map(Ok).unwrap_or_else(|| rx.try_recv()) {
                    Ok(Request::Shutdown) => {
                        let _ = pad.cmd(b"HAN");
                        return Ok(());
                    }
                    Ok(r) => {
                        match r {
                            Request::Refresh => {
                                sent = Default::default();
                                dirty = true;
                                prev_light = 0;
                            }
                            Request::Apply(..) | Request::Page(..) | Request::Test(_) => {
                                dirty = true;
                            }
                            _ => {}
                        }
                        if matches!(&r, Request::Apply(..) | Request::Page(_) | Request::Test(_)) {
                            hold = None;
                        }
                        self.apply(r);
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        let _ = pad.cmd(b"HAN");
                        return Ok(());
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            self.out.lock().unwrap().holding = hold.as_ref().map(|v| v.index);
            let book = self.book.as_ref().unwrap();
            let keys = book.keys(self.pos);
            {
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
                            stats::Stats::new(&std::array::from_fn(|i| book.visual(self.pos, i)))
                        };
                        if self.cache.len() > 32 {
                            self.cache.clear()
                        }
                    }
                    let joined = !self.test
                        && book
                            .backgrounds
                            .get(&book.profiles[self.pos.0].pages[self.pos.1])
                            .is_some_and(|bg| !bg.strip.is_empty());
                    let direct = dra && joined;
                    if (custom || dra) && was_joined && !joined {
                        if custom {
                            pad.draw(5, &[3, 35, 0, 10, 0, 150, 1, 85, 0, 0, 0])?;
                        }
                        strip.clear();
                        for n in [5, 11, 17] {
                            sent[n].clear();
                        }
                    }
                    was_joined = joined;
                    stats.sample();
                    let now = stats::now();
                    let mut values: [String; 18] = Default::default();
                    let mut outputs = std::collections::HashMap::new();
                    let mute =
                        (!self.test && keys.iter().any(|k| k.action == "mute")).then(audio::muted);
                    let mut count = 0;
                    let cache = self.cache.entry(self.pos).or_default();
                    let prev = self.out.lock().unwrap().values.clone();
                    let mut strip_dirty = dirty;
                    for i in 0..18 {
                        let k = &book.visual(self.pos, i);
                        let dynamic = stats::dynamic(&k.action)
                            || matches!(
                                k.action.as_str(),
                                "toggle" | "mute" | "ptt" | "soundpadrecordptt"
                            )
                            || k.options.hold;
                        if !self.test && dynamic {
                            values[i] = if hold.as_ref().is_some_and(|v| v.index == i) {
                                "СТОП".into()
                            } else if k.action == "toggle" {
                                audio::state(
                                    k,
                                    outputs
                                        .entry((k.options.input, k.options.communications))
                                        .or_insert_with(|| {
                                            audio::snapshot(
                                                k.options.input,
                                                k.options.communications,
                                            )
                                        }),
                                )
                            } else if k.action == "mute" {
                                mute.clone().unwrap_or_default()
                            } else {
                                if k.action == "PhysicalDisk" {
                                    sensors::disk(
                                        &k.value,
                                        k.options.gauge.as_ref().map_or(5, |g| g.interval),
                                    )
                                } else {
                                    stats.value(&k.action, &self.mic, &now)
                                }
                            }
                        }
                        if direct && i % 6 == 5 {
                            strip_dirty |= prev[i] != values[i];
                            continue;
                        }
                        if !dirty && (!dynamic || prev[i] == values[i]) {
                            continue;
                        }
                        let encode = |img: &image::RgbImage| {
                            if custom {
                                osd::blit(i, img, joined)
                            } else {
                                render::encode(img)
                            }
                        };
                        if self.test {
                            let fake = Key {
                                title: test_label(i),
                                ..Default::default()
                            };
                            sent[i] = encode(&render::tile(book, &fake, ""));
                        } else {
                            if cache[i].is_empty() || dynamic {
                                cache[i] = encode(&render::display(book, k, &values[i], custom))
                            }
                            if sent[i] == cache[i] {
                                continue;
                            }
                            sent[i].clone_from(&cache[i]);
                        }
                        pad.draw(i, &sent[i])?;
                        count += if custom {
                            sent[i].len().div_ceil(1021) as u64
                        } else {
                            1 + sent[i].len().div_ceil(512) as u64
                        };
                    }
                    if count != 0 {
                        pad.cmd(b"STP")?;
                        count += 1;
                    }
                    if direct && (strip_dirty || count != 0) {
                        if strip_dirty {
                            strip = render::strip(book, self.pos, &values);
                        }
                        if count != 0 {
                            thread::sleep(Duration::from_millis(20));
                        }
                        count += pad.strip(&strip)?;
                    }
                    let mut s = self.out.lock().unwrap();
                    s.pos = self.pos;
                    s.values = values;
                    if count != 0 {
                        s.packets += count;
                        s.last_ms = start.elapsed().as_secs_f32() * 1000.;
                    }
                    tick = Instant::now();
                    dirty = false;
                }
            }
            let pressed = pad.read()?;
            let up = pad.releases();
            if hold
                .as_ref()
                .is_some_and(|h| h.expired() || up & (1 << h.index) != 0)
            {
                hold = None;
                tick = Instant::now() - Duration::from_secs(1);
            }
            if let Some(i) = pressed {
                // Do not dispatch a stale binding while entering test mode or stopping.
                if let Ok(r) = rx.try_recv() {
                    let invalidate = matches!(
                        r,
                        Request::Shutdown
                            | Request::Test(_)
                            | Request::Apply(..)
                            | Request::Page(_)
                    );
                    pending = Some(r);
                    if invalidate {
                        continue;
                    }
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
                if hold.as_ref().is_some_and(|h| h.index == i) {
                    hold = None;
                    tick = Instant::now() - Duration::from_secs(1);
                    continue;
                }
                if matches!(k.action.as_str(), "ptt" | "soundpadrecordptt")
                    || k.action == "soundpadplay" && k.options.hold
                {
                    drop(hold.take());
                    match actions::Hold::begin(i, k) {
                        Ok(v) => {
                            hold = Some(v);
                            tick = Instant::now() - Duration::from_secs(1);
                        }
                        Err(e) => self.out.lock().unwrap().notice = e,
                    }
                    continue;
                }
                if let Some(pos) = book.navigate(self.pos, k) {
                    hold = None;
                    self.pos = pos;
                    let mut status = self.out.lock().unwrap();
                    status.pos = pos;
                    status.navigation += 1;
                    dirty = true;
                } else if k.action == "brightness" {
                    self.light = k.value.parse::<u8>().unwrap_or(70).clamp(1, 100)
                } else if let Err(e) = actions::run(k, &self.mic) {
                    self.out.lock().unwrap().notice = e;
                } else if matches!(k.action.as_str(), "toggle" | "mic" | "mute") {
                    tick = Instant::now() - Duration::from_secs(1);
                }
            }
        }
    }
}
