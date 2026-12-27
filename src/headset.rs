//! HATOR Hyperpunk 3 Wireless broadcasts its level in BLE manufacturer data.
//! Passive scanning needs neither pairing nor a GATT/audio connection.
pub mod audio;
mod auth;
pub mod control;
use crate::battery::Battery;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use windows::Devices::Bluetooth::Advertisement::{
    BluetoothLEAdvertisementReceivedEventArgs as Args, BluetoothLEAdvertisementWatcher as Watcher,
    BluetoothLEScanningMode,
};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::DataReader;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};

const HATOR: u16 = 0xe422;
const TTL: Duration = Duration::from_secs(65);

// Windows strips the two company bytes. Model 12 is big endian and the
// first battery byte is therefore at 12, not 14 as in a full RCSP frame.
fn decode(data: &[u8]) -> Option<Battery> {
    if data.len() != 27 || data[..4] != [0, 1, 0, 12] {
        return None;
    }
    let percent = data[12] & 0x7f;
    (percent <= 100).then_some(Battery {
        percent,
        charging: data[12] & 0x80 != 0,
    })
}

fn advertisement(args: &Args) -> windows::core::Result<Option<Battery>> {
    let parts = args
        .Advertisement()?
        .GetManufacturerDataByCompanyId(HATOR)?;
    for i in 0..parts.Size()? {
        let buffer = parts.GetAt(i)?.Data()?;
        if buffer.Length()? != 27 {
            continue;
        }
        let mut bytes = [0u8; 27];
        DataReader::FromBuffer(&buffer)?.ReadBytes(&mut bytes)?;
        if let Some(sample) = decode(&bytes) {
            return Ok(Some(sample));
        }
    }
    Ok(None)
}

type Address = (u64, windows::Devices::Bluetooth::BluetoothAddressType);
static LAST_ADDRESS: std::sync::Mutex<Option<(Instant, Address)>> = std::sync::Mutex::new(None);
fn recent_address() -> Option<Address> {
    LAST_ADDRESS
        .lock()
        .ok()?
        .as_ref()
        .filter(|(t, _)| t.elapsed() < Duration::from_secs(25))
        .map(|(_, a)| *a)
}
fn locate() -> windows::core::Result<
    Option<(
        Battery,
        u64,
        windows::Devices::Bluetooth::BluetoothAddressType,
    )>,
> {
    let watcher = Watcher::new()?;
    watcher.SetScanningMode(BluetoothLEScanningMode::Passive)?;
    let (tx, rx) = mpsc::sync_channel(1);
    let token = watcher.Received(&TypedEventHandler::<Watcher, Args>::new(move |_, args| {
        if let Some(args) = args.as_ref() {
            if let Ok(Some(sample)) = advertisement(args) {
                if let (Ok(address), Ok(kind)) =
                    (args.BluetoothAddress(), args.BluetoothAddressType())
                {
                    let _ = tx.try_send((sample, address, kind));
                }
            }
        }
        Ok(())
    }))?;
    let result = watcher
        .Start()
        .map(|_| rx.recv_timeout(Duration::from_secs(8)).ok());
    let _ = watcher.Stop();
    let _ = watcher.RemoveReceived(token);
    if let Ok(Some((_, address, kind))) = &result
        && let Ok(mut cache) = LAST_ADDRESS.lock()
    {
        *cache = Some((Instant::now(), (*address, *kind)));
    }
    result
}
fn scan() -> windows::core::Result<Option<Battery>> {
    Ok(locate()?.map(|v| v.0))
}

pub struct Watch {
    rx: Receiver<(Instant, Battery)>,
    last: Option<(Instant, Battery)>,
    _stop: mpsc::Sender<()>,
}
impl Watch {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let (stop, quit) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("headset-ble".into())
            .spawn(move || {
                if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
                    return;
                }
                loop {
                    if let Ok(Some(sample)) = scan() {
                        if tx.send((Instant::now(), sample)).is_err() {
                            break;
                        }
                    }
                    if !matches!(
                        quit.recv_timeout(Duration::from_secs(4)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                }
                unsafe { RoUninitialize() }
            });
        Self {
            rx,
            last: None,
            _stop: stop,
        }
    }
    pub fn sample(&mut self) -> Option<Battery> {
        if let Some(update) = self.rx.try_iter().last() {
            self.last = Some(update)
        }
        self.last
            .filter(|(time, _)| time.elapsed() < TTL)
            .map(|(_, sample)| sample)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filters_model_length_and_invalid_levels() {
        let mut bytes = [0; 27];
        bytes[..4].copy_from_slice(&[0, 1, 0, 12]);
        bytes[12] = 0x50;
        assert_eq!(
            decode(&bytes),
            Some(Battery {
                percent: 80,
                charging: false
            })
        );
        // Observed on Hyperpunk 3 before and after attaching power at 70%.
        bytes[12] = 0x46;
        assert_eq!(
            decode(&bytes),
            Some(Battery {
                percent: 70,
                charging: false
            })
        );
        bytes[12] = 0xc6;
        assert_eq!(
            decode(&bytes),
            Some(Battery {
                percent: 70,
                charging: true
            })
        );
        assert_eq!(decode(&bytes[..13]), None);
        bytes[12] = 0xff;
        assert_eq!(decode(&bytes), None);
        bytes[12] = 80;
        bytes[3] = 11;
        assert_eq!(decode(&bytes), None);
    }
    #[test]
    fn expired_sample_clears_and_same_level_can_return() {
        let (tx, rx) = mpsc::channel();
        let (stop, _) = mpsc::channel();
        let battery = Battery {
            percent: 80,
            charging: false,
        };
        let mut watch = Watch {
            rx,
            last: Some((Instant::now() - TTL, battery)),
            _stop: stop,
        };
        assert_eq!(watch.sample(), None);
        tx.send((Instant::now(), battery)).unwrap();
        assert_eq!(watch.sample(), Some(battery));
    }
    #[test]
    #[ignore = "requires Hyperpunk 3 BLE advertisements"]
    fn live_headset() {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.unwrap();
        let sample = scan();
        unsafe { RoUninitialize() }
        println!("HATOR {:?}", sample.unwrap().expect("no advertisement"));
    }
}
