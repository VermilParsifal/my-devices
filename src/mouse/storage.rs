use super::*;
use std::{io, path::Path, sync::OnceLock};
fn category(name: &str) -> Option<&'static str> {
    if matches!(name, "default-stage" | "follow-dpi" | "buttons-0.json") {
        return Some("settings");
    }
    let (kind, rest) = name.split_once('-')?;
    let (number, ext) = rest.split_once('.')?;
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    match (kind, ext) {
        ("profile", "bin" | "json") => Some("profiles"),
        ("buttons", "json") => Some("bindings"),
        ("2610" | "buttons", "bin") => Some("backups"),
        _ => None,
    }
}

fn migrate(root: &Path) -> io::Result<()> {
    for dir in ["profiles", "settings", "backups", "bindings"] {
        fs::create_dir_all(root.join(dir))?;
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        if let Some(dir) = name.to_str().and_then(category) {
            let target = root.join(dir).join(name);
            if !target.try_exists()? {
                fs::rename(entry.path(), target)?;
            }
        }
    }
    Ok(())
}

fn directory(name: &str) -> Result<PathBuf> {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    static INIT: std::sync::Mutex<()> = std::sync::Mutex::new(());
    if ROOT.get().is_none() {
        let _guard = INIT.lock().unwrap_or_else(|e| e.into_inner());
        if ROOT.get().is_none() {
            let root =
                PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("Нет папки приложения")?)
                    .join("my-devices/Pulsar");
            migrate(&root).map_err(|e| format!("Не удалось перенести данные Pulsar · {e}"))?;
            let _ = ROOT.set(root);
        }
    }
    let path = ROOT.get().unwrap().join(name);
    fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    Ok(path)
}

pub fn folder() -> Result<PathBuf> {
    directory("profiles")
}

pub(super) fn bindings_dir() -> Result<PathBuf> {
    directory("bindings")
}

pub(super) fn preferences() -> Result<PathBuf> {
    directory("settings")
}

pub(super) fn backups() -> Result<PathBuf> {
    directory("backups")
}

#[test]
fn migrate_pulsar_files_without_overwriting() {
    let root = std::env::temp_dir().join(format!("pulsar-test-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    for file in [
        "buttons-0.json",
        "profile-1.bin",
        "2610-1234.bin",
        "buttons-1234.bin",
        "default-stage",
        "follow-dpi",
        "buttons-private.bin",
    ] {
        fs::write(root.join(file), file).unwrap();
    }
    migrate(&root).unwrap();
    fs::write(root.join("buttons-0.json"), "conflict").unwrap();
    migrate(&root).unwrap();
    for file in [
        "settings/buttons-0.json",
        "profiles/profile-1.bin",
        "backups/2610-1234.bin",
        "backups/buttons-1234.bin",
        "settings/default-stage",
        "settings/follow-dpi",
        "buttons-private.bin",
    ] {
        assert_eq!(
            fs::read_to_string(root.join(file)).unwrap(),
            file.rsplit('/').next().unwrap()
        );
    }
    assert_eq!(
        fs::read_to_string(root.join("buttons-0.json")).unwrap(),
        "conflict"
    );
    fs::remove_dir_all(root).unwrap();
}
