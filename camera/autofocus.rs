mod focus;
use focus::{Lens, Scan};
use std::{ffi::c_void, time::Instant};

struct Sensor {
    ctx: *mut c_void,
    control: unsafe extern "C" fn(*mut c_void, i32, i32) -> bool,
}
impl Lens for Sensor {
    fn set(&self, value: i32, auto: bool) -> bool {
        unsafe { (self.control)(self.ctx, value, if auto { 1 } else { 2 }) }
    }
    fn is_auto(&self) -> bool {
        unsafe { (self.control)(self.ctx, 0, 0) }
    }
}

// The caller owns the sensor until finish and serializes access under the pump lock.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kiyo_focus_begin(
    ctx: *mut c_void,
    control: unsafe extern "C" fn(*mut c_void, i32, i32) -> bool,
    value: i32,
) -> *mut c_void {
    Scan::new(Sensor { ctx, control }, 0, 255, 1, value)
        .map_or(std::ptr::null_mut(), |s| Box::into_raw(Box::new(s)).cast())
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kiyo_focus_frame(
    handle: *mut c_void,
    pixels: *const u8,
    width: u32,
    height: u32,
) -> bool {
    let scan = unsafe { &mut *handle.cast::<Scan<Sensor>>() };
    let (w, h) = (width as usize, height as usize);
    let y = unsafe { std::slice::from_raw_parts(pixels, w * h) };
    // Use the same sampling grid as the UI, before any software filters.
    let score = focus::sharpness([800, 450], |i| {
        i32::from(y[(i / 800 * h / 450) * w + i % 800 * w / 800])
    });
    scan.advance(score, Instant::now()).is_some()
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kiyo_focus_finish(handle: *mut c_void) {
    drop(unsafe { Box::from_raw(handle.cast::<Scan<Sensor>>()) });
}
