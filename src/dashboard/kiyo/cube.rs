// Import standard RGB .cube files. Resample once, never on the video thread.
pub(super) fn parse_cube(src: &str) -> Result<Vec<u8>, String> {
    let error = "Нужен корректный 3D LUT .cube размером от 2 до 65";
    if src.len() > 32 * 1024 * 1024 {
        return Err(error.into());
    }
    let mut n = 0usize;
    let mut data = Vec::new();
    let mut lo = [0.; 3];
    let mut hi = [1.; 3];
    for line in src.trim_start_matches('\u{feff}').lines() {
        let mut words = line.split('#').next().unwrap().split_whitespace();
        let Some(key) = words.next() else { continue };
        let triple = |s: &str| -> Result<[f64; 3], String> {
            let mut v = [0.; 3];
            let mut parts = s.split_whitespace();
            for t in &mut v {
                *t = parts
                    .next()
                    .ok_or(error)?
                    .parse::<f64>()
                    .map_err(|_| error)?;
                if !t.is_finite() {
                    return Err(error.into());
                }
            }
            if parts.next().is_some() {
                return Err(error.into());
            }
            Ok(v)
        };
        let rest = line.split('#').next().unwrap().trim();
        match key {
            "TITLE" => {}
            "LUT_3D_SIZE" if n == 0 => {
                n = words.next().ok_or(error)?.parse().map_err(|_| error)?;
                if !(2..=65).contains(&n) || words.next().is_some() {
                    return Err(error.into());
                }
            }
            "DOMAIN_MIN" => lo = triple(&rest[key.len()..])?,
            "DOMAIN_MAX" => hi = triple(&rest[key.len()..])?,
            _ if data.len() < n.pow(3) => data.push(triple(rest)?),
            _ => return Err(error.into()),
        }
    }
    if n == 0
        || data.len() != n.pow(3)
        || (0..3).any(|i| hi[i] <= lo[i] || !(hi[i] - lo[i]).is_finite())
    {
        return Err(error.into());
    }
    let mut out = Vec::with_capacity(17 * 17 * 17 * 3);
    for b in 0..17 {
        for g in 0..17 {
            for r in 0..17 {
                let mut base = 0;
                let mut t = [0.; 3];
                for (k, v) in [r, g, b].into_iter().enumerate() {
                    let x =
                        ((v as f64 / 16. - lo[k]) / (hi[k] - lo[k])).clamp(0., 1.) * (n - 1) as f64;
                    let i = (x as usize).min(n - 2);
                    base += i * [1, n, n * n][k];
                    t[k] = x - i as f64;
                }
                for c in 0..3 {
                    let lerp = |a: f64, b: f64, u: f64| a * (1. - u) + b * u;
                    let row = |i: usize| lerp(data[base + i][c], data[base + i + 1][c], t[0]);
                    let plane = |i| lerp(row(i), row(i + n), t[1]);
                    out.push((255. * lerp(plane(0), plane(n * n), t[2])).round() as u8);
                }
            }
        }
    }
    Ok(out)
}
#[test]
fn resample_identity_and_reject_invalid_cube() {
    let src = "TITLE \"identity\"\nLUT_3D_SIZE 2 # test\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1";
    let cube = parse_cube(src).unwrap();
    assert_eq!(&cube[24..27], &[128, 0, 0]);
    assert_eq!(&cube[3 * 289..3 * 289 + 3], &[0, 0, 16]);
    assert!(parse_cube(&src.replace("1 1 1", "NaN 1 1")).is_err());
    assert!(parse_cube(&src[..src.len() - 5]).is_err());
    assert!(parse_cube(&format!("DOMAIN_MIN 1 0 0\n{src}")).is_err());
}
