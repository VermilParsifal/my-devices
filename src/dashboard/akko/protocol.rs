//! Akko 3098B (board 69, USB firmware 2.12). Only HID feature reports.
//! The 32-byte FA19 radio interface uses a different, unknown protocol.
use super::macros::Sequence;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::PathBuf,
    thread,
    time::Duration,
};
use windows_sys::Win32::Devices::{DeviceAndDriverInstallation::*, HumanInterfaceDevice::*};
pub(super) type Result<T> = std::result::Result<T, String>;
pub(super) type Key = [u8; 4];
const IO: &str = "Нет ответа Akko. Переподключи USB, нажми Fn + U и повтори чтение.";
const BAD: &str = "Ответ Akko не прошёл проверку. Закрой Cloud Driver и повтори чтение.";
pub(super) const CELLS: usize = 20;
pub(super) const FN: Key = [10, 1, 0, 0];

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
pub(super) struct Bank {
    pub active: u8,
    pub rates: [u8; 4],
    pub layers: [[Vec<Key>; 2]; 4],
    pub light: [u8; 7],
    pub cells: Vec<Vec<u8>>,
}

fn path(backup: bool) -> Result<PathBuf> {
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("Нет LOCALAPPDATA")?)
        .join("my-devices/Akko");
    Ok(root.join(if backup {
        "backups/before-write.json"
    } else {
        "profiles.json"
    }))
}

impl Bank {
    pub fn selected(&self) -> &[Vec<Key>; 2] {
        &self.layers[self.active as usize]
    }
    pub fn persist(&self, backup: bool) -> Result<()> {
        let file = path(backup)?;
        let temp = file.with_extension("tmp");
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        (|| -> std::io::Result<()> {
            fs::create_dir_all(file.parent().unwrap())?;
            let mut f = File::create(&temp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
            drop(f);
            fs::rename(temp, file)
        })()
        .map_err(|e| format!("Не удалось сохранить профиль Akko · {e}"))
    }
    pub fn local(backup: bool) -> Result<Self> {
        let bytes = fs::read(path(backup)?).map_err(|_| "Копия Akko не найдена")?;
        let saved: Self = serde_json::from_slice(&bytes).map_err(|_| "Повреждён файл Akko")?;
        if !saved.valid_shape() {
            return Err("Неверный формат копии Akko".into());
        }
        Ok(saved)
    }
    fn valid_shape(&self) -> bool {
        self.active < 4
            && self.rates.iter().all(|r| matches!(r, 1 | 2 | 4 | 8))
            && self
                .layers
                .iter()
                .all(|pair| pair.iter().all(|layer| layer.len() == 128) && pair[0][59] == FN)
            && self.cells.len() == CELLS
            && self.cells.iter().all(|cell| cell.len() == 256)
    }
    pub fn load(&self, backup: bool) -> Result<Self> {
        let saved = Self::local(backup)?;
        let p = self.active as usize;
        if backup && saved.active != self.active {
            return Err(format!(
                "Копия до записи относится к профилю {}",
                saved.active + 1
            ));
        }
        let mut next = self.clone();
        next.layers[p] = saved.layers[p].clone();
        next.cells = saved.cells;
        next.light = saved.light;
        self.validate(&next)?;
        Ok(next)
    }
    pub fn validate(&self, next: &Bank) -> Result<()> {
        let p = self.active as usize;
        if next.active != self.active
            || next.rates != self.rates
            || next.cells.len() != CELLS
            || (0..4).any(|i| i != p && next.layers[i] != self.layers[i])
        {
            return Err("Неверный профиль".into());
        }
        if self.light != next.light {
            let [mode, speed, level, flags, ..] = next.light;
            if !matches!(mode, 0..=19 | 23 | 24)
                || speed > 4
                || level > 4
                || flags & 15 > 8
                || flags >> 4 > 3
            {
                return Err("Недопустимые параметры RGB".into());
            }
        }
        for (i, (old, new)) in self.cells.iter().zip(&next.cells).enumerate() {
            if old != new {
                Sequence::decode(old)?;
                Sequence::decode(new)?;
                if new.iter().all(|&x| x == 0)
                    && next
                        .layers
                        .iter()
                        .flatten()
                        .flatten()
                        .any(|k| k[0] == 9 && k[2] as usize == i)
                {
                    return Err(format!(
                        "Макрос {} назначен на клавишу. Сначала убери привязки.",
                        i + 1
                    ));
                }
            }
        }
        for (before, after) in self.selected().iter().zip(next.selected()) {
            if after.len() != 128 {
                return Err("Повреждена раскладка".into());
            }
            for (slot, (old, new)) in before.iter().zip(after).enumerate() {
                if old == new {
                    continue;
                }
                let valid = match *new {
                    [0, 0, 0 | 4..=115 | 224..=231, 0] | [3, 0, _, 0..=2] => true,
                    [9, 0..=2, idx, 0] => next
                        .cells
                        .get(idx as usize)
                        .is_some_and(|v| v.iter().any(|&x| x != 0)),
                    _ => false,
                };
                if !valid
                    || matches!(old[0], 10 | 13 | 14)
                    || slot == 59
                    || !super::ROWS.iter().any(|r| r.contains(&slot))
                {
                    return Err(format!("Недопустимое назначение · позиция {slot}"));
                }
            }
        }
        Ok(())
    }
}

fn wait(ms: u64) {
    thread::sleep(Duration::from_millis(ms))
}
struct Usb(File);
fn packet(head: &[u8], data: &[u8]) -> [u8; 65] {
    let mut msg = [0u8; 65];
    let n = if head[0] == 7 { 8 } else { 7 };
    msg[1..=head.len()].copy_from_slice(head);
    msg[n + 1] = !head.iter().fold(0u8, |a, b| a.wrapping_add(*b));
    msg[9..9 + data.len()].copy_from_slice(data);
    msg
}
impl Usb {
    fn open() -> Result<Self> {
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
            let mut paths = vec![0; size as usize];
            if CM_Get_Device_Interface_ListW(
                &guid,
                std::ptr::null(),
                paths.as_mut_ptr(),
                size,
                flags,
            ) != CR_SUCCESS
            {
                return Err(IO.into());
            }
            paths
        };
        let mut found = paths
            .split(|v| *v == 0)
            .map(|s| String::from_utf16_lossy(s).to_ascii_lowercase())
            .filter(|s| s.starts_with(r"\\?\hid#vid_3151&pid_4002&mi_00#"));
        let path = found
            .next()
            .ok_or("Для чтения клавиатуры подключи USB и нажми Fn + U.")?;
        if found.next().is_some() {
            return Err("Подключи только одну Akko".into());
        }
        let file = OpenOptions::new()
            .read(true)
            .access_mode(0)
            .open(path)
            .map_err(|_| IO)?;
        unsafe {
            let mut data = 0;
            if HidD_GetPreparsedData(file.as_raw_handle(), &mut data) == 0 {
                return Err(IO.into());
            }
            let mut caps = std::mem::zeroed();
            let status = HidP_GetCaps(data, &mut caps);
            HidD_FreePreparsedData(data);
            if status != HIDP_STATUS_SUCCESS
                || (caps.UsagePage, caps.Usage, caps.FeatureReportByteLength) != (1, 6, 65)
            {
                return Err(BAD.into());
            }
        }
        let usb = Self(file);
        if usb.get(&[0x8f])?[..5] != [0x8f, 69, 0, 0, 0] || usb.get(&[128])?[..3] != [128, 0x12, 2]
        {
            return Err("Ожидалась Akko 3098B · ID 69 · прошивка 2.12".into());
        }
        Ok(usb)
    }
    fn send(&self, head: &[u8], data: &[u8]) -> Result<()> {
        let msg = packet(head, data);
        if unsafe { HidD_SetFeature(self.0.as_raw_handle(), msg.as_ptr().cast(), 65) } == 0 {
            return Err(IO.into());
        }
        Ok(())
    }
    fn get(&self, head: &[u8]) -> Result<[u8; 64]> {
        self.send(head, &[])?;
        wait(8);
        let mut msg = [0u8; 65];
        if unsafe { HidD_GetFeature(self.0.as_raw_handle(), msg.as_mut_ptr().cast(), 65) } == 0 {
            return Err(IO.into());
        }
        if !matches!(head[0], 0x89 | 0x90 | 0x8b) && msg[1] != head[0] {
            return Err(BAD.into());
        }
        Ok(msg[1..].try_into().unwrap())
    }
    fn read(&self) -> Result<Bank> {
        let active = self.get(&[0x85])?[1];
        if active > 3 {
            return Err(BAD.into());
        }
        let light = self.get(&[0x87])?[1..8].try_into().unwrap();
        let mut rates = [0; 4];
        let mut layers: [[Vec<Key>; 2]; 4] = Default::default();
        for (i, pair) in layers.iter_mut().enumerate() {
            let rate = self.get(&[0x84, i as u8])?;
            if rate[1] != i as u8 || !matches!(rate[2], 1 | 2 | 4 | 8) {
                return Err(BAD.into());
            }
            rates[i] = rate[2];
            for (op, layer) in [0x89, 0x90].into_iter().zip(pair.iter_mut()) {
                for page in 0..8 {
                    for k in self.get(&[op, i as u8, page])?.chunks_exact(4) {
                        layer.push(k.try_into().unwrap())
                    }
                }
            }
            if pair[0][59] != FN {
                return Err(BAD.into());
            }
        }
        // Higher addresses alias other settings on this revision.
        let mut cells = Vec::new();
        for idx in 0..CELLS {
            let mut cell = Vec::with_capacity(256);
            for page in 0..4 {
                cell.extend(self.get(&[0x8b, idx as u8, page])?)
            }
            cells.push(cell)
        }
        if self.get(&[0x85])?[1] != active {
            return Err(BAD.into());
        }
        Ok(Bank {
            active,
            light,
            cells,
            layers,
            rates,
        })
    }
    fn stable(&self) -> Result<Bank> {
        let mut prev = None;
        for _ in 0..3 {
            let current = self.read()?;
            if prev.as_ref() == Some(&current) {
                return Ok(current);
            }
            prev = Some(current)
        }
        Err(BAD.into())
    }
}

// At short intervals the board can stop answering until replugged.
// Space pages and let each flash commit settle before checking the whole bank.
impl Usb {
    fn ensure_active(&self, p: u8) -> Result<()> {
        if self.get(&[0x85])?[1] != p {
            return Err("Профиль изменился на клавиатуре".into());
        }
        Ok(())
    }
    fn upload(&self, old: &Bank, next: &Bank) -> Result<Bank> {
        let p = old.active;
        let mut expected = old.clone();
        for (i, cell) in next.cells.iter().enumerate() {
            if *cell == old.cells[i] {
                continue;
            }
            self.ensure_active(p)?;
            for (page, data) in cell.chunks(56).enumerate() {
                self.send(&[0x0b, i as u8, 0, 1, page as u8], data)?;
                wait(120);
            }
            expected.cells[i] = cell.clone();
            self.check_commit(&expected)?;
        }
        for (i, op) in [9, 0x10].into_iter().enumerate() {
            let layer = &next.selected()[i];
            if *layer == old.selected()[i] {
                continue;
            }
            self.ensure_active(p)?;
            // Last two slots are outside the 504 byte upload.
            for (page, data) in layer[..126].as_flattened().chunks_exact(56).enumerate() {
                self.send(&[op, p, 248, 1, page as u8], data)?;
                wait(120);
            }
            expected.layers[p as usize][i] = layer.clone();
            self.check_commit(&expected)?;
        }
        if next.light != old.light {
            self.ensure_active(p)?;
            let mut head = [7; 8];
            head[1..].copy_from_slice(&next.light);
            self.send(&head, &[])?;
            expected.light = next.light;
            self.check_commit(&expected)?;
        }
        Ok(expected)
    }
    fn check_commit(&self, expected: &Bank) -> Result<()> {
        wait(5000);
        if self.stable()? != *expected {
            return Err("Записанные данные отличаются от ожидаемых".into());
        }
        Ok(())
    }
}
pub(super) enum Job {
    Read,
    Switch(Bank, u8),
    Write(Bank, Bank),
}
pub(super) fn run(job: Job) -> Result<Bank> {
    let dev = Usb::open()?;
    let current = dev.stable()?;
    let expected = match &job {
        Job::Read => return Ok(current),
        Job::Switch(b, _) | Job::Write(b, _) => b,
    };
    if current != *expected {
        return Err("Настройки изменились. Прочитай клавиатуру заново.".into());
    }
    if let Job::Switch(_, p) = job {
        if p > 3 {
            return Err(BAD.into());
        }
        dev.ensure_active(current.active)?;
        dev.send(&[5, p], &[])?;
        wait(3000);
        let switched = dev.stable()?;
        if switched.active != p
            || switched.layers != current.layers
            || switched.cells != current.cells
            || switched.rates != current.rates
        {
            return Err("Проверь профиль повторным чтением".into());
        }
        return Ok(switched);
    }
    let Job::Write(_, next) = job else {
        unreachable!()
    };
    current.validate(&next)?;
    current.persist(true)?;
    dev.upload(&current, &next).map_err(|e| {
        format!(
            "{e} · Прочитай заново и проверь «До записи» для профиля {}.",
            current.active + 1
        )
    })
}

#[test]
fn report_headers() {
    let msg = packet(&[0x89, 1, 2], &[]);
    assert_eq!(&msg[..9], &[0, 137, 1, 2, 0, 0, 0, 0, 115]);
    let msg = packet(&[7, 1, 4, 1, 8, 80, 227, 194], &[]);
    assert_eq!(msg[8], 194);
    assert_eq!(msg.iter().fold(0u8, |a, b| a.wrapping_add(*b)), 255);
    let msg = packet(&[9, 1, 248, 1, 8], &[12; 56]);
    assert_eq!(&msg[9..], &[12; 56]);
}

#[test]
#[ignore = "requires Akko 3098B via Fn + U"]
fn read_live_akko() {
    let b = run(Job::Read).unwrap();
    println!(
        "Profile {} · {} Hz · {} cells",
        b.active + 1,
        1000 / b.rates[b.active as usize] as u16,
        b.cells.len()
    );
    b.validate(&b).unwrap();
}

#[test]
fn profile_safety() {
    let mut bank = Bank {
        active: 0,
        rates: [1; 4],
        layers: std::array::from_fn(|_| [vec![[0; 4]; 128], vec![[0; 4]; 128]]),
        cells: vec![vec![0; 256]; CELLS],
        light: [1, 4, 1, 8, 80, 227, 194],
    };
    for pair in &mut bank.layers {
        pair[0][59] = FN;
    }
    bank.layers[0][1][44] = [14, 0, 4, 0];
    assert!(bank.valid_shape());
    let mut invalid = bank.clone();
    invalid.rates[1] = 0;
    assert!(!invalid.valid_shape());
    invalid = bank.clone();
    invalid.layers[1][0].clear();
    assert!(!invalid.valid_shape());
    let mut b: Bank = serde_json::from_slice(&serde_json::to_vec(&bank).unwrap()).unwrap();
    assert_eq!(b, bank);
    b.layers[0][0][101] = [0, 0, 115, 0];
    assert!(bank.validate(&b).is_ok());
    b.layers[0][0][101] = [9, 0, 0, 0];
    assert!(bank.validate(&b).is_err());
    b.cells[0][..10].copy_from_slice(&[1, 0, 115, 128, 40, 0, 115, 0, 40, 0]);
    assert!(bank.validate(&b).is_ok());
    for (profile, layer, index) in [
        (1, 0, 101),
        (0, 0, 59),
        (0, 1, 44),
        (0, 0, 127),
        (0, 1, 106),
    ] {
        let mut bad = b.clone();
        bad.layers[profile][layer][index] = [0, 0, 115, 0];
        assert!(bank.validate(&bad).is_err());
    }
    b.layers[0][1].pop();
    assert!(bank.validate(&b).is_err());
}
