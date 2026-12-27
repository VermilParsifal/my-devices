//! RCSP controls used by HATOR Headset Hub (https://hator.io/legacy/).
use std::{
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};
use windows::{
    Devices::Bluetooth::{BluetoothLEDevice, GenericAttributeProfile::*},
    Foundation::TypedEventHandler,
    Storage::Streams::{DataReader, DataWriter},
    Win32::Security::Cryptography::*,
    core::GUID,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn uuid(short: u16) -> GUID {
    GUID::from_u128(((short as u128) << 96) | 0x0000_1000_8000_00805f9b34fb)
}
struct Link {
    device: BluetoothLEDevice,
    service: GattDeviceService,
    wr: GattCharacteristic,
    nt: GattCharacteristic,
    token: i64,
    rx: Receiver<Vec<u8>>,
    buf: Vec<u8>,
}
impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.nt.RemoveValueChanged(self.token);
        let _ = self.service.Close();
        let _ = self.device.Close();
    }
}
fn success(status: GattCommunicationStatus) -> Result<()> {
    match status {
        GattCommunicationStatus::Success => Ok(()),
        GattCommunicationStatus::Unreachable => {
            Err("Windows не удалось связаться с HATOR по Bluetooth LE.".into())
        }
        GattCommunicationStatus::AccessDenied => {
            Err("Windows запретила доступ к Bluetooth LE.".into())
        }
        _ => Err("Ошибка протокола Bluetooth LE.".into()),
    }
}
fn explain(err: Box<dyn std::error::Error>, stage: &str) -> Box<dyn std::error::Error> {
    match err.downcast_ref::<mpsc::RecvTimeoutError>() {
        Some(mpsc::RecvTimeoutError::Timeout) => {
            format!("Нет ответа по Bluetooth LE за 3 с · {stage}.").into()
        }
        Some(mpsc::RecvTimeoutError::Disconnected) => "Соединение с гарнитурой прервано.".into(),
        None => err,
    }
}
impl Link {
    fn connect(cached: bool) -> Result<Self> {
        const NO_SIGNAL: &str = "За 8 с не получен сигнал Bluetooth LE от HATOR. Проверь Bluetooth и питание гарнитуры.";
        let (address, kind) = match super::recent_address().filter(|_| cached) {
            Some(pair) => pair,
            None => super::locate()?.map(|(_, a, k)| (a, k)).ok_or(NO_SIGNAL)?,
        };
        let device =
            BluetoothLEDevice::FromBluetoothAddressWithBluetoothAddressTypeAsync(address, kind)?
                .join()?;
        let services = device.GetGattServicesForUuidAsync(uuid(0xae00))?.join()?;
        success(services.Status()?)?;
        let service = services.Services()?.GetAt(0)?;
        let get = |id| -> Result<GattCharacteristic> {
            let result = service.GetCharacteristicsForUuidAsync(uuid(id))?.join()?;
            success(result.Status()?)?;
            Ok(result.Characteristics()?.GetAt(0)?)
        };
        let wr = get(0xae01)?;
        let nt = get(0xae02)?;
        let (tx, rx) = mpsc::sync_channel(128);
        let token = nt.ValueChanged(&TypedEventHandler::<
            GattCharacteristic,
            GattValueChangedEventArgs,
        >::new(move |_, args| {
            if let Some(a) = args.as_ref() {
                let b = a.CharacteristicValue()?;
                let mut data = vec![0; b.Length()? as usize];
                DataReader::FromBuffer(&b)?.ReadBytes(&mut data)?;
                let _ = tx.try_send(data);
            }
            Ok(())
        }))?;
        let link = Self {
            device,
            service,
            wr,
            nt,
            token,
            rx,
            buf: vec![],
        };
        success(
            link.nt
                .WriteClientCharacteristicConfigurationDescriptorAsync(
                    GattClientCharacteristicConfigurationDescriptorValue::Notify,
                )?
                .join()?,
        )?;
        std::thread::sleep(Duration::from_millis(180));
        link.auth()
            .map_err(|e| explain(e, "подключение к гарнитуре"))?;
        Ok(link)
    }
    fn write(&self, data: &[u8]) -> Result<()> {
        let option = if self
            .wr
            .CharacteristicProperties()?
            .contains(GattCharacteristicProperties::WriteWithoutResponse)
        {
            GattWriteOption::WriteWithoutResponse
        } else {
            GattWriteOption::WriteWithResponse
        };
        for part in data.chunks(20) {
            let w = DataWriter::new()?;
            w.WriteBytes(part)?;
            success(
                self.wr
                    .WriteValueWithOptionAsync(&w.DetachBuffer()?, option)?
                    .join()?,
            )?;
        }
        Ok(())
    }
    fn auth(&self) -> Result<()> {
        let mut challenge = [0; 17];
        unsafe { BCryptGenRandom(None, &mut challenge[1..], BCRYPT_USE_SYSTEM_PREFERRED_RNG).ok()? }
        let expected = super::auth::response(&challenge)?;
        let next = || -> Result<Vec<u8>> {
            let end = Instant::now() + Duration::from_secs(3);
            loop {
                let d = self
                    .rx
                    .recv_timeout(end.saturating_duration_since(Instant::now()))?;
                if !d.starts_with(&[254, 220, 186]) {
                    return Ok(d);
                }
            }
        };
        self.write(&challenge)?;
        if next()? != expected {
            return Err("HATOR не подтвердил подключение".into());
        }
        let pass = b"\x02pass";
        self.write(pass)?;
        self.write(&super::auth::response(&next()?)?)?;
        if next()? != pass {
            return Err("Гарнитура отклонила подключение".into());
        }
        Ok(())
    }
    fn request(&mut self, op: u8, payload: &[u8]) -> Result<Vec<u8>> {
        // Only retry attribute reads. Never replay writes after a missing reply.
        let first = self.request_once(op, payload);
        if op == 7
            && first.as_ref().is_err_and(|e| {
                e.downcast_ref::<mpsc::RecvTimeoutError>() == Some(&mpsc::RecvTimeoutError::Timeout)
            })
        {
            self.buf.clear();
            return self.request_once(op, payload);
        }
        first
    }
    fn request_once(&mut self, op: u8, payload: &[u8]) -> Result<Vec<u8>> {
        use std::sync::atomic::{AtomicU8, Ordering};
        // Avoid reusing the same sequence number on every reconnect.
        static NEXT: AtomicU8 = AtomicU8::new(1);
        let sn = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut data = vec![254, 220, 186, 192, op, 0, (payload.len() + 1) as u8, sn];
        data.extend(payload);
        data.push(239);
        self.write(&data)?;
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            if let Some(pkt) = take_packet(&mut self.buf) {
                if pkt[3] & 128 != 0 {
                    if pkt[3] & 64 != 0 && pkt.len() >= 9 {
                        self.write(&[254, 220, 186, 0, pkt[4], 0, 2, 0, pkt[7], 239])?;
                    }
                } else if pkt.len() >= 10 && pkt[4] == op && pkt[8] == sn {
                    if pkt[7] != 0 {
                        return Err(format!("HATOR отклонил команду {op:02X} ({})", pkt[7]).into());
                    }
                    return Ok(pkt[9..pkt.len() - 1].to_vec());
                }
            } else {
                self.buf.extend(
                    self.rx
                        .recv_timeout(end.saturating_duration_since(Instant::now()))?,
                );
            }
        }
        Err("Нет ответа HATOR".into())
    }
}
fn take_packet(buf: &mut Vec<u8>) -> Option<Vec<u8>> {
    while buf.len() >= 7 {
        if buf.starts_with(&[254, 220, 186]) {
            let size = 8 + u16::from_be_bytes([buf[5], buf[6]]) as usize;
            if size <= 4096 {
                if buf.len() < size {
                    return None;
                }
                if buf[size - 1] == 239 {
                    return Some(buf.drain(..size).collect());
                }
            }
        }
        buf.remove(0);
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    address: u64,
    pub eq: u8,
    pub gains: [i8; 10],
    pub anc: u8,
}
#[derive(Clone, Copy)]
pub enum Action {
    Read,
    Eq(u8, [i8; 10]),
    Anc(u8),
}
fn attr(data: &[u8], id: u8) -> Result<&[u8]> {
    let mut rest = data.strip_prefix(&[255]).ok_or("Нет группы настроек")?;
    while rest.len() >= 2 {
        let n = rest[0] as usize;
        if n == 0 || n >= rest.len() {
            break;
        }
        if rest[1] == id {
            return Ok(&rest[2..n + 1]);
        }
        rest = &rest[n + 1..];
    }
    Err("Неполный ответ настроек HATOR".into())
}
fn eq(data: &[u8]) -> Result<(u8, [i8; 10])> {
    let bytes = attr(data, 4)?;
    if bytes.len() != 11 || bytes[0] > 8 {
        return Err("Неизвестный формат эквалайзера".into());
    }
    Ok((bytes[0], std::array::from_fn(|i| bytes[i + 1] as i8)))
}
impl Link {
    fn settings(&mut self) -> Result<Settings> {
        let (eq, gains) = eq(&self
            .request(7, &[255, 0, 0, 0, 16])
            .map_err(|e| explain(e, "чтение эквалайзера"))?)?;
        let data = self
            .request(7, &[255, 0, 0, 32, 0])
            .map_err(|e| explain(e, "чтение режима шумоподавления"))?;
        let anc = *attr(&data, 13)?.first().ok_or("Нет данных ANC")?;
        if anc > 2 {
            return Err("Неизвестный режим ANC".into());
        }
        Ok(Settings {
            address: self.device.BluetoothAddress()?,
            eq,
            gains,
            anc,
        })
    }
    fn apply(&mut self, action: Action) -> Result<Settings> {
        let payload = match action {
            Action::Read => return self.settings(),
            Action::Eq(index, gains) if index <= 8 => {
                let mut p = vec![255, 12, 4, index];
                p.extend(gains.map(|v| v as u8));
                p
            }
            Action::Anc(mode) if mode < 3 => {
                let data = self.request(7, &[255, 0, 0, 64, 0])?;
                let modes = attr(&data, 14)?;
                let bytes = modes
                    .get(1..)
                    .and_then(|m| m.chunks_exact(9).find(|m| m[0] == mode))
                    .ok_or("Режим ANC недоступен")?;
                let mut p = vec![255, 10, 13];
                p.extend(bytes);
                p
            }
            _ => return Err("Неверный режим".into()),
        };
        self.request(8, &payload)?;
        std::thread::sleep(Duration::from_millis(440));
        let after = self.settings()?;
        match action {
            Action::Eq(index, gains)
                if after.eq != index || (index == 8 && gains != after.gains) =>
            {
                Err("Гарнитура не подтвердила эквалайзер".into())
            }
            Action::Anc(mode) if mode != after.anc => {
                Err("Гарнитура не подтвердила режим ANC".into())
            }
            _ => Ok(after),
        }
    }
}

pub fn execute(
    action: Action,
    previous: Option<Settings>,
) -> std::result::Result<Settings, String> {
    unsafe { super::RoInitialize(super::RO_INIT_MULTITHREADED) }.map_err(|e| e.to_string())?;
    let attempt = |cached| {
        Link::connect(cached)
            .and_then(|mut link| {
                if !matches!(action, Action::Read)
                    && Some(link.device.BluetoothAddress()?) != previous.map(|s| s.address)
                {
                    return Err("Адрес гарнитуры изменился. Прочитай настройки заново.".into());
                }
                link.apply(action)
            })
            .map_err(|e| explain(e, "настройки гарнитуры").to_string())
    };
    let mut result = attempt(matches!(action, Action::Read));
    if matches!(action, Action::Read) && result.is_err() {
        std::thread::sleep(Duration::from_millis(800));
        result = attempt(false);
    }
    unsafe { super::RoUninitialize() };
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fragmented() {
        let mut b = vec![0, 254, 220, 186, 0, 7, 0, 2, 0];
        assert!(take_packet(&mut b).is_none());
        b.extend([1, 239, 254]);
        assert_eq!(take_packet(&mut b).unwrap().len(), 10);
        assert_eq!(b, [254]);
    }
    #[test]
    fn signed_gains() {
        let d = [
            255, 2, 13, 0, 12, 4, 1, 247, 240, 253, 251, 0, 0, 0, 0, 0, 0,
        ];
        assert_eq!(eq(&d).unwrap(), (1, [-9, -16, -3, -5, 0, 0, 0, 0, 0, 0]));
        assert!(eq(&d[..16]).is_err());
    }
    #[test]
    #[ignore = "requires a powered HATOR headset"]
    fn live_direct_charge() {
        unsafe { crate::headset::RoInitialize(crate::headset::RO_INIT_MULTITHREADED) }.unwrap();
        let reply = Link::connect(false).and_then(|mut link| link.request(0xc1, &[255; 4]));
        unsafe { crate::headset::RoUninitialize() };
        let mut group = vec![255];
        group.extend(reply.unwrap());
        let percent = attr(&group, 0).unwrap()[0] & 0x7f;
        assert!(percent <= 100);
        println!("Direct HATOR charge: {percent}%");
    }
    #[test]
    #[ignore = "requires a powered HATOR headset"]
    fn live_read() {
        let s = execute(Action::Read, None).unwrap();
        println!("EQ {} ANC {}", s.eq, s.anc);
    }
}
