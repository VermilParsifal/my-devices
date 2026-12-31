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
    Bluetooth,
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
    Akko,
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
        name: "Akko 3098B",
        category: "Клавиатура",
        detail: "",
        kind: Kind::Keyboard,
        detect: Detection::Akko,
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

#[cfg(test)]
pub fn scan() -> Vec<Presence> {
    scan_with_charge().0
}

fn akko_ble_connected(name: &str, flags: u32) -> bool {
    // bthdef.h BDIF_LE_CONNECTED. Paired nodes retain BatteryLife offline.
    flags & 0x0100_0000 != 0
        && matches!(
            name.to_ascii_uppercase().as_str(),
            "AKKO 3098-1" | "AKKO 3098-2" | "AKKO 3098-3"
        )
}

pub fn scan_with_charge() -> (Vec<Presence>, Option<u8>) {
    use windows_sys::Win32::Devices::{
        DeviceAndDriverInstallation::{CM_Get_DevNode_PropertyW, CM_Locate_DevNodeW},
        Properties::{
            DEVPKEY_Device_BusReportedDeviceDesc, DEVPKEY_Device_FriendlyName, DEVPROP_TYPE_BYTE,
            DEVPROP_TYPE_STRING, DEVPROP_TYPE_UINT32, DEVPROPKEY,
        },
    };
    let mut ids = connected_ids();
    let mut usb_charge = None;
    let mut ble_connected = false;
    let mut ble_charge = None;
    // The VID/PID also belong to unrelated keyboards. Check the USB product
    // string here, then the board number and firmware in the HID editor.
    if let Some(ids) = &mut ids {
        ids.retain(|id| {
            let ble = id.starts_with(r"BTHLE\DEV_");
            let expected = if ble {
                None
            } else if id.starts_with(r"USB\VID_3151&PID_4002") {
                Some("AKKO Multi-modes Keyboard-B")
            } else if id.starts_with(r"USB\VID_25A7&PID_FA19") {
                Some("Akko 2.4G wireless Keyboard")
            } else {
                return true;
            };
            let mut node = 0;
            let wide: Vec<_> = id.encode_utf16().chain([0]).collect();
            if unsafe { CM_Locate_DevNodeW(&mut node, wide.as_ptr(), 0) } != CR_SUCCESS {
                return ble;
            }
            let mut kind = 0;
            let mut name = [0u16; 128];
            let mut size = size_of_val(&name) as u32;
            if unsafe {
                CM_Get_DevNode_PropertyW(
                    node,
                    if ble {
                        &DEVPKEY_Device_FriendlyName
                    } else {
                        &DEVPKEY_Device_BusReportedDeviceDesc
                    },
                    &mut kind,
                    name.as_mut_ptr().cast(),
                    &mut size,
                    0,
                )
            } != CR_SUCCESS
                || kind != DEVPROP_TYPE_STRING
                || expected.is_some_and(|product| !from_wide(&name).eq_ignore_ascii_case(product))
            {
                return ble;
            }
            let prop = if ble {
                let flags_key = DEVPROPKEY {
                    fmtid: windows_sys::core::GUID::from_u128(
                        0x2bd67d8b_8beb_48d5_87e0_6cda3428040a,
                    ),
                    pid: 3, // DEVPKEY_Bluetooth_DeviceFlags
                };
                let mut flags = [0u8; 4];
                size = 4;
                if unsafe {
                    CM_Get_DevNode_PropertyW(
                        node,
                        &flags_key,
                        &mut kind,
                        flags.as_mut_ptr(),
                        &mut size,
                        0,
                    )
                } != CR_SUCCESS
                    || kind != DEVPROP_TYPE_UINT32
                    || size != 4
                    || !akko_ble_connected(&from_wide(&name), u32::from_le_bytes(flags))
                {
                    return true;
                }
                ble_connected = true;
                DEVPROPKEY {
                    fmtid: windows_sys::core::GUID::from_u128(
                        0x104ea319_6ee2_4701_bd47_8ddbf425bbe5,
                    ),
                    pid: 2,
                }
            } else {
                DEVPROPKEY {
                    fmtid: windows_sys::core::GUID::from_u128(
                        0x49cd1f76_5626_4b17_a4e8_18b4aa1a2213,
                    ),
                    pid: 10,
                }
            };
            let mut level = 0;
            size = 1;
            if unsafe { CM_Get_DevNode_PropertyW(node, &prop, &mut kind, &mut level, &mut size, 0) }
                == CR_SUCCESS
                && kind == DEVPROP_TYPE_BYTE
                && size == 1
                && level <= 100
            {
                if ble {
                    ble_charge = Some(level);
                } else {
                    usb_charge = Some(level);
                }
            }
            true
        });
    }
    let mut found = scan_ids(ids);
    if ble_connected {
        for (device, state) in DEVICES.iter().zip(&mut found) {
            if matches!(device.detect, Detection::Akko) {
                *state = Presence::Bluetooth;
            }
        }
        return (found, ble_charge);
    }
    (found, usb_charge)
}

#[test]
fn akko_ignores_disconnected_or_unrelated_ble_nodes() {
    for slot in 1..=3 {
        let name = format!("Akko 3098-{slot}");
        assert!(akko_ble_connected(&name, 30642215));
        assert!(!akko_ble_connected(&name, 30642215 & !0x0100_0000));
    }
    assert!(!akko_ble_connected("AKKO 3098-20", 30642215));
}

#[test]
#[ignore = "requires a connected Akko 3098 BLE keyboard"]
fn live_akko_ble() {
    let (states, charge) = scan_with_charge();
    assert!(states.iter().any(|s| matches!(s, Presence::Bluetooth)));
    println!("Akko BLE {charge:?}");
    assert!(charge.is_some());
}
fn scan_ids(ids: Option<Vec<String>>) -> Vec<Presence> {
    DEVICES
        .iter()
        .map(|device| {
            let present = match device.detect {
                Detection::Akko => {
                    let cable = matches_prefix(&ids, r"USB\VID_3151&PID_4002");
                    if cable == Some(false)
                        && matches_prefix(&ids, r"USB\VID_25A7&PID_FA19") == Some(true)
                    {
                        return Presence::Receiver;
                    }
                    cable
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

fn connected_ids() -> Option<Vec<String>> {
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
fn peripheral_detection_ignores_port_suffix() {
    for port in ["7&123&0&1", "9&OTHER&0&4"] {
        for (pid, state) in [
            ("6012", Presence::Connected),
            ("6013", Presence::Receiver),
            ("310B", Presence::XInput),
        ] {
            let ids = [
                "25A7&PID_FA19",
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
                    Detection::Akko => assert!(matches!(found[i], Presence::Receiver)),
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
