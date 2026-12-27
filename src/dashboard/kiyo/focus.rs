use super::{Camera, kiyo_control};
use eframe::egui::Color32;
use std::time::Instant;

#[path = "../../../camera/focus.rs"]
mod engine;

impl engine::Lens for &Camera {
    fn set(&self, value: i32, auto: bool) -> bool {
        let mut p = super::Control {
            value,
            flags: if auto { 1 } else { 2 },
            ..Default::default()
        };
        unsafe { kiyo_control(self.0, 16, &mut p, 1) >= 0 }
    }
    fn is_auto(&self) -> bool {
        self.read(16).is_some_and(|p| p.flags == 1)
    }
}

pub(super) struct Scan<'a>(engine::Scan<&'a Camera>);
impl<'a> Scan<'a> {
    pub(super) fn new(camera: &'a Camera) -> Option<Self> {
        let p = camera.read(16).filter(|p| p.can_refocus())?;
        Some(Self(engine::Scan::new(
            camera, p.min, p.max, p.step, p.value,
        )?))
    }
    pub(super) fn advance(
        &mut self,
        frame: &[Color32],
        size: [usize; 2],
        time: Instant,
    ) -> Option<bool> {
        if frame.len() != size[0] * size[1] {
            return Some(false);
        }
        let score = engine::sharpness(size, |i| {
            let c = frame[i];
            (i32::from(c.r()) + 2 * i32::from(c.g()) + i32::from(c.b())) / 4
        });
        self.0.advance(score, time)
    }
}
