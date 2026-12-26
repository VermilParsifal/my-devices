pub fn sun_rgba(size: u32) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let mut covered = 0;
            for offset_y in [0.125, 0.375, 0.625, 0.875] {
                for offset_x in [0.125, 0.375, 0.625, 0.875] {
                    let dx = (x as f32 + offset_x) / size as f32 - 0.5;
                    let dy = (y as f32 + offset_y) / size as f32 - 0.5;
                    let radius = dx.hypot(dy);
                    let angle = dy.atan2(dx);
                    let ray =
                        (angle / std::f32::consts::FRAC_PI_4).round() * std::f32::consts::FRAC_PI_4;
                    let across = radius * (angle - ray).sin();
                    let along = radius * (angle - ray).cos();
                    let cap = along - along.clamp(0.32, 0.43);
                    if (radius - 0.20).abs() <= 0.038 || across.hypot(cap) <= 0.033 {
                        covered += 1;
                    }
                }
            }
            pixels.extend([255, 201, 119, (255 * covered / 16) as u8]);
        }
    }
    pixels
}
