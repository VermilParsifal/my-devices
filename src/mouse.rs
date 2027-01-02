//! HATOR G61 wireless (SinoWealth 258a:002f, identity 2610).
//! Protocol references and device-specific checks are documented in README.md.
pub mod bindings;
use crate::battery::{Battery, Power};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::windows::io::AsRawHandle,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::Devices::{DeviceAndDriverInstallation::*, HumanInterfaceDevice::*};
type Result<T> = std::result::Result<T, String>;
const IO: &str = "Нет ответа приёмника HATOR";
const OFF: &str = "Мышь спит или выключена";
const FORMAT: &str = "Неизвестный формат настроек Pulsar";
type Bank = [u8; 154];
// Keep the legacy index for reading old profiles. Pulsar starts at code 2.
pub const RATES: [u16; 4] = [125, 250, 500, 1000];
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub count: usize,
    pub active: usize,
    pub dpi: [u16; 7],
    pub rate: usize,
    pub colors: [[u8; 3]; 7],
    pub body: Option<[u8; 3]>,
    pub brightness: Option<u8>,
}
impl Settings {
    fn parse(b: &Bank) -> Result<Self> {
        if b[..10] != [8, 0x21, 0, 0, 0, 0, 0, 0, 100, 17]
            || b[152..] != [165, 0]
            || !(1..=7).contains(&(b[11] & 15))
            || !(1..=(b[11] & 15)).contains(&(b[11] >> 4))
            || !(1..=4).contains(&(b[10] & 15))
        {
            return Err(FORMAT.into());
        }
        let mut dpi = [0; 7];
        for (i, v) in dpi.iter_mut().enumerate() {
            let offset = 13 + 2 * i;
            let code = u16::from_le_bytes([b[offset], b[offset + 1]]);
            if code > 159 {
                return Err(FORMAT.into());
            }
            *v = (code + 1) * 100;
        }
        Ok(Self {
            count: (b[11] & 15) as usize,
            active: (b[11] >> 4) as usize - 1,
            rate: (b[10] & 15) as usize - 1,
            dpi,
            body: (b[69] == 2).then_some([b[73], b[74], b[75]]),
            brightness: (b[69] == 2 && (1..=4).contains(&(b[72] >> 4)))
                .then_some((b[72] >> 4) * 25),
            colors: std::array::from_fn(|i| std::array::from_fn(|j| b[45 + 3 * i + j])),
        })
    }
    fn patch(&self, mut b: Bank) -> Result<Bank> {
        Self::parse(&b)?;
        if self.count > 7 || self.active >= self.count || self.rate >= 4 {
            return Err(FORMAT.into());
        }
        if self.rate == 0 && b[10] & 15 != 1 {
            return Err("Pulsar поддерживает 250, 500 и 1000 Гц".into());
        }
        b[10] = b[10] & 0xf0 | (self.rate + 1) as u8;
        b[11] = ((self.active + 1) as u8) << 4 | self.count as u8;
        for (i, &dpi) in self.dpi.iter().enumerate() {
            if !(100..=16000).contains(&dpi) || dpi % 100 != 0 {
                return Err("DPI задаётся с шагом 100".into());
            }
            b[13 + 2 * i] = (dpi / 100 - 1) as u8;
            b[45 + 3 * i..48 + 3 * i].copy_from_slice(&self.colors[i]);
        }
        if let Some(color) = self.body {
            if b[69] != 2 {
                return Err("В мыши не выбран постоянный свет".into());
            }
            b[73..76].copy_from_slice(&color);
            // SinoWealth single_mode shares a byte with the effect speed.
            if let Some(percent) = self.brightness {
                if !matches!(percent, 25 | 50 | 75 | 100) {
                    return Err(FORMAT.into());
                }
                b[72] = (b[72] & 0x0f) | ((percent / 25) << 4);
            }
        }
        Ok(b)
    }
}
fn open(path: &str, len: u16) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|_| "Закрой программу HATOR и повтори чтение")?;
    unsafe {
        let mut data = 0;
        if HidD_GetPreparsedData(f.as_raw_handle(), &mut data) == 0 {
            return Err(IO.into());
        }
        let mut caps = std::mem::zeroed();
        let status = HidP_GetCaps(data, &mut caps);
        HidD_FreePreparsedData(data);
        if status != HIDP_STATUS_SUCCESS
            || caps.UsagePage != 0xff00
            || caps.Usage != 1
            || caps.FeatureReportByteLength != len
        {
            return Err(FORMAT.into());
        }
    }
    Ok(f)
}
struct Receiver {
    short: File,
    block: File,
}
impl Receiver {
    fn collection(n: u8) -> Result<String> {
        let mut size = 0;
        let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
        let paths = unsafe {
            let mut guid = std::mem::zeroed();
            HidD_GetHidGuid(&mut guid);
            if CM_Get_Device_Interface_List_SizeW(&mut size, &guid, std::ptr::null(), flags)
                != CR_SUCCESS
                || size == 0
            {
                return Err(IO.into());
            }
            let mut list = vec![0u16; size as usize];
            if CM_Get_Device_Interface_ListW(
                &guid,
                std::ptr::null(),
                list.as_mut_ptr(),
                size,
                flags,
            ) != CR_SUCCESS
            {
                return Err(IO.into());
            }
            list
        };

        let prefix = format!(r"\\?\hid#vid_258a&pid_002f&mi_01&col0{n}#");
        let mut found = paths
            .split(|c| *c == 0)
            .map(|p| String::from_utf16_lossy(p).to_ascii_lowercase())
            .filter(|path| path.starts_with(&prefix));
        let path = found.next().ok_or("Приёмник Pulsar не подключён")?;
        if found.next().is_some() {
            return Err("Найдено несколько одинаковых приёмников".into());
        }
        Ok(path)
    }
    fn adapter() -> Result<Self> {
        let link = Self {
            short: open(&Self::collection(5)?, 8)?,
            block: open(&Self::collection(3)?, 520)?,
        };
        let id = link.request::<8>(1)?;
        if &id[2..6] != b"2610" {
            return Err("Приёмник не подтвердил модель HATOR 2610".into());
        }
        Ok(link)
    }
    fn connect() -> Result<Self> {
        let link = Self::adapter()?;
        link.linked()?;
        Ok(link)
    }
    fn linked(&self) -> Result<()> {
        if self.request::<8>(0x80)?[2] != 1 {
            return Err(OFF.into());
        }
        Ok(())
    }
    fn request<const N: usize>(&self, cmd: u8) -> Result<[u8; N]> {
        // Another reader can replace the receiver's pending reply. Only retry reads.
        for _ in 0..2 {
            if let Ok(answer) = self.read_once(cmd) {
                return Ok(answer);
            }
            thread::sleep(Duration::from_millis(160));
        }
        self.read_once(cmd)
    }
    fn read_once<const N: usize>(&self, cmd: u8) -> Result<[u8; N]> {
        let query = [5, cmd, 0, 0, 0, 0, 0, 0];
        send(&self.short, &query)?;
        thread::sleep(Duration::from_millis(60));
        let mut answer = [0; N];
        let (file, id) = if N == 8 {
            (&self.short, 5)
        } else {
            (&self.block, 8)
        };
        answer[0] = id;
        if unsafe { HidD_GetFeature(file.as_raw_handle(), answer.as_mut_ptr().cast(), N as u32) }
            == 0
            || answer[..2] != [id, cmd]
        {
            return Err(IO.into());
        }
        Ok(answer)
    }
    fn battery(&self) -> Result<Power> {
        decode_power(self.request::<8>(0x90)?).ok_or_else(|| "Нет данных о заряде".into())
    }
    fn bank(&self) -> Result<Bank> {
        let r = self.request::<520>(0x21)?;
        let bank = r[..154].try_into().unwrap();
        Settings::parse(&bank)?;
        Ok(bank)
    }
    fn buttons(&self) -> Result<Option<[[u8; 4]; 6]>> {
        let report = self.request::<520>(0x22)?;
        Ok(bindings::decode(&report))
    }
    fn write(&self, bank: &Bank) -> Result<Settings> {
        Settings::parse(bank)?;
        self.linked()?;
        let mut frame = [0; 520];
        frame[..154].copy_from_slice(bank);
        frame[3] = 146;
        send(&self.block, &frame)?;
        thread::sleep(Duration::from_millis(450));
        // Recheck after the receiver has had time to sync with the mouse.
        verify_bank(bank, &self.bank()?)?;
        thread::sleep(Duration::from_millis(900));
        let after = self.bank()?;
        self.linked()?;
        verify_bank(bank, &after)
    }
}
fn verify_bank(expected: &Bank, actual: &Bank) -> Result<Settings> {
    let wanted = Settings::parse(expected)?;
    let read = Settings::parse(actual)?;
    for i in 0..wanted.count {
        if wanted.colors[i] != read.colors[i] {
            return Err(format!(
                "Цвет DPI {} не сохранился. Прочитай настройки заново.",
                i + 1
            ));
        }
        if wanted.dpi[i] != read.dpi[i] {
            return Err(format!(
                "Значение DPI {} не сохранилось. Прочитай настройки заново.",
                i + 1
            ));
        }
    }
    if wanted.brightness != read.brightness {
        return Err("Яркость корпуса не подтверждена мышью".into());
    }
    if wanted.body != read.body {
        return Err("Цвет корпуса не подтверждён".into());
    }
    if expected != actual {
        return Err("Блок настроек изменился. Прочитай настройки заново.".into());
    }
    Ok(read)
}
fn send(file: &File, bytes: &[u8]) -> Result<()> {
    if unsafe {
        HidD_SetFeature(
            file.as_raw_handle(),
            bytes.as_ptr().cast(),
            bytes.len() as u32,
        )
    } == 0
    {
        return Err(IO.into());
    }
    Ok(())
}
mod storage;
pub use storage::folder;
use storage::{backups, preferences};
fn backup(bank: &Bank) -> Result<()> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let mut f =
        File::create_new(backups()?.join(format!("2610-{now}.bin"))).map_err(|e| e.to_string())?;
    f.write_all(bank)
        .and_then(|_| f.sync_all())
        .map_err(|e| e.to_string())
}
#[test]
#[ignore = "requires an awake Pulsar mouse"]
fn live_mouse() {
    println!("{:?}", perform(&Action::Refresh).unwrap());
}
#[test]
#[ignore = "requires a receiver with sleeping or switched off Pulsar"]
fn live_sleeping_mouse() {
    assert_eq!(perform(&Action::Refresh).unwrap_err(), OFF);
}

use std::sync::{Arc, Mutex, mpsc};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub confirmed: bool,
    pub battery: Power,
    pub settings: Settings,
    pub buttons: Option<[[u8; 4]; 6]>,
}
impl Snapshot {
    pub fn taskbar_action(self, default: Option<usize>) -> Option<Action> {
        let s = self.settings;
        s.body?;
        let index = default.filter(|&i| i < s.count).unwrap_or(s.active);
        if self.confirmed && index == s.active {
            return (s.body != Some(s.colors[index])).then_some(Action::SyncColor(s));
        }
        Some(Action::Select(s, index))
    }
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Link<T> {
    #[default]
    Absent,
    Receiver,
    Active(T),
}
#[derive(Clone, Default)]
pub struct Shared(Arc<Mutex<Link<Snapshot>>>);
impl Shared {
    pub fn get(&self) -> Option<Snapshot> {
        match *self.0.lock().unwrap() {
            Link::Active(s) => Some(s),
            _ => None,
        }
    }
    pub fn power(&self) -> Link<Power> {
        match *self.0.lock().unwrap() {
            Link::Active(s) => Link::Active(s.battery),
            Link::Receiver => Link::Receiver,
            Link::Absent => Link::Absent,
        }
    }
    fn publish(&self, sample: Option<Snapshot>, adapter: bool) {
        *self.0.lock().unwrap() = match sample {
            Some(s) => Link::Active(s),
            None if adapter => Link::Receiver,
            None => Link::Absent,
        };
    }
}
// Vendor collection 4 only. Report 7 follows physical changes even when
// the settings bank still reports the stage selected by the last write.
fn stage_report(packet: [u8; 8], settings: Settings) -> Option<usize> {
    let [7, 0x11, _, stage, lo, hi, _, _] = packet else {
        return None;
    };
    let index = usize::from(stage.checked_sub(1)?);
    let code = u16::from_le_bytes([lo, hi]);
    (index < settings.count && code == settings.dpi[index] / 100 - 1).then_some(index)
}
fn watch_stages(tx: std::sync::Weak<mpsc::Sender<Action>>) {
    use std::io::Read;
    loop {
        if let Ok(path) = Receiver::collection(4)
            && let Ok(mut input) = File::open(path)
        {
            let mut buf = [0; 8];
            while input.read(&mut buf).ok() == Some(8) {
                if buf[..2] == [7, 0x11]
                    && tx
                        .upgrade()
                        .is_none_or(|tx| tx.send(Action::Stage(buf)).is_err())
                {
                    return;
                }
            }
        }
        if tx.strong_count() == 0 {
            return;
        }
        thread::sleep(Duration::from_secs(2));
    }
}
pub enum Action {
    Stage([u8; 8]),
    Select(Settings, usize),
    SyncColor(Settings),
    Bindings(
        Box<bindings::Layout>,
        Option<bindings::Keys>,
        mpsc::Sender<Result<String>>,
    ),
    Refresh,
    Apply {
        original: Settings,
        desired: Settings,
        follow: bool,
        layout: Option<Box<(bindings::Layout, Option<bindings::Keys>)>>,
    },
}
// G61 v1.0.6 decodes report 05/90 by type, not by the USB path.
// 10 carries status, not 1% or 2%. Our receiver kept emitting 11 on external power.
fn decode_power(report: [u8; 8]) -> Option<Power> {
    match report {
        [5, 0x90, 0x10, 1, ..] => Some(Power::ChargingWithoutLevel),
        [5, 0x90, 0x10, 2, ..] => Some(Power::Level(Battery {
            percent: 100,
            charging: false,
        })),
        [5, 0x90, 0x11, percent @ 0..=100, ..] => Some(Power::Level(Battery {
            percent,
            charging: false,
        })),
        _ => None,
    }
}
// G61 traces on external power: 85 -> 95 on insertion and 99 -> 88 on removal.
const POWER_INTERVAL: Duration = Duration::from_millis(750);
const POWER_JUMP: u8 = 5;
#[derive(Default)]
struct ChargeTrend {
    previous: Option<u8>,
    last_sample: Option<Instant>,
    full_since: Option<Instant>,
    peak: u8,
    // Baseline before a jump and number of consecutive elevated reports.
    rising: Option<(u8, u8)>,
    dip_since: Option<Instant>,
    samples: [u8; 5],
    last_rise: Option<Instant>,
    plugged: bool,
}
impl ChargeTrend {
    fn median(&self) -> u8 {
        let mut sorted = self.samples;
        sorted.sort_unstable();
        sorted[2]
    }

    fn observe(&mut self, percent: u8, now: Instant) -> bool {
        if self
            .last_sample
            .is_none_or(|t| now.duration_since(t) > Duration::from_secs(60))
        {
            *self = Self {
                samples: [percent; 5],
                ..Self::default()
            };
        }
        if self
            .last_sample
            .is_some_and(|t| now.duration_since(t) > Duration::from_secs(3))
        {
            self.rising = None;
            self.full_since = None;
            self.dip_since = None;
        }
        self.last_sample = Some(now);
        let previous = self.previous.replace(percent).unwrap_or(percent);
        let baseline = self.median();
        self.samples.rotate_left(1);
        self.samples[4] = percent;
        let level = self.median();

        let full = if percent == 100 {
            now.duration_since(*self.full_since.get_or_insert(now)) >= Duration::from_secs(60)
        } else {
            self.full_since = None;
            false
        };
        if !self.plugged {
            // Ignore isolated spikes and rebounds after an unusually low report.
            let (base, count) = self.rising.unwrap_or((baseline.max(previous), 0));
            self.rising = (percent.saturating_sub(base) >= POWER_JUMP).then_some((base, count + 1));
            if full || self.rising.is_some_and(|(_, n)| n >= 3) {
                self.plugged = true;
                self.rising = None;
                self.peak = level;
                self.last_rise = Some(now);
            }
            return self.plugged;
        }

        if level > self.peak || full {
            self.peak = level;
            self.last_rise = Some(now);
        }
        // A real unplug can give only a slight, sustained dip. A lone
        // 100% spike should not raise the reference point.
        let sustained_dip = if percent < self.peak {
            now.duration_since(*self.dip_since.get_or_insert(now)) >= Duration::from_secs(10)
        } else {
            self.dip_since = None;
            false
        };
        let stale = self
            .last_rise
            .is_some_and(|t| now.duration_since(t) >= Duration::from_secs(240));
        if self.peak.saturating_sub(percent) >= POWER_JUMP
            || self.peak.saturating_sub(level) >= 2
            || sustained_dip
            || stale
        {
            self.plugged = false;
            self.dip_since = None;
            self.last_rise = None;
        }
        self.plugged
    }

    fn update(&mut self, power: &mut Power) {
        match power {
            Power::Level(b) => {
                b.charging = self.observe(b.percent, Instant::now());
                b.percent = self.median();
            }
            Power::ChargingWithoutLevel => *self = Self::default(),
        }
    }
}
pub struct Client {
    pub shared: Shared,
    pub tx: Arc<mpsc::Sender<Action>>,
    pub rx: mpsc::Receiver<(bool, Result<Snapshot>)>,
}
impl Client {
    pub fn start(ctx: eframe::egui::Context) -> Self {
        let shared = Shared::default();
        let latest = shared.clone();
        let (tx, cmd) = mpsc::channel();
        let (events, rx) = mpsc::channel();
        let tx = Arc::new(tx);
        let stage_tx = Arc::downgrade(&tx);
        thread::spawn(move || watch_stages(stage_tx));
        thread::spawn(move || {
            let mut follow = follow_dpi();
            let mut last_bank = None;
            let mut live_stage = None;
            let mut action = Action::Refresh;
            let mut last_error = None;
            let mut explicit = true;
            let mut colors = ColorSync::default();
            let mut trend = ChargeTrend::default();
            let mut receiver = None;
            'worker: loop {
                if crate::session::remote() {
                    receiver = None;
                    colors.pending = None;
                    match cmd.recv_timeout(Duration::from_millis(500)) {
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        _ => action = Action::Refresh,
                    }
                    continue;
                }
                if let Action::Bindings(layout, expected, reply) = &action {
                    let _ = reply.send(bindings::apply(layout, *expected));
                }
                let mut result = if let Action::Stage(packet) = action {
                    let snapshot = latest
                        .get()
                        .or_else(|| perform_with_stage(&Action::Refresh, None, &mut receiver).ok());
                    if let Some(snapshot) = snapshot
                        && let Some(i) = stage_report(packet, snapshot.settings)
                    {
                        last_bank.get_or_insert(snapshot.settings);
                        live_stage = Some(i);
                        Ok(snapshot)
                    } else {
                        action = Action::Refresh;
                        continue;
                    }
                } else {
                    let result = perform_with_stage(&action, live_stage, &mut receiver).and_then(
                        |snapshot| {
                            if let Action::Apply {
                                follow: enabled, ..
                            } = action
                                && enabled != follow
                            {
                                save_follow(enabled)?;
                                follow = enabled;
                            }
                            Ok(snapshot)
                        },
                    );
                    let bank = result.as_ref().ok().map(|s| s.settings);
                    if result.as_ref().is_ok_and(|s| s.confirmed) {
                        live_stage = bank.map(|s| s.active);
                    } else if bank != last_bank {
                        live_stage = None;
                    }
                    last_bank = bank;
                    result
                };
                if let (Ok(s), Some(i)) = (&mut result, live_stage)
                    && i < s.settings.count
                {
                    s.settings.active = i;
                    s.confirmed = true;
                }

                // DPI events reuse the already filtered snapshot.
                if !matches!(action, Action::Stage(_))
                    && let Ok(s) = &mut result
                {
                    trend.update(&mut s.battery);
                }
                let now = result.as_ref().ok().copied();
                let error = result.as_ref().err().cloned();
                let changed = latest.get() != now || error != last_error;
                latest.publish(now, receiver.is_some());
                if error.as_deref() == Some(OFF) || receiver.is_none() {
                    trend = ChargeTrend::default();
                }
                last_error = error;
                if explicit || changed {
                    if events
                        .send((matches!(action, Action::Apply { .. }), result))
                        .is_err()
                    {
                        break;
                    }
                    ctx.request_repaint();
                }
                explicit = true;
                colors.observe(&action, follow, now.map(|s| s.settings));
                let wait = if colors.pending.is_some() {
                    Duration::from_millis(850)
                } else {
                    Duration::from_secs(if now.is_some() { 6 } else { 3 })
                };
                // Interleave short 0x90 reads on the same worker. Don't delay DPI
                // writes or reset the full settings/connection check deadline.
                let deadline = Instant::now() + wait;
                let mut current = now;
                action = loop {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    let quick =
                        remaining > POWER_INTERVAL && current.is_some() && colors.pending.is_none();
                    match cmd.recv_timeout(if quick { POWER_INTERVAL } else { remaining }) {
                        Ok(a) => break a,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break 'worker,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                    if crate::session::remote() { break Action::Refresh; }
                    if quick && let (Some(r), Some(snapshot)) = (&receiver, &mut current) {
                        let Ok(reply) = r.read_once::<8>(0x90) else {
                            continue;
                        };
                        let Some(mut power) = decode_power(reply) else {
                            continue;
                        };
                        trend.update(&mut power);
                        if snapshot.battery != power {
                            snapshot.battery = power;
                            latest.publish(Some(*snapshot), true);
                            if events.send((false, Ok(*snapshot))).is_err() {
                                break 'worker;
                            }
                            ctx.request_repaint();
                        }
                        continue;
                    }
                    explicit = false;
                    break colors
                        .pending
                        .take()
                        .map(Action::SyncColor)
                        .unwrap_or(Action::Refresh);
                };
            }
        });
        Self { shared, tx, rx }
    }
}
#[cfg(test)]
fn perform(action: &Action) -> Result<Snapshot> {
    perform_with_stage(action, None, &mut None)
}
#[derive(Default)]
struct ColorSync {
    pending: Option<Settings>,
}

impl ColorSync {
    // Bank 0x21 can lag behind the physical button even after reconnecting.
    fn observe(&mut self, action: &Action, follow: bool, current: Option<Settings>) {
        let Some(s) = current else {
            self.pending = None;
            return;
        };
        let check = matches!(action, Action::Stage(_)) || self.pending == Some(s);
        self.pending = (check
            && follow
            && matches!(action, Action::Stage(_) | Action::Refresh)
            && s.body.is_some_and(|c| c != s.colors[s.active]))
        .then_some(s);
    }
}
fn sync_color(bank: &Bank, expected: Settings, index: usize) -> Result<Option<Bank>> {
    let mut live = Settings::parse(bank)?;
    live.active = index;
    if index >= live.count
        || live != expected
        || live.body.is_none()
        || live.body == Some(live.colors[index])
    {
        return Ok(None);
    }
    // A full report also selects a stage. Send the physical selection
    // from report 7 instead of reverting to the receiver's saved stage.
    live.body = Some(live.colors[index]);
    live.patch(*bank).map(Some)
}
fn perform_with_stage(
    action: &Action,
    live_stage: Option<usize>,
    receiver: &mut Option<Receiver>,
) -> Result<Snapshot> {
    *receiver = None;
    // Keep the verified adapter visible even when the radio link is asleep.
    let r = receiver.insert(Receiver::adapter()?);
    r.linked()?;
    let battery = r.battery()?;
    let bank = r.bank()?;
    let mut current = Settings::parse(&bank)?;
    let buttons = r.buttons().unwrap_or_default();
    let mut confirmed = false;
    if let Action::SyncColor(expected) = action {
        let i = live_stage.ok_or("Нажми нижнюю кнопку DPI")?;
        if let Some(next) = sync_color(&bank, *expected, i)? {
            if r.bank()? != bank {
                return Err("Параметры DPI изменились".into());
            }
            current = r.write(&next)?;
            confirmed = true;
        } else {
            if (Settings {
                active: i,
                ..current
            }) != *expected
            {
                return Err("Параметры DPI изменились".into());
            }
        }
    }
    if let Action::Select(expected, index) = *action {
        let next = select_stage(bank, expected, live_stage, index)?;
        if r.bank()? != bank {
            return Err("Параметры DPI изменились".into());
        }
        current = r.write(&next)?;
        confirmed = true;
    }
    if let Action::Apply {
        original,
        desired,
        layout,
        ..
    } = action
    {
        if let Some(i) = live_stage
            && i < current.count
        {
            current.active = i;
        }
        if current != *original {
            return Err("Настройки мыши изменились. Обнови данные перед записью.".into());
        }
        if let Some(pair) = layout {
            pair.0.reports()?;
            if buttons != pair.1 {
                return Err("Назначения изменились. Обнови данные.".into());
            }
        }
        let next = desired.patch(bank)?;
        let write = next != bank || current.active != desired.active;
        let settings = if write {
            backup(&bank)?;
            if r.bank()? != bank {
                return Err("Настройки изменились перед записью. Обнови данные.".into());
            }
            r.write(&next)?
        } else {
            current
        };
        let buttons = if let Some(pair) = layout {
            bindings::apply_to(r, &pair.0, pair.1)
                .map_err(|e| format!("DPI применён. Проверь кнопки · {e}"))?;
            bindings::Layout::local(0, Some(&pair.0))
                .map_err(|e| format!("Профиль отправлен, ошибка локального сохранения · {e}"))?;
            r.buttons().ok().flatten()
        } else {
            buttons
        };
        return Ok(Snapshot {
            confirmed: write || live_stage.is_some(),
            battery,
            settings,
            buttons,
        });
    }
    Ok(Snapshot {
        confirmed,
        battery,
        settings: current,
        buttons,
    })
}
fn select_stage(bank: Bank, expected: Settings, live: Option<usize>, index: usize) -> Result<Bank> {
    let mut s = Settings::parse(&bank)?;
    s.active = live.unwrap_or(s.active);
    if s != expected || index >= s.count || s.body.is_none() {
        return Err("Параметры DPI изменились".into());
    }
    s.active = index;
    s.body = Some(s.colors[index]);
    s.patch(bank)
}
pub fn default_stage() -> Option<usize> {
    match fs::read(preferences().ok()?.join("default-stage"))
        .ok()?
        .as_slice()
    {
        [n @ 1..=7] => Some(usize::from(*n) - 1),
        _ => None,
    }
}
pub fn save_default_stage(index: Option<usize>) -> Result<()> {
    fs::write(
        preferences()?.join("default-stage"),
        [index.map_or(0, |i| (i + 1) as u8)],
    )
    .map_err(|e| format!("Не удалось сохранить ступень по умолчанию · {e}"))
}
fn save_follow(enabled: bool) -> Result<()> {
    fs::write(preferences()?.join("follow-dpi"), [u8::from(enabled)])
        .map_err(|e| format!("Настройки записаны, не удалось сохранить синхронизацию на ПК · {e}"))
}
pub fn follow_dpi() -> bool {
    preferences()
        .ok()
        .and_then(|p| fs::read(p.join("follow-dpi")).ok())
        .as_deref()
        == Some(&[1])
}
#[derive(Clone)]
pub struct Profile {
    pub settings: Settings,
    pub layout: Option<bindings::Layout>,
    pub follow: bool,
}
#[derive(serde::Serialize, serde::Deserialize)]
struct StoredProfile {
    bank: Vec<u8>,
    layout: bindings::Layout,
    follow: bool,
}
impl StoredProfile {
    fn encode(s: Settings, layout: bindings::Layout, follow: bool) -> Result<Self> {
        layout.reports()?;
        let mut bytes = [0; 154];
        bytes[..12].copy_from_slice(&[8, 33, 0, 0, 0, 0, 0, 0, 100, 17, 1, 23]);
        if s.body.is_some() {
            bytes[69] = 2;
        }
        bytes[152] = 165;
        Ok(Self {
            bank: s.patch(bytes)?.to_vec(),
            layout,
            follow,
        })
    }
    fn decode(self) -> Result<Profile> {
        self.layout.reports()?;
        Ok(Profile {
            settings: Settings::parse(&self.bank.try_into().map_err(|_| FORMAT)?)?,
            layout: Some(self.layout),
            follow: self.follow,
        })
    }
}
pub fn profile(slot: usize, save: Option<(Settings, bindings::Layout, bool)>) -> Result<Profile> {
    if !(1..=4).contains(&slot) {
        return Err(FORMAT.into());
    }
    let path = folder()?.join(format!("profile-{slot}.json"));
    if let Some((s, l, follow)) = save {
        let stored = StoredProfile::encode(s, l, follow)?;
        let tmp = path.with_extension("tmp");
        fs::write(
            &tmp,
            serde_json::to_vec_pretty(&stored).map_err(|e| e.to_string())?,
        )
        .and_then(|_| fs::rename(tmp, &path))
        .map_err(|e| e.to_string())?;
        return stored.decode();
    }
    if path.try_exists().map_err(|e| e.to_string())? {
        return serde_json::from_slice::<StoredProfile>(
            &fs::read(path).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?
        .decode();
    }
    let data = fs::read(path.with_extension("bin")).map_err(|_| "Нет сохранённого профиля")?;
    Ok(Profile {
        settings: Settings::parse(&data.try_into().map_err(|_| FORMAT)?)?,
        layout: None,
        follow: follow_dpi(),
    })
}
#[test]
fn combined_profile_roundtrip() {
    let s = Settings {
        count: 3,
        active: 2,
        dpi: [1900, 4500, 5400, 5600, 4000, 8000, 16000],
        rate: 2,
        colors: [[0, 180, 90]; 7],
        body: Some([0, 180, 90]),
        brightness: Some(75),
    };
    let mut layout = bindings::Layout::default();
    layout.keys[5] = [112, bindings::macro_id(5), 1, 2];
    layout.sequences[5].push(bindings::Step::default());
    let data = StoredProfile::encode(s, layout.clone(), true).unwrap();
    let p = serde_json::from_slice::<StoredProfile>(&serde_json::to_vec(&data).unwrap())
        .unwrap()
        .decode()
        .unwrap();
    assert_eq!(p.settings, s);
    assert_eq!(p.layout, Some(layout.clone()));
    assert!(p.follow);
    layout.keys[0] = layout.keys[1];
    assert!(StoredProfile::encode(s, layout, true).is_err());
}
pub fn previous() -> Result<Settings> {
    let path = fs::read_dir(backups()?)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|f| f.path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|s| s.to_string_lossy().starts_with("2610-"))
                && p.extension().is_some_and(|s| s == "bin")
        })
        .max()
        .ok_or("Нет резервных копий")?;
    let data = fs::read(path).map_err(|e| e.to_string())?;
    Settings::parse(&data.try_into().map_err(|_| FORMAT)?)
}
#[test]
fn verify_all_stages_including_inactive_colors() {
    let mut bank = [0; 154];
    bank[..12].copy_from_slice(&[8, 33, 0, 0, 0, 0, 0, 0, 100, 17, 3, 0x33]);
    bank[152] = 165;
    let mut s = Settings::parse(&bank).unwrap();
    s.dpi[..3].copy_from_slice(&[1900, 4500, 5400]);
    s.colors[..3].copy_from_slice(&[[0, 255, 0], [0, 0, 255], [255, 0, 0]]);
    let expected = s.patch(bank).unwrap();
    assert_eq!(verify_bank(&expected, &expected).unwrap(), s);
    for (i, code) in [18, 44, 53].into_iter().enumerate() {
        assert_eq!(
            stage_report([7, 17, 3, i as u8 + 1, code, 0, 0, 0], s),
            Some(i)
        );
    }
    assert_eq!(stage_report([7, 17, 3, 4, 0, 0, 0, 0], s), None);
    assert_eq!(stage_report([7, 17, 3, 2, 18, 0, 0, 0], s), None);
    for i in 0..3 {
        let mut changed = expected;
        changed[45 + 3 * i] ^= 1;
        assert!(
            verify_bank(&expected, &changed)
                .unwrap_err()
                .contains(&format!("Цвет DPI {}", i + 1))
        );
        changed = expected;
        changed[13 + 2 * i] ^= 1;
        assert!(verify_bank(&expected, &changed).is_err());
    }
}
#[test]
fn g61_power_type_distinguishes_status_from_percentage() {
    let report = |kind, value| decode_power([5, 0x90, kind, value, 0, 0, 0, 0]);
    assert_eq!(report(0x10, 1), Some(Power::ChargingWithoutLevel));
    assert_eq!(
        report(0x10, 2),
        Some(Power::Level(Battery {
            percent: 100,
            charging: false
        }))
    );
    assert_eq!(
        report(0x11, 1),
        Some(Power::Level(Battery {
            percent: 1,
            charging: false
        }))
    );
    assert_eq!(
        report(0x11, 0x58),
        Some(Power::Level(Battery {
            percent: 88,
            charging: false
        }))
    );
    assert_eq!(report(0x11, 101), None);
    assert_eq!(report(0x10, 0), None);
}
#[test]
fn pulsar_rejects_noise_and_short_spikes() {
    let mut trend = ChargeTrend::default();
    let t = Instant::now();
    for (i, percent) in [
        90, 91, 90, 91, 91, 92, 91, 99, 100, 91, 90, 89, 90, 82, 90, 91, 90, 91,
    ]
    .into_iter()
    .enumerate()
    {
        assert!(!trend.observe(percent, t + Duration::from_secs(i as u64)));
    }
    let mut trend = ChargeTrend::default();
    for i in 0..130 {
        assert!(!trend.observe(99 + (i % 2) as u8, t + Duration::from_secs(i)));
    }
}
#[test]
fn pulsar_slow_growth_does_not_trigger_charging() {
    let t = Instant::now();
    let mut trend = ChargeTrend::default();
    for sec in 0..100 {
        assert!(!trend.observe(89 + (sec / 10) as u8, t + Duration::from_secs(sec)));
    }
}
#[test]
fn pulsar_small_dip_requires_confirmation() {
    let t = Instant::now();
    for drop in [1, 2] {
        let mut trend = ChargeTrend::default();
        for (i, level) in [80, 90, 90, 90, 89, 90, 89, 90].into_iter().enumerate() {
            assert_eq!(
                trend.observe(level, t + Duration::from_secs(i as u64)),
                i >= 3
            );
        }
        for sec in 8..=20 {
            assert_eq!(
                trend.observe(90 - drop, t + Duration::from_secs(sec)),
                sec < if drop == 1 { 18 } else { 10 }
            );
        }
    }
}
#[test]
fn pulsar_stable_partial_charge_expires() {
    let t = Instant::now();
    let mut trend = ChargeTrend::default();
    trend.observe(80, t);
    for sec in 1..=245 {
        assert_eq!(
            trend.observe(91, t + Duration::from_secs(sec)),
            (3..243).contains(&sec)
        );
    }
}
#[test]
fn pulsar_continuous_full_charge_without_a_rising_edge() {
    let mut trend = ChargeTrend::default();
    let t = Instant::now();
    for sec in 0..=360 {
        assert_eq!(trend.observe(100, t + Duration::from_secs(sec)), sec >= 60);
    }
    assert!(trend.observe(99, t + Duration::from_secs(361)));
    assert!(!trend.observe(90, t + Duration::from_secs(362)));
    assert!(!trend.observe(100, t + Duration::from_secs(500)));
}
#[test]
fn pulsar_live_trace_filters_noise_but_keeps_power_edges() {
    let mut trend = ChargeTrend::default();
    for (connected, levels) in [
        (false, &[90, 89, 92, 90, 91, 90, 91, 90, 89][..]),
        (true, &[98, 99, 98, 99, 98, 99, 98, 99, 98, 100, 99]),
        (false, &[88, 90, 91, 90, 91, 90, 91, 90]),
    ] {
        for (i, &percent) in levels.iter().enumerate() {
            let mut p = Power::Level(Battery {
                percent,
                charging: false,
            });
            trend.update(&mut p);
            assert_eq!(p.charging(), connected && i >= 2);
            let Power::Level(b) = p else { unreachable!() };
            if i == 2 && connected {
                assert_eq!(b.percent, 98);
            }
            if percent == 92 || percent == 100 {
                assert_ne!(b.percent, percent);
            }
        }
    }
}
#[test]
#[ignore = "requires connecting and disconnecting external power on a Pulsar"]
fn live_pulsar_power() {
    let receiver = Receiver::connect().unwrap();
    let mut trend = ChargeTrend::default();
    let mut last = None;
    for tick in 0..90 {
        if let Ok(mut power) = receiver.battery() {
            trend.update(&mut power);
            if last != Some(power) {
                println!("{tick}: {power:?}");
                last = Some(power);
            }
        }
        thread::sleep(POWER_INTERVAL);
    }
    assert!(last.is_some(), "No power reports received");
}
#[test]
fn startup_waits_for_first_physical_stage_before_changing_shell_rgb() {
    let mut bank = [0; 154];
    bank[..12].copy_from_slice(&[8, 33, 0, 0, 0, 0, 0, 0, 100, 17, 3, 0x13]);
    bank[152] = 165;
    bank[69] = 2;
    bank[45..48].copy_from_slice(&[255, 221, 0]);
    bank[73..76].copy_from_slice(&[19, 181, 161]);
    let initial = Settings::parse(&bank).unwrap();
    let mut state = ColorSync::default();
    state.observe(&Action::Refresh, false, Some(initial));
    assert!(state.pending.is_none());
    state.observe(&Action::Refresh, true, None);
    state.observe(&Action::Refresh, true, Some(initial));
    assert!(state.pending.is_none());
    state.observe(
        &Action::Stage([7, 17, 3, 1, 0, 0, 0, 0]),
        true,
        Some(initial),
    );
    let target = state.pending.take().unwrap();
    state.observe(&Action::Refresh, true, Some(initial));
    assert!(state.pending.is_none());
    let updated = sync_color(&bank, target, initial.active).unwrap().unwrap();
    let mut expected = bank;
    expected[73..76].copy_from_slice(&[255, 221, 0]);
    assert_eq!(updated, expected);
    state.observe(&Action::Refresh, true, None);
    state.observe(
        &Action::Refresh,
        true,
        Some(Settings::parse(&updated).unwrap()),
    );
    assert!(state.pending.is_none());
    bank[11] = 0x23;
    let later = Settings::parse(&bank).unwrap();
    assert!(sync_color(&bank, target, later.active).unwrap().is_none());
}
#[test]
fn shell_brightness_changes_only_the_level_and_survives_dpi_selection() {
    let mut bank = [0; 154];
    bank[..12].copy_from_slice(&[8, 33, 0, 0, 0, 0, 0, 0, 100, 17, 3, 0x33]);
    bank[152] = 165;
    bank[69] = 2;
    bank[72] = 0x42;
    bank[73..76].copy_from_slice(&[19, 181, 161]);
    let mut s = Settings::parse(&bank).unwrap();
    assert_eq!(s.brightness, Some(100));
    for level in 1..=4 {
        s.brightness = Some(level * 25);
        let next = s.patch(bank).unwrap();
        let mut expected = bank;
        expected[72] = (level << 4) | 2;
        assert_eq!(next, expected);
        assert_eq!(verify_bank(&expected, &next).unwrap(), s);
        assert_eq!(select_stage(next, s, None, 1).unwrap()[72], expected[72]);
        assert_eq!(sync_color(&next, s, 2).unwrap().unwrap()[72], expected[72]);
    }
    s.brightness = Some(55);
    assert!(s.patch(bank).is_err());
    bank[72] = 0;
    assert_eq!(Settings::parse(&bank).unwrap().brightness, None);
}
#[test]
fn body_follows_only_verified_stage_and_preserves_other_fields() {
    let mut bank = [0; 154];
    bank[..12].copy_from_slice(&[8, 33, 0, 0, 0, 0, 0, 0, 100, 17, 3, 0x33]);
    bank[152] = 165;
    bank[69] = 2;
    bank[72..76].copy_from_slice(&[0x40, 0, 255, 130]);
    bank[48..51].copy_from_slice(&[0, 0, 255]);
    bank[101] = 74;
    let mut expected = Settings::parse(&bank).unwrap();
    assert_eq!(expected.body, Some([0, 255, 130]));
    expected.active = 1;
    let after = sync_color(&bank, expected, 1).unwrap().unwrap();
    let mut wanted = bank;
    wanted[11] = 0x23;
    wanted[73..76].copy_from_slice(&[0, 0, 255]);
    assert_eq!(after, wanted);
    let saved = Settings::parse(&bank).unwrap();
    let mut snapshot = Snapshot {
        settings: saved,
        battery: Power::Level(Battery {
            percent: 75,
            charging: false,
        }),
        buttons: None,
        confirmed: false,
    };
    assert!(matches!(
        snapshot.taskbar_action(Some(1)),
        Some(Action::Select(_, 1))
    ));
    assert!(matches!(
        snapshot.taskbar_action(None),
        Some(Action::Select(_, 2))
    ));
    snapshot.confirmed = true;
    assert!(matches!(
        snapshot.taskbar_action(Some(1)),
        Some(Action::Select(_, 1))
    ));
    assert!(matches!(
        snapshot.taskbar_action(Some(6)),
        Some(Action::SyncColor(_))
    ));
    snapshot.settings.body = Some(saved.colors[2]);
    assert!(snapshot.taskbar_action(Some(2)).is_none());
    assert_eq!(select_stage(bank, saved, None, 1).unwrap(), wanted);
    assert!(select_stage(bank, saved, None, 3).is_err());
    assert!(select_stage(bank, saved, Some(1), 0).is_err());
    assert_eq!(
        sync_color(&after, Settings::parse(&after).unwrap(), 1).unwrap(),
        None
    );
    bank[48] = 123;
    assert_eq!(sync_color(&bank, expected, 1).unwrap(), None);
    bank[69] = 1;
    assert_eq!(sync_color(&bank, expected, 1).unwrap(), None);
}
#[test]
fn patch_preserves_other_bytes() {
    let mut b = [0; 154];
    b[..12].copy_from_slice(&[8, 33, 0, 0, 0, 0, 0, 0, 100, 17, 3, 55]);
    b[13..27].copy_from_slice(&[41, 0, 44, 0, 53, 0, 55, 0, 39, 0, 79, 0, 159, 0]);
    b[152] = 165;
    b[99] = 123;
    let mut s = Settings::parse(&b).unwrap();
    assert_eq!((s.dpi[s.active], RATES[s.rate]), (5400, 500));
    s.rate = 0;
    assert!(s.patch(b).is_err());
    for rate in 1..=3 {
        s.rate = rate;
        assert_eq!(s.patch(b).unwrap()[10], rate as u8 + 1);
    }
    s.dpi[3] = 5700;
    s.rate = 3;
    let mut expected = b;
    expected[10] = 4;
    expected[19] = 56;
    assert_eq!(s.patch(b).unwrap(), expected);
    s.count = 4;
    s.active = 3;
    s.colors[1] = [25, 50, 75];
    expected[11] = 0x44;
    expected[48..51].copy_from_slice(&[25, 50, 75]);
    assert_eq!(s.patch(b).unwrap(), expected);
    assert_eq!(Settings::parse(&expected).unwrap(), s);
    s.dpi[0] = 0;
    assert!(s.patch(b).is_err());
    b[9] = 19;
    assert!(Settings::parse(&b).is_err());
}

// G61 v2 stores up to 12 records. Import only unambiguous, mirrored DPI tables.
// Never send a vendor profile file to HID or modify the vendor's data.
pub struct G61 {
    pub index: usize,
    pub id: [u8; 4],
    pub name: String,
    pub bindings: [String; 6],
    pub dpi: [u16; 7],
    pub colors: [[u8; 3]; 7],
}
fn g61_binding(entry: &[u8]) -> String {
    let code = entry[0];
    match (entry[3], code) {
        (1, 0x11) => "Левая кнопка".into(),
        (1, 0x13) => "Правая кнопка".into(),
        (1, 0x12) => "Средняя кнопка".into(),
        (1, 0x14) => "Вперёд".into(),
        (1, 0x15) => "Назад".into(),
        (2, 0xa0) if entry[29] != 0 && entry[28] == 0 && entry[30..36].iter().all(|v| *v == 0) => {
            key_name(entry[29])
        }
        (8, 0xae) => "Заводское назначение (08 AE)".into(),
        _ => format!("Код G61 · {:02X} {code:02X}", entry[3]),
    }
}
fn key_name(vk: u8) -> String {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    match vk {
        0x70..=0x87 => return format!("F{}", vk - 0x70 + 1),
        b'0'..=b'9' | b'A'..=b'Z' => return char::from(vk).to_string(),
        _ => {}
    }
    let mut name = [0u16; 80];
    let len = unsafe {
        let scan = MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC_EX);
        if scan == 0 {
            0
        } else {
            let param = ((scan & 255) << 16) | if scan >> 8 == 0xe0 { 1 << 24 } else { 0 };
            GetKeyNameTextW(param as i32, name.as_mut_ptr(), name.len() as i32)
        }
    };
    if len > 0 {
        String::from_utf16_lossy(&name[..len as usize])
    } else {
        format!("VK {vk:02X}")
    }
}
pub fn selected_g61() -> Option<[u8; 4]> {
    let path = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("BY-COMBO3/curid.dct");
    fs::read(path).ok()?.try_into().ok()
}
fn decode_g61(data: &[u8]) -> Vec<G61> {
    const RECORD: usize = 56724;
    const TABLE: usize = 33768;
    const STRIDE: usize = 10496;
    if data.len() != 12 * RECORD {
        return vec![];
    }
    data.chunks_exact(RECORD)
        .enumerate()
        .filter_map(|(index, r)| {
            if r[4..8] != [0x98, 0x77, 0xfb, 0xfc] || r[33932..33936] != [7, 0, 0, 0] {
                return None;
            }
            let table = &r[TABLE..TABLE + 7 * 16];
            if !(1..=2).all(|j| &r[TABLE + j * STRIDE..TABLE + j * STRIDE + table.len()] == table) {
                return None;
            }
            let mut dpi = [0; 7];
            let mut colors = [[0; 3]; 7];
            for (i, entry) in table.chunks_exact(16).enumerate() {
                let v = u32::from_le_bytes(entry[..4].try_into().ok()?);
                if !(100..=16000).contains(&v) || v % 100 != 0 || entry[..4] != entry[4..8] {
                    return None;
                }
                dpi[i] = v as u16;
                colors[i].copy_from_slice(&entry[8..11]);
            }
            Some(G61 {
                index: index + 1,
                id: r[8..12].try_into().ok()?,
                name: String::from_utf16_lossy(
                    &r[532..596]
                        .chunks_exact(2)
                        .map(|b| u16::from_le_bytes([b[0], b[1]]))
                        .take_while(|c| *c != 0)
                        .collect::<Vec<_>>(),
                ),
                bindings: std::array::from_fn(|i| {
                    let offset = 35004 + i * 88;
                    g61_binding(&r[offset..offset + 88])
                }),
                dpi,
                colors,
            })
        })
        .collect()
}
pub fn g61_profiles() -> Vec<G61> {
    let Some(root) = std::env::var_os("LOCALAPPDATA") else {
        return vec![];
    };
    let path = PathBuf::from(root).join("BY-COMBO3").join("pro.dct");
    if fs::metadata(&path).map(|m| m.len()).ok() != Some(680688) {
        return vec![];
    }
    fs::read(path)
        .map(|data| decode_g61(&data))
        .unwrap_or_default()
}
#[test]
#[ignore = "requires installed G61 with local profiles"]
fn live_g61() {
    let p = g61_profiles();
    assert!(!p.is_empty());
    for s in p {
        println!(
            "G61 profile {} {} {:?} selected {}",
            s.index,
            s.name,
            s.bindings,
            Some(s.id) == selected_g61()
        );
    }
}
#[test]
fn reject_invalid_g61() {
    assert!(decode_g61(&[]).is_empty());
    assert!(decode_g61(&vec![0; 680688]).is_empty());
}
#[test]
fn read_g61_shortcut() {
    let mut entry = [0; 88];
    entry[0] = 0xa0;
    entry[3] = 2;
    entry[29] = 0x74;
    assert_eq!(g61_binding(&entry), "F5");
    entry[29] = 0x70;
    assert_eq!(g61_binding(&entry), "F1");
    entry[28] = 1;
    assert_ne!(g61_binding(&entry), "F1");
}
