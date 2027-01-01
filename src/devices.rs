use std::mem::size_of_val;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GETIDLIST_FILTER_PRESENT, CM_Get_Device_ID_List_SizeW, CM_Get_Device_ID_ListW,
    CR_BUFFER_SMALL, CR_SUCCESS,
};
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows_sys::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory;
use windows_sys::core::w;

#[derive(Clone, Copy)]
pub enum Kind {
    Keyboard,
    Mouse,
    Gamepad,
    Headset,
    Microphone,
    Deck,
    Camera,
    Board,
    Cpu,
    Ram,
    Gpu,
    Disk,
}

#[derive(Clone, Copy, Debug, Default)]
pub enum Presence {
    #[default]
    Unknown,
    Connected,
    XInput,
    Receiver,
    Absent,
}

pub struct Device {
    pub name: &'static str,
    pub category: &'static str,
    pub detail: &'static str,
    pub kind: Kind,
    detect: Detection,
}

enum Detection {
    Skyfall,
    Ajazz,
    Usb(&'static str),
    Pnp(&'static str),
    Gamepad,
    Board,
    Cpu,
    Memory,
}

pub const DEVICES: &[Device] = &[
    Device {
        name: "HATOR Skyfall 100 Wireless",
        category: "Клавиатура",
        detail: "",
        kind: Kind::Keyboard,
        detect: Detection::Skyfall,
    },
    Device {
        name: "HATOR Pulsar 2 Pro Wireless",
        category: "Мышь",
        detail: "",
        kind: Kind::Mouse,
        detect: Detection::Usb("258A&PID_002F"),
    },
    Device {
        name: "8BitDo Ultimate 2 Wireless",
        category: "Геймпад",
        detail: "",
        kind: Kind::Gamepad,
        detect: Detection::Gamepad,
    },
    Device {
        name: "HATOR Hyperpunk 3 Wireless",
        category: "Гарнитура",
        detail: "Нет данных Bluetooth LE",
        kind: Kind::Headset,
        detect: Detection::Usb("379A&PID_6300"),
    },
    Device {
        name: "Fifine Q6T",
        category: "Микрофон",
        detail: "",
        kind: Kind::Microphone,
        detect: Detection::Usb("3142&PID_0C66"),
    },
    Device {
        name: "Ajazz AKP153R",
        category: "Макропад",
        detail: "15 кнопок · Боковой экран",
        kind: Kind::Deck,
        detect: Detection::Ajazz,
    },
    Device {
        name: "Razer Kiyo",
        category: "Веб-камера",
        detail: "RZ19-02320100-R3M1",
        kind: Kind::Camera,
        detect: Detection::Usb("1532&PID_0E03"),
    },
    Device {
        name: "ASRock B850M Pro-A",
        category: "Материнская плата",
        detail: "",
        kind: Kind::Board,
        detect: Detection::Board,
    },
    Device {
        name: "AMD Ryzen 7 7700",
        category: "Процессор",
        detail: "",
        kind: Kind::Cpu,
        detect: Detection::Cpu,
    },
    Device {
        name: "NVIDIA GeForce RTX 5060 Ti",
        category: "Видеокарта",
        detail: "",
        kind: Kind::Gpu,
        detect: Detection::Pnp("PCI\\VEN_10DE&DEV_2D04"),
    },
    Device {
        name: "64 ГБ DDR5-5600",
        category: "Оперативная память",
        detail: "2 × 32 ГБ",
        kind: Kind::Ram,
        detect: Detection::Memory,
    },
    Device {
        name: "XPG GAMMIX S70 BLADE",
        category: "SSD",
        detail: "1 ТБ",
        kind: Kind::Disk,
        detect: Detection::Pnp("SCSI\\DISK&VEN_NVME&PROD_XPG_GAMMIX_S70_B"),
    },
    Device {
        name: "Kingston SNV3SM31T0",
        category: "SSD",
        detail: "1 ТБ",
        kind: Kind::Disk,
        detect: Detection::Pnp("SCSI\\DISK&VEN_NVME&PROD_KINGSTON_SNV3SM3"),
    },
    Device {
        name: "Patriot P310",
        category: "SSD",
        detail: "1,92 ТБ",
        kind: Kind::Disk,
        detect: Detection::Pnp("SCSI\\DISK&VEN_NVME&PROD_PATRIOT_M.2_P310"),
    },
    Device {
        name: "WD Purple WD84PURZ",
        category: "HDD",
        detail: "8 ТБ",
        kind: Kind::Disk,
        detect: Detection::Pnp("SCSI\\DISK&VEN_WDC&PROD_WD84PURZ"),
    },
];

pub fn scan() -> Vec<Presence> {
    scan_ids(connected_ids())
}

fn scan_ids(ids: Option<Vec<String>>) -> Vec<Presence> {
    DEVICES
        .iter()
        .map(|device| {
            let present = match device.detect {
                Detection::Skyfall => {
                    return match ids.as_deref() {
                        None => Presence::Unknown,
                        Some(ids) if skyfall_usb(ids).is_some() => Presence::Connected,
                        Some(ids) if skyfall_receiver(ids).is_some() => Presence::Receiver,
                        Some(_) => Presence::Absent,
                    };
                }
                // OSD1 shares its VID/PID with unrelated development boards.
                Detection::Ajazz => ids.as_ref().map(|ids| {
                    ids.iter().any(|id| {
                        id.starts_with(r"USB\VID_0300&PID_1020\")
                            || id == r"USB\VID_1209&PID_0001\OSD153R00001"
                    })
                }),
                Detection::Usb(id) => matches_prefix(&ids, &format!("USB\\VID_{id}")),
                Detection::Pnp(id) => matches_prefix(&ids, id),
                Detection::Gamepad => return gamepad(&ids),
                Detection::Board => registry_string(
                    w!("HARDWARE\\DESCRIPTION\\System\\BIOS"),
                    w!("BaseBoardProduct"),
                )
                .map(|name| name.contains("B850M Pro-A")),
                Detection::Cpu => registry_string(
                    w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
                    w!("ProcessorNameString"),
                )
                .map(|name| name.contains("Ryzen 7 7700")),
                Detection::Memory => {
                    let mut kib = 0;
                    let ok = unsafe { GetPhysicallyInstalledSystemMemory(&mut kib) } != 0;
                    ok.then_some(kib == 64 * 1024 * 1024)
                }
            };
            match present {
                Some(true) => Presence::Connected,
                Some(false) => Presence::Absent,
                None => Presence::Unknown,
            }
        })
        .collect()
}

fn gamepad(ids: &Option<Vec<String>>) -> Presence {
    let Some(ids) = ids else {
        return Presence::Unknown;
    };
    if ids
        .iter()
        .any(|id| id.starts_with("USB\\VID_2DC8&PID_6012"))
    {
        Presence::Connected
    } else if ids
        .iter()
        .any(|id| id.starts_with("USB\\VID_2DC8&PID_310B"))
    {
        Presence::XInput
    } else if ids
        .iter()
        .any(|id| id.starts_with("USB\\VID_2DC8&PID_6013"))
    {
        Presence::Receiver
    } else {
        Presence::Absent
    }
}

fn matches_prefix(ids: &Option<Vec<String>>, prefix: &str) -> Option<bool> {
    ids.as_ref()
        .map(|ids| ids.iter().any(|id| id.starts_with(prefix)))
}

pub(crate) const SKYFALL_USB: &str = r"USB\VID_379A&PID_1813\";
pub(crate) fn skyfall_usb(ids: &[String]) -> Option<&str> {
    let mut cables = ids.iter().filter(|id| id.starts_with(SKYFALL_USB));
    let first = cables.next()?;
    cables.next().is_none().then_some(first)
}
pub(crate) fn skyfall_receiver(ids: &[String]) -> Option<&str> {
    let mut receivers = ids
        .iter()
        .filter(|id| id.starts_with(r"USB\VID_379A&PID_1807\"));
    let first = receivers.next()?;
    receivers.next().is_none().then_some(first)
}

pub(crate) fn connected_ids() -> Option<Vec<String>> {
    for _ in 0..2 {
        let mut length = 0;
        let flags = CM_GETIDLIST_FILTER_PRESENT;
        let result = unsafe { CM_Get_Device_ID_List_SizeW(&mut length, std::ptr::null(), flags) };
        if result != CR_SUCCESS || length == 0 {
            return None;
        }
        let mut buffer = vec![0; length as usize];
        match unsafe {
            CM_Get_Device_ID_ListW(std::ptr::null(), buffer.as_mut_ptr(), length, flags)
        } {
            CR_SUCCESS => {
                return Some(
                    buffer
                        .split(|&part| part == 0)
                        .filter(|part| !part.is_empty())
                        .map(|part| String::from_utf16_lossy(part).to_ascii_uppercase())
                        .collect(),
                );
            }
            CR_BUFFER_SMALL => continue,
            _ => return None,
        }
    }
    None
}

fn registry_string(path: *const u16, name: *const u16) -> Option<String> {
    let mut buffer = [0_u16; 256];
    let mut bytes = size_of_val(&buffer) as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            path,
            name,
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    (result == 0).then(|| from_wide(&buffer))
}

pub fn from_wide(data: &[u16]) -> String {
    let len = data
        .iter()
        .position(|value| *value == 0)
        .unwrap_or(data.len());
    String::from_utf16_lossy(&data[..len])
}

#[test]
fn ajazz_detects_both_firmwares_and_excludes_shared_pid() {
    let i = DEVICES
        .iter()
        .position(|d| matches!(d.kind, Kind::Deck))
        .unwrap();
    let detect = |id: &str| scan_ids(Some(vec![id.to_owned()]))[i];
    assert!(matches!(
        detect(r"USB\VID_0300&PID_1020\PORT"),
        Presence::Connected
    ));
    assert!(matches!(
        detect(r"USB\VID_1209&PID_0001\OSD153R00001"),
        Presence::Connected
    ));
    assert!(matches!(
        detect(r"USB\VID_1209&PID_0001\OTHER"),
        Presence::Absent
    ));
    assert!(matches!(scan_ids(None)[i], Presence::Unknown));
}

#[test]
fn skyfall_usb_requires_a_unique_composite_device() {
    let mut ids = vec![r"USB\VID_379A&PID_1813&MI_02\1".to_owned()];
    assert!(skyfall_usb(&ids).is_none());
    ids.push(format!("{SKYFALL_USB}1"));
    assert_eq!(skyfall_usb(&ids), Some(ids[1].as_str()));
    assert!(skyfall_receiver(&ids).is_none());
    ids.push(format!("{SKYFALL_USB}2"));
    assert!(skyfall_usb(&ids).is_none());
}

#[test]
fn skyfall_needs_one_matching_receiver() {
    let mut ids = vec![
        r"USB\VID_379A&PID_1807&MI_02\1".to_owned(),
        r"USB\VID_379A&PID_6300\1".to_owned(),
    ];
    assert!(skyfall_receiver(&ids).is_none());
    ids.push(r"USB\VID_379A&PID_1807\1".to_owned());
    assert_eq!(skyfall_receiver(&ids), Some(ids[2].as_str()));
    ids.push(r"USB\VID_379A&PID_1807\2".to_owned());
    assert!(skyfall_receiver(&ids).is_none());
}

#[test]
fn peripheral_detection_ignores_port_suffix() {
    for port in ["7&123&0&1", "9&OTHER&0&4"] {
        for (pid, state) in [
            ("6012", Presence::Connected),
            ("6013", Presence::Receiver),
            ("310B", Presence::XInput),
        ] {
            let ids = [
                "379A&PID_1807",
                "258A&PID_002F",
                "379A&PID_6300",
                "3142&PID_0C66",
                "0300&PID_1020",
                "1532&PID_0E03",
            ]
            .iter()
            .map(|id| format!(r"USB\VID_{id}\{port}"))
            .chain([format!(r"USB\VID_2DC8&PID_{pid}\{port}")])
            .collect();
            let found = scan_ids(Some(ids));
            for (i, dev) in DEVICES.iter().enumerate() {
                match dev.detect {
                    Detection::Skyfall => assert!(matches!(found[i], Presence::Receiver)),
                    Detection::Usb(_) | Detection::Ajazz => {
                        assert!(matches!(found[i], Presence::Connected), "{}", dev.name)
                    }
                    Detection::Gamepad => {
                        assert!(std::mem::discriminant(&found[i]) == std::mem::discriminant(&state))
                    }
                    _ => (),
                }
            }
        }
    }
}
#[test]
#[ignore = "requires the user's USB peripherals"]
fn live_ports() {
    for (d, p) in DEVICES.iter().zip(scan()) {
        if matches!(
            d.detect,
            Detection::Usb(_) | Detection::Ajazz | Detection::Gamepad
        ) {
            println!(
                "{}: {}",
                d.name,
                match p {
                    Presence::Connected => "connected",
                    Presence::XInput => "XInput",
                    Presence::Receiver => "receiver",
                    _ => "absent",
                }
            );
        }
    }
}
