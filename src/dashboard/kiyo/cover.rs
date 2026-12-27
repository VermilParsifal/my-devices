use super::*;
use serde::{Deserialize, Serialize};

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
    fn kiyo_pick_cover(c: *mut Wire, n: usize) -> i32;
}

impl Cover {
    pub(super) fn read(choose: bool) -> Result<Option<Self>, String> {
        let mut c = Wire {
            id: [0; 16],
            name: [0; 260],
        };
        let hr = unsafe {
            if choose {
                kiyo_pick_cover(&mut c, size_of::<Wire>())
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
        Ok(Some(Self {
            id: c.id,
            name: String::from_utf16_lossy(&c.name[..n]),
        }))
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
    pub(super) fn show(&mut self, ui: &mut Ui, error: &mut Option<String>) {
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Заставка камеры");
            ui.label("Щёлкни по камере на панели задач, чтобы переключаться между видео и заставкой на всех выходах.");
            ui.horizontal_wrapped(|ui| {
                let mut next=None;
                if ui.button("Выбрать картинку").clicked(){
                    match Self::read(true){Ok(v)=>next=v,Err(e)=>*error=Some(e)}
                }
                if self.name.is_empty(){ui.colored_label(MUTED,"Чёрный кадр");}
                else{
                    if ui.button("Убрать").clicked(){next=Some(Self::default());}
                    ui.label(&self.name);
                }
                if let Some(c)=next{
                    match c.persist(){Ok(())=>*self=c,Err(e)=>*error=Some(e)}
                }
            });
            ui.small("PNG или JPEG · Сохраняется в пресете. При включённой заставке камера снимает только для открытого предпросмотра.");
        });
        ui.add_space(GUTTER);
    }
}
