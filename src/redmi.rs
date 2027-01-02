//! REDMI Buds 8 Active. Passive Google Fast Pair battery notifications.
//! Classic Bluetooth is the connection authority, not the presence of an advert.
use crate::battery::Battery;
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};
use windows::{
    Devices::Bluetooth::Advertisement::{
        BluetoothLEAdvertisementReceivedEventArgs as Args,
        BluetoothLEAdvertisementWatcher as Watcher, BluetoothLEScanningMode,
    },
    Foundation::TypedEventHandler,
    Storage::Streams::DataReader,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};
use windows_sys::Win32::Devices::Bluetooth::*;

const TTL: Duration = Duration::from_secs(18);
type Levels = [Option<Battery>; 3];

fn decode(data: &[u8]) -> Option<Levels> {
    // Service data FE2C: flags, length-prefixed filter/salt, battery field.
    let mut fields = data.strip_prefix(&[0x2c, 0xfe, 0])?;
    while let Some((&header, rest)) = fields.split_first() {
        let (values, next) = rest.split_at_checked((header >> 4) as usize)?;
        if matches!(header, 0x33 | 0x34) {
            let values: [u8; 3] = values.try_into().ok()?;
            if values.iter().any(|v| matches!(v & 127, 101..=126)) {
                return None;
            }
            return Some(values.map(|v| {
                (v & 127 <= 100).then_some(Battery {
                    percent: v & 127,
                    charging: v & 128 != 0,
                })
            }));
        }
        fields = next;
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct Pair {
    address: u64,
    connected: bool,
}

fn paired() -> Option<Pair> {
    // Enumerate the Windows cache only. Do not start discovery or reconnect.
    unsafe {
        let mut params: BLUETOOTH_DEVICE_SEARCH_PARAMS = std::mem::zeroed();
        params.dwSize = size_of_val(&params) as _;
        params.fReturnAuthenticated = 1;
        params.fReturnRemembered = 1;
        params.fReturnConnected = 1;
        let mut info: BLUETOOTH_DEVICE_INFO = std::mem::zeroed();
        info.dwSize = size_of_val(&info) as _;
        let h = BluetoothFindFirstDevice(&params, &mut info);
        if h.is_null() {
            return None;
        }
        let mut found = None;
        loop {
            let name = String::from_utf16_lossy(&info.szName);
            if name
                .trim_end_matches('\0')
                .eq_ignore_ascii_case("REDMI Buds 8 Active")
                && (info.fAuthenticated != 0 || info.fRemembered != 0)
            {
                let pair = Pair {
                    address: info.Address.Anonymous.ullLong,
                    connected: info.fConnected != 0,
                };
                found = Some(pair);
                if pair.connected {
                    break;
                }
            }
            if BluetoothFindNextDevice(h, &mut info) == 0 {
                break;
            }
        }
        BluetoothFindDeviceClose(h);
        found
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct State {
    pub output: crate::headset::audio::Output,
    pub address: Option<u64>,
    pub connected: bool,
    pub levels: Levels,
    pub saved_case: Option<u8>,
    pub scan_error: bool,
}

impl State {
    pub(crate) fn active_buds(self) -> [Option<Battery>; 2] {
        let [left, right, _] = self.levels;
        let buds = [left, right];
        if buds.iter().flatten().any(|b| !b.charging) {
            buds.map(|v| v.filter(|b| !b.charging))
        } else {
            buds
        }
    }
}

fn cache(address: u64) -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("my-devices")
            .join(format!("redmi-{address:012x}-case.txt")),
    )
}

#[derive(Default)]
struct Monitor {
    pair: Option<Pair>,
    last: Option<Instant>,
    state: State,
}

impl Monitor {
    fn update(&mut self, pair: Option<Pair>, sample: Option<Levels>, now: Instant) -> Option<u8> {
        if self.pair.map(|p| p.address) != pair.map(|p| p.address) {
            self.last = None;
            self.state.levels = [None; 3];
            self.state.saved_case = None;
            if let Some(p) = pair {
                self.state.saved_case = cache(p.address)
                    .and_then(|path| fs::read_to_string(path).ok())
                    .and_then(|v| v.trim().parse::<u8>().ok())
                    .filter(|v| *v <= 100);
            }
        }
        self.pair = pair;
        self.state.address = pair.filter(|p| p.connected).map(|p| p.address);
        self.state.connected = self.state.address.is_some();
        if let Some(levels) = sample {
            self.last = Some(now);
            self.state.levels = levels;
            if let Some(value) = levels[2]
                && self.state.saved_case != Some(value.percent)
            {
                self.state.saved_case = Some(value.percent);
                return Some(value.percent);
            }
        } else if self.last.is_some_and(|t| now.duration_since(t) > TTL) {
            self.state.levels = [None; 3];
            self.last = None;
        }
        None
    }
}

// On this model the observed random BLE address shares the low 32 bits
// with its paired Classic address. Ignore unrelated nearby Fast Pair devices.
fn matches_pair(address: u64, pair: Pair) -> bool {
    address as u32 == pair.address as u32
}

fn listen(
    tx: mpsc::SyncSender<(u64, Levels)>,
    target: Arc<Mutex<Option<Pair>>>,
) -> windows::core::Result<(Watcher, i64)> {
    let w = Watcher::new()?;
    w.SetScanningMode(BluetoothLEScanningMode::Passive)?;
    let token = w.Received(&TypedEventHandler::<Watcher, Args>::new(move |_, args| {
        let Some(args) = args.as_ref() else {
            return Ok(());
        };
        let address = args.BluetoothAddress()?;
        if !target
            .lock()
            .ok()
            .and_then(|g| *g)
            .is_some_and(|p| matches_pair(address, p))
        {
            return Ok(());
        }
        for part in args.Advertisement()?.GetSectionsByType(0x16)? {
            let b = part.Data()?;
            let mut data = vec![0; b.Length()? as usize];
            DataReader::FromBuffer(&b)?.ReadBytes(&mut data)?;
            if let Some(levels) = decode(&data) {
                let _ = tx.try_send((address, levels));
            }
        }
        Ok(())
    }))?;
    w.Start()?;
    Ok((w, token))
}

#[derive(Clone)]
pub(crate) struct Watch {
    state: Arc<Mutex<State>>,
    _stop: mpsc::Sender<()>,
}
impl Watch {
    pub fn read(&self) -> State {
        self.state.lock().map(|v| *v).unwrap_or_default()
    }
    pub fn new(ctx: eframe::egui::Context) -> Self {
        let state = Arc::new(Mutex::new(State::default()));
        let out = state.clone();
        let (stop, quit) = mpsc::channel();
        if std::thread::Builder::new()
            .name("redmi-ble".into())
            .spawn(move || {
                if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
                    out.lock().unwrap().scan_error = true;
                    ctx.request_repaint();
                    return;
                }
                run(&ctx, &out, quit);
                unsafe { RoUninitialize() }
            })
            .is_err()
        {
            state.lock().unwrap().scan_error = true;
        }
        Self { state, _stop: stop }
    }
}

fn run(ctx: &eframe::egui::Context, out: &Mutex<State>, quit: mpsc::Receiver<()>) {
    use windows::Devices::Bluetooth::Advertisement::BluetoothLEAdvertisementWatcherStatus as Status;
    let (tx, rx) = mpsc::sync_channel(32);
    let target = Arc::new(Mutex::new(None));
    let mut monitor = Monitor::default();
    let mut watcher: Option<(Watcher, i64)> = None;
    let mut tick = 0u32;
    loop {
        if tick.is_multiple_of(4) {
            let pair = paired();
            *target.lock().unwrap() = pair;
            monitor.update(pair, None, Instant::now());
            if watcher
                .as_ref()
                .is_some_and(|(w, _)| w.Status().ok() != Some(Status::Started))
                || pair.is_none()
            {
                if let Some((w, t)) = watcher.take() {
                    let _ = w.RemoveReceived(t);
                    let _ = w.Stop();
                }
            }
            if watcher.is_none() && pair.is_some() {
                watcher = listen(tx.clone(), target.clone()).ok();
            }
            monitor.state.scan_error = pair.is_some() && watcher.is_none();
        }
        if tick.is_multiple_of(2) {
            monitor.state.output =
                crate::headset::audio::default_output(monitor.state.address).unwrap_or_default();
        }
        for (address, levels) in rx.try_iter() {
            if let Some(p) = monitor.pair
                && matches_pair(address, p)
                && let Some(percent) = monitor.update(Some(p), Some(levels), Instant::now())
                && let Some(path) = cache(p.address)
            {
                let _ = fs::create_dir_all(path.parent().unwrap());
                let _ = fs::write(path, percent.to_string());
            }
        }
        if *out.lock().unwrap() != monitor.state {
            *out.lock().unwrap() = monitor.state;
            ctx.request_repaint();
        }
        if !matches!(
            quit.recv_timeout(Duration::from_millis(750)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            break;
        }
        tick = tick.wrapping_add(1);
    }
    if let Some((w, t)) = watcher {
        let _ = w.RemoveReceived(t);
        let _ = w.Stop();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fast_pair() {
        let mut packet = [
            0x2c, 0xfe, 0, 0x40, 0, 0, 0, 0, 0x11, 0, 0x33, 0xe4, 0x64, 0x42,
        ];
        let levels = decode(&packet).unwrap();
        assert!(levels[0].unwrap().charging);
        assert!(!levels[1].unwrap().charging);
        assert_eq!(levels[2].unwrap().percent, 66);
        packet[10..].copy_from_slice(&[0x34, 0x64, 0xe4, 0xff]);
        let right = decode(&packet).unwrap();
        assert!(right[1].unwrap().charging);
        assert_eq!(right[2], None);
        assert!(decode(&packet[..13]).is_none());
        packet[11] = 101;
        assert!(decode(&packet).is_none());
        let pair = Pair {
            address: 0x123456789abc,
            connected: true,
        };
        assert!(!matches_pair(0xaaaabbbbcccc, pair));
        assert!(matches_pair(0xaaaa56789abc, pair));
        let mut m = Monitor {
            pair: Some(pair),
            ..Default::default()
        };
        let t = Instant::now();
        assert_eq!(m.update(Some(pair), Some(levels), t), Some(66));
        assert_eq!(m.update(Some(pair), Some(right), t), None);
        m.update(Some(pair), None, t + TTL + Duration::from_secs(1));
        assert_eq!(m.state.levels, [None; 3]);
        assert_eq!(m.state.saved_case, Some(66));
    }

    #[test]
    #[ignore = "requires connected REDMI stereo endpoint"]
    fn live_audio() {
        use crate::headset::audio::{self, Change, State};
        let pair = paired().filter(|p| p.connected).unwrap();
        let buds = audio::redmi(pair.address, Change::Read).unwrap();
        println!("Redmi {buds:?}, HATOR {:?}", audio::update(false, Change::Read));
        assert!(matches!(buds, State::Active { .. }));
    }

    #[test]
    #[ignore = "paired REDMI required"]
    fn live() {
        let w = Watch::new(Default::default());
        for _ in 0..14 {
            std::thread::sleep(Duration::from_secs(1));
            let s = w.read();
            println!("{s:?}");
            if s.connected && s.levels[0].is_some() && s.levels[1].is_some() {
                return;
            }
        }
        panic!("No matching advertisement");
    }
}
