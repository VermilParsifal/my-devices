use super::*;
use serde::{Deserialize, Serialize};
use std::{fs, io, os::windows::ffi::OsStringExt, path::Path};

pub(super) fn directory() -> io::Result<PathBuf> {
    Ok(preference_path()
        .ok_or_else(|| io::Error::other("Нет LOCALAPPDATA"))?
        .with_file_name("Kiyo"))
}

fn copy_new(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to.parent().unwrap())?;
    let mut input = fs::File::open(from)?;
    let mut output = fs::File::create_new(to)?;
    let result = io::copy(&mut input, &mut output).and_then(|_| output.sync_all());
    drop(output);
    if result.is_err() {
        let _ = fs::remove_file(to);
    }
    result
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Cover {
    pub(super) id: [u8; 16],
    pub(super) name: String,
}

#[repr(C, align(4))]
struct Wire {
    id: [u8; 16],
    name: [u16; 260],
}
unsafe extern "C" {
    fn kiyo_cover(c: *mut Wire, n: usize, write: i32) -> i32;
    fn kiyo_pick_cover(c: *mut Wire, n: usize, path: *mut u16, png: *mut i32) -> i32;
}

impl Cover {
    pub(super) fn available(&self) -> bool {
        self.id != [0; 16]
            && self
                .runtime()
                .and_then(fs::metadata)
                .is_ok_and(|m| m.len() == 3110400)
    }
    fn key(&self) -> String {
        // The wire contains the native little-endian Windows GUID.
        let guid = windows::core::GUID::from_values(
            u32::from_le_bytes(self.id[..4].try_into().unwrap()),
            u16::from_le_bytes(self.id[4..6].try_into().unwrap()),
            u16::from_le_bytes(self.id[6..8].try_into().unwrap()),
            self.id[8..].try_into().unwrap(),
        );
        format!("{{{guid:?}}}")
    }
    fn runtime(&self) -> io::Result<PathBuf> {
        Ok(PathBuf::from(
            std::env::var_os("ProgramFiles").ok_or_else(|| io::Error::other("Нет ProgramFiles"))?,
        )
        .join("my-devices/Camera")
        .join(self.key())
        .with_extension("nv12"))
    }
    fn local(&self) -> io::Result<PathBuf> {
        Ok(directory()?.join("covers").join(self.key()))
    }
    pub(super) fn migrate(&self) -> io::Result<()> {
        if self.id == [0; 16] {
            return Ok(());
        }
        let base = self.local()?;
        for ext in ["png", "jpg", "nv12"] {
            if base.with_extension(ext).try_exists()? {
                return Ok(());
            }
        }
        let path = self.runtime()?;
        if path.try_exists()? {
            copy_new(&path, &base.with_extension("nv12"))?;
        }
        Ok(())
    }
    pub(super) fn remove(&self) -> io::Result<()> {
        if self.id == [0; 16] {
            return Ok(());
        }
        let base = self.local()?;
        for path in [
            base.with_extension("png"),
            base.with_extension("jpg"),
            base.with_extension("nv12"),
            self.runtime()?,
        ] {
            if let Err(e) = fs::remove_file(path)
                && e.kind() != io::ErrorKind::NotFound
            {
                return Err(e);
            }
        }
        Ok(())
    }

    pub(super) fn read(choose: bool) -> Result<Option<Self>, String> {
        let mut c = Wire {
            id: [0; 16],
            name: [0; 260],
        };
        let mut path = [0u16; 4096];
        let mut png = 0;
        let hr = unsafe {
            if choose {
                kiyo_pick_cover(&mut c, size_of::<Wire>(), path.as_mut_ptr(), &mut png)
            } else {
                kiyo_cover(&mut c, size_of::<Wire>(), 0)
            }
        };
        if hr == 1 {
            return Ok(None);
        }
        if hr < 0 {
            return Err(format!("Не удалось подготовить изображение · 0x{hr:08X}"));
        }
        let n = c.name.iter().position(|x| *x == 0).unwrap_or(259);
        let cover = Self {
            id: c.id,
            name: String::from_utf16_lossy(&c.name[..n]),
        };
        if choose {
            let end = path.iter().position(|v| *v == 0).unwrap_or(path.len());
            let source = PathBuf::from(std::ffi::OsString::from_wide(&path[..end]));
            if let Err(e) = cover.local().and_then(|dest| {
                copy_new(
                    &source,
                    &dest.with_extension(if png != 0 { "png" } else { "jpg" }),
                )
            }) {
                if let Ok(runtime) = cover.runtime() {
                    let _ = fs::remove_file(runtime);
                }
                return Err(format!("Не удалось скопировать заставку · {e}"));
            }
        }
        Ok(Some(cover))
    }
    pub(super) fn persist(&self) -> Result<(), String> {
        let mut c = Wire {
            id: self.id,
            name: [0; 260],
        };
        for (dest, v) in c.name[..259].iter_mut().zip(self.name.encode_utf16()) {
            *dest = v;
        }
        let hr = unsafe { kiyo_cover(&mut c, size_of::<Wire>(), 1) };
        if hr < 0 {
            return Err(format!("Не удалось выбрать заставку · 0x{hr:08X}"));
        }
        Ok(())
    }
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        library: &mut profiles::Library,
        error: &mut Option<String>,
    ) {
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Заставка камеры");
            ui.label("Щёлкни по камере на панели задач, чтобы переключаться между видео и заставкой на всех выходах.");
            ui.horizontal_wrapped(|ui| {
                let mut next = None;
                if ui.button("Выбрать картинку").clicked(){
                    match Self::read(true) {
                        Ok(v) => next = v,
                        Err(e) => *error = Some(e),
                    }
                }
                if self.name.is_empty(){ui.colored_label(MUTED,"Чёрный кадр");}
                else{
                    if ui.button("Убрать").clicked(){next=Some(Self::default());}
                    ui.label(&self.name);
                }
                if let Some(c) = next && let Err(e) = library.replace_cover(self,c) {
                    *error = Some(e);
                }
            });
            ui.small("PNG или JPEG · Сохраняется в пресете. При включённой заставке камера снимает только для открытого предпросмотра.");
        });
        ui.add_space(GUTTER);
    }
}

#[test]
fn cover_uses_native_guid_and_keeps_original() {
    let cover = Cover {
        id: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16],
        name: "../source.png".into(),
    };
    assert_eq!(cover.key(), "{04030201-0605-0807-090A-0B0C0D0E0F10}");
    let root = std::env::temp_dir().join(format!("cover-test-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let source = root.join("source.png");
    let dest = root.join("covers").join(cover.key()).with_extension("png");
    fs::write(&source, b"original").unwrap();
    copy_new(&source, &dest).unwrap();
    fs::write(&source, b"changed").unwrap();
    assert!(copy_new(&source, &dest).is_err());
    assert_eq!(fs::read(&dest).unwrap(), b"original");
    fs::remove_file(dest).unwrap();
    assert_eq!(fs::read(&source).unwrap(), b"changed");
    fs::remove_dir_all(root).unwrap();
}
