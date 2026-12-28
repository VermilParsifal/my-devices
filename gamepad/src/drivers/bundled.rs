use super::*;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;

const VIGEM: &[u8] =
    include_bytes!("../../../target/driver-pack/ViGEmBus_1.22.0_x64_x86_arm64.exe");
const HIDHIDE: &[u8] = include_bytes!("../../../target/driver-pack/HidHide_1.5.230_x64.exe");

fn packages(vigem: bool, hidhide: bool) -> impl Iterator<Item = (&'static str, &'static [u8])> {
    [
        (vigem, "ViGEmBus-1.22.0", VIGEM),
        (hidhide, "HidHide-1.5.230", HIDHIDE),
    ]
    .into_iter()
    .filter_map(|(needed, name, data)| needed.then_some((name, data)))
}

// Lock the exact bytes against writes and replacement through installer exit.
fn stage(path: &Path, data: &[u8]) -> io::Result<File> {
    match File::create_new(path) {
        Ok(mut file) => file.write_all(data)?,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let mut file = OpenOptions::new().read(true).share_mode(1).open(path)?;
    if file.metadata()?.len() != data.len() as u64 {
        return Err(io::Error::other("Размер пакета изменился"));
    }
    let mut buffer = [0; 32768];
    for chunk in data.chunks(buffer.len()) {
        file.read_exact(&mut buffer[..chunk.len()])?;
        if &buffer[..chunk.len()] != chunk {
            return Err(io::Error::other("Содержимое пакета изменилось"));
        }
    }
    Ok(file)
}

pub fn install_missing_drivers(need_vigem: bool, need_hidhide: bool) -> Result<(), String> {
    if !is_elevated() {
        return Err("Для установки нужны права администратора".into());
    }
    let dir = PathBuf::from(std::env::var_os("ProgramFiles").ok_or("Нет ProgramFiles")?)
        .join("my-devices/Installers");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for (name, data) in packages(
        need_vigem && !vigembus_installed(),
        need_hidhide && hidhide_cli_path().is_none(),
    ) {
        let path = dir.join(format!("{name}.exe"));
        let _lock = stage(&path, data).map_err(|e| format!("{name} · {e}"))?;
        let status = Command::new(&path)
            .current_dir(&dir)
            .arg("/norestart")
            .status()
            .map_err(|e| format!("{name} · {e}"))?;
        match status.code() {
            Some(0 | 3010) => {}
            Some(1602) | Some(-2147023294) => return Err(format!("{name} · установка отменена")),
            _ => return Err(format!("{name} · код установщика {status}")),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installer_selection_and_integrity() {
        assert_eq!(packages(false, false).count(), 0);
        assert_eq!(packages(true, false).next().unwrap().0, "ViGEmBus-1.22.0");
        assert_eq!(packages(false, true).next().unwrap().0, "HidHide-1.5.230");
        let root = std::env::temp_dir().join(format!("my-devices-packages-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        for (name, data) in packages(true, true) {
            assert_eq!(&data[..2], b"MZ");
            let file = root.join(name);
            let lock = stage(&file, data).unwrap();
            assert!(fs::write(&file, b"changed").is_err());
            drop(lock);
            let mut changed = OpenOptions::new().write(true).open(&file).unwrap();
            changed.write_all(b"xx").unwrap();
            drop(changed);
            assert!(stage(&file, data).is_err());
            fs::remove_file(file).unwrap();
        }
        fs::remove_dir(root).unwrap();
    }
}
