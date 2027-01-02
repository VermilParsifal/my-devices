use super::*;
use crate::session;
use std::sync::{
    Arc, Mutex,
    mpsc::{self, Receiver, Sender},
};
use std::{io, thread};
type Tiles = [Vec<u8>; 18];

#[derive(Default)]
struct SessionInput {
    epoch: Option<usize>,
    armed: bool,
}
impl SessionInput {
    fn transition(&mut self, epoch: usize) -> bool {
        if self.epoch == Some(epoch) {
            return false;
        }
        self.epoch = Some(epoch);
        self.armed = false;
        true
    }
    fn accept(&mut self, current: usize, pressed: Option<usize>, drained: bool) -> Option<usize> {
        if self.epoch != Some(current) || session::locked(current) {
            return None;
        }
        if !self.armed {
            self.armed = drained && pressed.is_none();
            return None;
        }
        pressed
    }
}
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
    Prepare(Box<[Key; 18]>),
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
    #[cfg(test)]
    pub fn start(mic: microphone::Client) -> Self {
        Self::with_buds(mic, None, None)
    }
    pub fn with_buds(mic: microphone::Client, redmi: Option<crate::redmi::Watch>, screens: Option<presets::Controller>) -> Self {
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
                redmi,
                screens,
                cache: Default::default(),
                light: 70,
            };
            let mut initial = None;
            let mut tv_lock = crate::functions::cursor::TvLock::default();
            loop {
                if w.book.is_none() {
                    let Ok(r) = rx.recv() else { return };
                    match r {
                        Request::Shutdown => return,
                        // Initialize Windows counters on their owning thread while
                        // the editor decodes assets. No HID writes before Apply.
                        Request::Prepare(keys) if !session::remote() && hid::path().is_ok() => {
                            initial = Some(stats::Stats::new(&keys));
                        }
                        Request::Refresh => initial = None,
                        _ => w.apply(r),
                    }
                    continue;
                }
                if session::remote() {
                    tv_lock.suspend();
                    match rx.recv_timeout(Duration::from_millis(350)) {
                        Ok(Request::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        Ok(r) => w.apply(r),
                        _ => {}
                    }
                    continue;
                }
                let err = match w.connected(&rx, initial.take(), &mut tv_lock) {
                    Ok(()) => return,
                    Err(e) => e,
                };
                tv_lock.suspend();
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
#[derive(Default)]
struct Strip {
    target: Vec<image::RgbImage>,
    sent: [image::RgbImage; hid::GIF_EDGES.len() - 1],
}
impl Strip {
    fn next(&self) -> Option<usize> {
        self.target
            .iter()
            .zip(&self.sent)
            .position(|(target, sent)| target != sent)
    }
}

#[test]
fn session_discards_locked_pending_and_held_keys() {
    let mut input = SessionInput::default();
    let mut osd = osd::State::default();
    let mut report = [0u8; 19];
    report[0] = 1;
    assert!(input.transition(2));
    assert_eq!(input.accept(2, None, true), None);
    assert_eq!(input.accept(2, Some(3), true), Some(3));
    assert_eq!(input.accept(3, Some(0), true), None);
    assert!(input.transition(3));
    report[1] = 3;
    assert_eq!(input.accept(3, osd.process(&report).unwrap(), true), None);
    assert!(input.transition(4));
    assert_eq!(input.accept(4, osd.take(), true), None);
    assert_eq!(input.accept(4, None, false), None);
    assert_eq!(input.accept(4, Some(4), false), None);
    assert_eq!(input.accept(4, osd.process(&report).unwrap(), true), None);
    assert_eq!(input.accept(4, osd.process(&report).unwrap(), true), None);
    report[1] = 0;
    assert_eq!(input.accept(4, osd.process(&report).unwrap(), true), None);
    report[1] = 1;
    assert_eq!(
        input.accept(4, osd.process(&report).unwrap(), true),
        Some(0)
    );
    assert_eq!(input.accept(6, Some(0), true), None);
}

#[test]
fn clock_only_updates_changed_segments() {
    let mut book = blank();
    let page = book.profiles[0].pages[0].clone();
    book.backgrounds.entry(page).or_default().strip = "clock".into();
    let mut values: [String; 18] = Default::default();
    values[11] = "12".into();
    let mut strip = Strip::default();
    strip.target = render::strip(&book, (0, 0), &values);
    strip.sent[..strip.target.len()].clone_from_slice(&strip.target);
    assert_eq!(strip.next(), None);
    values[11] = "13".into();
    strip.target = render::strip(&book, (0, 0), &values);
    let mut changes = vec![];
    while let Some(i) = strip.next() {
        changes.push(i);
        strip.sent[i].clone_from(&strip.target[i]);
    }
    assert_eq!(changes, [1, 2]);
}

fn update_region(
    pad: &mut hid::Pad,
    (x, y): (u16, u16),
    old: &mut image::RgbImage,
    new: &image::RgbImage,
) -> io::Result<u64> {
    let Some((dx, dy, w, h)) = render::damage(old, new) else {
        return Ok(0);
    };
    let jpg = if (w, h) == new.dimensions() {
        render::jpeg(new)
    } else {
        render::jpeg(&image::imageops::crop_imm(new, dx, dy, w, h).to_image())
    };
    let n = pad.direct(x + dx as u16, y + dy as u16, w as u16, h as u16, &jpg)?;
    old.clone_from(new);
    Ok(n)
}
// Only the nearest animated button page is prefetched. No action is
// executed and no audio or sensor state is queried for a hidden page.
struct Preload {
    pos: Pos,
    cursor: usize,
    frames: usize,
}
impl Preload {
    fn next(book: &Book, pos: Pos) -> Option<Self> {
        let pages = &book.profiles[pos.0].pages;
        (1..pages.len()).find_map(|d| {
            let page = (pos.1 + d) % pages.len();
            let bg = book.backgrounds.get(&pages[page])?;
            let movie = book.movies.get(&bg.image)?;
            movie.animated().then_some(Self {
                pos: (pos.0, page),
                cursor: 0,
                frames: movie.len(),
            })
        })
    }
    fn step(&mut self, book: &Book, cache: &mut vram::Cache) -> bool {
        while self.cursor < self.frames * 15 {
            let n = self.cursor % 15;
            let i = n + n / 5;
            let frame = self.cursor / 15;
            self.cursor += 1;
            let mut k = book.visual(self.pos, i);
            if let Some((_, _, f)) = &mut k.layer {
                *f = frame;
                let img = render::display(book, &k, "", true);
                cache.preload(i, frame, &img);
                return self.cursor < self.frames * 15;
            }
        }
        false
    }
}
struct Runtime {
    out: Arc<Mutex<Status>>,
    book: Option<Arc<Book>>,
    pos: Pos,
    test: bool,
    mic: microphone::Client,
    redmi: Option<crate::redmi::Watch>,
    screens: Option<presets::Controller>,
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
    fn connected(
        &mut self,
        rx: &Receiver<Request>,
        initial: Option<stats::Stats>,
        tv_lock: &mut crate::functions::cursor::TvLock,
    ) -> io::Result<()> {
        let mut pad = hid::Pad::connect()?;
        let custom = pad.osd.is_some();
        let capable = pad.osd.as_ref().is_some_and(|s| s.cache_supported);
        let mut vram = vram::Cache::default();
        let mut was_cached = false;
        let mut preload: Option<Preload> = None;
        self.cache.clear();
        let mut was_joined = false;
        let version = pad.firmware();
        let dra = !custom && version == "V2.293S.00.003";
        let mut strip = Strip::default();
        let mut frames = [usize::MAX; 2];
        let mut buttons = std::collections::VecDeque::<(usize, image::RgbImage)>::new();
        let mut pixels: [image::RgbImage; 18] = Default::default();
        let mut prefer_strip = true;
        {
            let mut status = self.out.lock().unwrap();
            status.info = format!("Подключён · {version}");
            status.continuous = custom || dra;
        }
        let mut dirty = true;
        let mut sent: Tiles = Default::default();
        let mut prev_light = 0;
        let mut stats_page = initial.as_ref().map(|_| (0, 0));
        let mut stats = initial.unwrap_or_default();
        // Keep the previous Windows counter query on this same worker.
        let mut previous_stats = None;
        let mut alive = Instant::now();
        let mut tick = Instant::now();
        let mut picker = audio_picker::Picker::default();
        let mut check_barrier = Instant::now();
        let mut pending = None;
        let mut hold: Option<actions::Hold> = None;
        let mut input = SessionInput::default();
        let mut background = None;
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
                                stats_page = None;
                                previous_stats = None;
                                vram = Default::default();
                                sent = Default::default();
                                strip = Strip::default();
                                pixels = Default::default();
                                dirty = true;
                                prev_light = 0;
                            }
                            Request::Apply(..) | Request::Page(..) | Request::Test(_) => {
                                if !matches!(&r, Request::Page(_)) {
                                    stats_page = None;
                                    previous_stats = None;
                                }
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
            if session::remote() {
                return Err(io::Error::other("RDP"));
            }
            let epoch = session::generation();
            let locked = session::locked(epoch);
            if input.transition(epoch) {
                tv_lock.suspend();
                // Release push-to-talk and discard any unfinished visual work.
                hold = None;
                buttons.clear();
                strip = Strip::default();
                pixels = Default::default();
                sent = Default::default();
                self.cache.clear();
                preload = None;
                vram.cancel();
                if locked || background.is_some() {
                    stats_page = None;
                    previous_stats = None;
                }
                let mut status = self.out.lock().unwrap();
                status.pressed = None;
                status.values = Default::default();
                dirty = true;
            }
            self.out.lock().unwrap().holding = hold.as_ref().map(|v| v.index);
            if dirty {
                let available = !locked
                    && !self.test
                    && self
                        .book
                        .as_ref()
                        .unwrap()
                        .pages
                        .values()
                        .flatten()
                        .any(|k| k.action == "cursor_tv");
                tv_lock.set_available(available);
                picker = Default::default();
            }
            let source = self.book.as_deref().unwrap();
            if dirty {
                background = locked.then(|| source.background_only(self.pos));
            }
            let book = background.as_ref().unwrap_or(source);
            let test = self.test && !locked;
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
                let animated = !test && book.animated(self.pos);
                let current = book.frames(self.pos);
                let ready = buttons.is_empty() && strip.next().is_none();
                if dirty || check_barrier.elapsed() >= Duration::from_secs(1) {
                    tv_lock.check_layout();
                    check_barrier = Instant::now();
                }
                let expired = tv_lock.expire(Instant::now());
                if picker.expire(Instant::now()) || expired {
                    tick = Instant::now() - Duration::from_secs(1);
                }
                let sample = dirty || tick.elapsed() >= Duration::from_secs(1);
                // Each upload ends with CANVAS 0. Navigation can safely discard the rest.
                if dirty && vram.pending() {
                    vram.cancel();
                }
                let available = !vram.pending()
                    && (!capable || pad.osd.as_ref().is_none_or(|s| s.deadline.is_none()));
                if available && (sample || animated && current != frames && ready) {
                    let cached = capable && !test;
                    let side = book
                        .movie(self.pos)
                        .filter(|m| m.animated())
                        .map_or(0, |m| m.len());
                    let key_frames = book
                        .backgrounds
                        .get(&book.profiles[self.pos.0].pages[self.pos.1])
                        .and_then(|bg| book.movies.get(&bg.image))
                        .filter(|m| m.animated())
                        .map_or(0, |m| m.len());

                    if dirty && (cached || was_cached) {
                        preload = if cached && !animated && !locked {
                            Preload::next(book, self.pos)
                        } else {
                            None
                        };
                        if cached {
                            vram.select(
                                self.pos,
                                side,
                                preload.as_ref().map_or(key_frames, |p| p.frames),
                            );
                        }
                        sent = Default::default();
                        self.cache.remove(&self.pos);
                        was_cached = cached;
                    }
                    let current = if !ready && !dirty { frames } else { current };
                    let changed = [current[0] != frames[0], current[1] != frames[1]];
                    frames = current;
                    let start = Instant::now();
                    if dirty {
                        if test || locked {
                            stats = Default::default();
                        } else if stats_page != Some(self.pos) {
                            let next = previous_stats
                                .take()
                                .filter(|(pos, _)| *pos == self.pos)
                                .map(|(_, query)| query)
                                .unwrap_or_else(|| {
                                    stats::Stats::new(&std::array::from_fn(|i| {
                                        book.visual(self.pos, i)
                                    }))
                                });
                            let old = std::mem::replace(&mut stats, next);
                            previous_stats = stats_page.replace(self.pos).map(|pos| (pos, old));
                        }
                        if self.cache.len() > 32 {
                            self.cache.clear()
                        }
                    }
                    let joined = !test
                        && book
                            .backgrounds
                            .get(&book.profiles[self.pos.0].pages[self.pos.1])
                            .is_some_and(|bg| {
                                !bg.strip.is_empty()
                                    || !bg.side.is_empty()
                                    || dra && book.movies.contains_key(&bg.image)
                            });
                    let direct = dra && joined;
                    // BAT registers firmware press overlays. Clear old registrations
                    // once on entry, then use DRA even for the first frame.
                    if direct && !was_joined {
                        for key in 1..=15 {
                            pad.cmd(&[b'C', b'L', b'E', 0, 0, 0, key])?;
                        }
                    }
                    if !direct {
                        pixels = Default::default();
                    }
                    if dirty {
                        // Only completed transfers are in sent. Rebuild pending writes from the newest draft.
                        buttons.clear();
                    }
                    if (custom || dra) && was_joined && !joined {
                        if custom && !cached {
                            pad.draw(5, &[3, 35, 0, 10, 0, 150, 1, 85, 0, 0, 0])?;
                        }
                        strip = Strip::default();
                        if dra {
                            // DRA changed only the front buffer. Rebuild BAT before the next STP.
                            sent = Default::default();
                        }
                        for n in [5, 11, 17] {
                            sent[n].clear();
                        }
                    }
                    was_joined = joined;
                    if sample {
                        stats.sample();
                    }
                    let now = stats::now();
                    let mut values: [String; 18] = Default::default();
                    let mut outputs = std::collections::HashMap::new();
                    let mute = (sample && !test && keys.iter().any(|k| k.action == "mute"))
                        .then(audio::muted);
                    let mut count = 0;
                    let cache = self.cache.entry(self.pos).or_default();
                    let prev = self.out.lock().unwrap().values.clone();
                    let mut strip_dirty = dirty || changed[1];
                    for i in 0..18 {
                        let mut key = book.visual(self.pos, i);
                        if let Some((_, _, n)) = &mut key.layer {
                            *n = frames[0];
                        }
                        let k = &key;
                        let film = k.layer.is_some() && (changed[0] || dirty);
                        let side_media = i % 6 == 5 && !test && book.movie(self.pos).is_some();
                        let dynamic = stats::dynamic(&k.action)
                            || matches!(
                                k.action.as_str(),
                                "cursor_tv"
                                    | "display_toggle"
                                    | "output_apply"
                                    | "toggle"
                                    | "mute"
                                    | "ptt"
                                    | "soundpadrecordptt"
                            )
                            || k.options.hold;
                        if !sample {
                            values[i].clone_from(&prev[i]);
                        } else if !test && dynamic {
                            values[i] = if hold.as_ref().is_some_and(|v| v.index == i) {
                                "СТОП".into()
                            } else if k.action == "cursor_tv" {
                                tv_lock.feedback().into()
                            } else if k.action == "display_toggle" {
                                if crate::monitors::active_count() == 1 { "one" } else { "many" }.into()
                            } else if k.action == "output_apply" {
                                picker.face(
                                    outputs
                                        .entry((false, false))
                                        .or_insert_with(|| audio::snapshot(false, false)),
                                    self.redmi.as_ref().map(|w| w.read()).unwrap_or_default(),
                                    Instant::now(),
                                )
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
                        if (direct || cached) && i % 6 == 5 {
                            strip_dirty |= prev[i] != values[i];
                            continue;
                        }
                        if !dirty
                            && !film
                            && !(side_media && changed[1])
                            && (!dynamic || prev[i] == values[i])
                        {
                            continue;
                        }
                        let encode = |img: &image::RgbImage| {
                            if custom {
                                osd::blit(i, img, joined)
                            } else {
                                render::encode(img)
                            }
                        };
                        if test {
                            let fake = Key {
                                title: test_label(i),
                                ..Default::default()
                            };
                            sent[i] = encode(&render::tile(book, &fake, ""));
                        } else {
                            if direct {
                                let img = image::imageops::rotate270(&render::display(
                                    book, k, &values[i], true,
                                ));
                                buttons.retain(|(index, _)| *index != i);
                                if img != pixels[i] {
                                    if dynamic && prev[i] != values[i] {
                                        buttons.push_front((i, img));
                                    } else {
                                        buttons.push_back((i, img));
                                    }
                                }
                                continue;
                            }
                            if cached && i % 6 != 5 {
                                let frame =
                                    (key_frames > 0 && k.layer.is_some()).then_some(frames[0]);
                                vram.page_key(
                                    i,
                                    frame,
                                    &render::display(book, k, &values[i], true),
                                );
                                continue;
                            }
                            if side_media {
                                let full = media::canvas(book, self.pos, &values, frames[1]);
                                cache[i] = encode(&media::preview(&full, i / 6));
                            } else if cache[i].is_empty() || dynamic || film {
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
                    if cached && strip_dirty {
                        let full = if book.movie(self.pos).is_some() {
                            media::canvas(book, self.pos, &values, frames[1])
                        } else {
                            // Preserve the original OSD1 rectangles, including
                            // black gaps on unjoined pages, in one staged strip.
                            let mut full = image::RgbImage::new(85, 406);
                            for row in 0..3 {
                                let i = row * 6 + 5;
                                let (y, h) = if joined {
                                    let start = 406 * row / 3;
                                    (start, 406 * (row + 1) / 3 - start)
                                } else {
                                    (3 + 149 * row, 103)
                                };
                                let tile = render::display(
                                    book,
                                    &book.visual(self.pos, i),
                                    &values[i],
                                    true,
                                );
                                let scaled = image::imageops::resize(
                                    &tile,
                                    85,
                                    h as u32,
                                    image::imageops::FilterType::Triangle,
                                );
                                image::imageops::replace(&mut full, &scaled, 0, y as i64);
                            }
                            full
                        };
                        vram.page_strip((side > 0).then_some(frames[1]), &full);
                    }
                    if count != 0 && !vram.pending() {
                        pad.cmd(b"STP")?;
                        count += 1;
                    }
                    if direct && strip_dirty {
                        strip.target = render::strip_frame(book, self.pos, &values, frames[1]);
                    }
                    let mut s = self.out.lock().unwrap();
                    s.pos = self.pos;
                    s.values = values;
                    if count != 0 {
                        s.packets += count;
                        s.last_ms = start.elapsed().as_secs_f32() * 1000.;
                    }
                    if sample {
                        tick = Instant::now();
                    }
                    dirty = false;
                }
            }
            if epoch != session::generation() {
                continue;
            }
            if !dirty
                && !vram.pending()
                && pad.osd.as_ref().is_some_and(|s| s.deadline.is_none())
                && let Some(p) = preload.as_mut()
                && !p.step(book, &mut vram)
            {
                preload = None;
            }
            // Between complete JPEG transfers give input and navigation priority.
            let start = Instant::now();
            let packets = if let Some((data, present)) = vram.take() {
                pad.osd_batch(data, present)?
            } else if let Some(i) = strip.next().filter(|_| prefer_strip || buttons.is_empty()) {
                prefer_strip = false;
                update_region(
                    &mut pad,
                    (35 + render::strip_edges(book, self.pos)[i], 10),
                    &mut strip.sent[i],
                    &strip.target[i],
                )?
            } else if let Some((i, img)) = buttons.pop_front() {
                prefer_strip = true;
                update_region(
                    &mut pad,
                    hid::button_origin(i).unwrap(),
                    &mut pixels[i],
                    &img,
                )?
            } else {
                0
            };
            if packets != 0 {
                let mut s = self.out.lock().unwrap();
                s.packets += packets;
                s.last_ms = start.elapsed().as_secs_f32() * 1000.;
            }
            let pressed = pad.read(
                vram.pending()
                    || (preload.is_some()
                        && pad.osd.as_ref().is_some_and(|s| s.deadline.is_none()))
                    || !buttons.is_empty()
                    || strip.next().is_some(),
                !test
                    && (book.animated(self.pos)
                        || preload.is_some()
                        || pad.osd.as_ref().is_some_and(|s| s.deadline.is_some())),
            )?;
            let up = pad.releases();
            // Keep consuming reports while locked for frame fences and key-up
            // edges. Never replay a press from a different Windows session state.
            let pressed = input.accept(
                session::generation(),
                pressed,
                !dirty && !vram.pending() && pad.input_drained(),
            );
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
                    if test {
                        s.tested |= 1 << (i / 6 * 5 + i % 6);
                    }
                    s.notice.clear();
                }
                if test || epoch != session::generation() {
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
                } else if k.action == "display_toggle" {
                    if !self.screens.as_ref().is_some_and(|c| c.toggle()) {
                        self.out.lock().unwrap().notice = "Переключение экранов занято или недоступно".into();
                    }
                } else if matches!(k.action.as_str(), "cursor_center" | "cursor_tv") {
                    let result = if k.action == "cursor_center" {
                        crate::functions::cursor::center()
                    } else {
                        tv_lock.toggle()
                    };
                    if let Err(e) = result {
                        self.out.lock().unwrap().notice = e.into();
                    }
                    tick = Instant::now() - Duration::from_secs(1);
                } else if audio_picker::handles(&k.action) {
                    if let Err(e) = picker.press(&k.action) {
                        self.out.lock().unwrap().notice = e;
                    }
                    tick = Instant::now() - Duration::from_secs(1);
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
