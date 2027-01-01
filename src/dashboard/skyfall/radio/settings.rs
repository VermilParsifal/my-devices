#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_unrelated_replies() {
        for head in [[135, 1, 4, 4, 7, 30, 204, 240], [0, 84, 0, 0, 1, 1, 1, 0]] {
            let mut p = [0; 64];
            p[..8].copy_from_slice(&head);
            assert!(!valid_block(144, &p));
        }
        assert!(valid_block(144, &[0; 64]));
    }
    #[test]
    fn checksum_position() {
        let k = packet(&[16, 1, 0, 59], &[10, 1, 0, 0]);
        assert_eq!(k[7], 179);
        assert_eq!(k[8], 10);
        let l = packet(&[7, 1, 4, 4, 7, 30, 204, 240], &[]);
        assert_eq!(l[7], 240);
        assert_eq!(l[8], 14);
    }
}
use super::super::studio::{Config, Job, Light, Output};
use super::*;
type Packet = [u8; 64];
type Res<T> = Result<T, &'static str>;
const ERR: &str = "Нет ответа. Разбуди клавиатуру и закрой SyncHUB.";
fn check(p: &mut Packet) {
    let n = if matches!(p[0], 7 | 8) { 8 } else { 7 };
    p[n] = !p[..n].iter().copied().fold(0u8, u8::wrapping_add);
}
fn packet(head: &[u8], payload: &[u8]) -> Packet {
    let mut p = [0; 64];
    p[..head.len()].copy_from_slice(head);
    p[8..8 + payload.len()].copy_from_slice(payload);
    check(&mut p);
    p
}
struct Link(File);
impl Link {
    fn status(&self) -> Res<Packet> {
        let s = request(&self.0, &[247], true).ok_or(ERR)?;
        battery(&s).ok_or(ERR)?;
        Ok(s)
    }
    fn send(&self, p: Packet) -> Res<()> {
        let s = self.status()?;
        if s[0] != 0 || s[5] != 1 {
            return Err("Приёмник занят. Повтори операцию.");
        }
        thread::sleep(Duration::from_millis(70));
        request(&self.0, &p, false).ok_or(ERR)?;
        Ok(())
    }
    fn read(&self, h: &[u8]) -> Res<Packet> {
        self.send(packet(h, &[]))?;
        for _ in 0..6 {
            thread::sleep(Duration::from_millis(105));
            if self.status()?[0] == 1 {
                return request(&self.0, &[252], true).ok_or(ERR);
            }
        }
        Err(ERR)
    }
    fn simple(&self, c: u8) -> Res<Packet> {
        for _ in 0..3 {
            let p = self.read(&[c])?;
            if p[0] == c {
                return Ok(p);
            }
        }
        Err("Пришёл ответ другой команды.")
    }
    fn write(&self, p: Packet) -> Res<()> {
        self.send(p)?;
        thread::sleep(Duration::from_millis(360));
        Ok(())
    }
    fn block(&self, h: &[u8]) -> Res<Packet> {
        let mut last = None;
        for _ in 0..5 {
            let p = self.read(h)?;
            if !valid_block(h[0], &p) {
                last = None;
                continue;
            }
            if last == Some(p) {
                return Ok(p);
            }
            last = Some(p)
        }
        Err("Повторные чтения блока не совпали. Данные отклонены.")
    }
    fn key_block(&self, layer: u8, page: u8) -> Res<Packet> {
        if layer < 3 {
            self.block(&[138, layer, 255, page])
        } else {
            self.block(&[144, layer - 3, 0, 255, page])
        }
    }
    fn config(&self) -> Res<Config> {
        let p = self.simple(132)?[1];
        let o = self.simple(137)?;
        let d = self.simple(134)?[1];
        let t = self.simple(145)?;
        let mut c = Config {
            profile: p,
            independent: o[3] == 0,
            debounce: d,
            mac: o[1] == 1,
            sleep: u16::from_le_bytes([t[10], t[11]]),
            ..Default::default()
        };
        for i in 0..2 {
            let r = self.simple(135 + i)?;
            c.lights[i as usize] = Light::decode(&r);
        }
        c.validate()?;
        Ok(c)
    }
    fn upload(&self, cmd: u8, slot: u8, bytes: &[u8]) -> Res<()> {
        let count = bytes.len().div_ceil(56);
        for (i, b) in bytes.chunks(56).enumerate() {
            let end = u8::from(i + 1 == count);
            let p = if cmd == 12 {
                packet(&[12, slot, 255, i as u8, b.len() as u8, end], b)
            } else {
                packet(&[11, slot, i as u8, 56, end], b)
            };
            self.write(p)?;
        }
        for (i, b) in bytes.chunks(64).enumerate() {
            let r = if cmd == 12 {
                self.block(&[140, slot, 255, i as u8])?
            } else {
                self.block(&[139, slot, i as u8])?
            };
            if &r[..b.len()] != b {
                return Err("Записанный блок не совпал при проверке.");
            }
        }
        Ok(())
    }
}
fn valid_block(cmd: u8, p: &Packet) -> bool {
    // A pending LED/status reply sometimes replaces a matrix block on v104.
    if matches!(cmd, 138 | 144) {
        return p.chunks_exact(4).all(|x| x[0] <= 24)
            && !(p[0] == 0
                && p[1] <= 100
                && p[2] == 0
                && p[3] == 0
                && p[4] == 1
                && p[5] == 1
                && matches!(p[6], 1 | 3));
    }
    true
}
pub(in crate::dashboard::skyfall) fn execute(job: Job) -> Res<Output> {
    let _guard = BUS.lock().unwrap_or_else(|e| e.into_inner());
    let l = Link(open().ok_or(ERR)?);
    match verify(&l.0, &l.status()?) {
        Some(true) => (),
        Some(false) => return Err(OTHER_MODEL),
        None => return Err("Нет ответа на запрос модели. Операция отменена."),
    }
    let id = l.simple(143)?;
    if id[1..5] != 3057u32.to_le_bytes() || id[7..9] != [4, 1] {
        return Err("Для настройки требуется HTK3100UA v104.");
    }
    match job {
        Job::Read => {}
        Job::Reset => {
            l.write(packet(&[1], &[]))?;
            thread::sleep(Duration::from_secs(2));
        }
        Job::Switch(p) if p < 3 => {
            l.write(packet(&[4, p], &[]))?;
            if l.simple(132)?[1] != p {
                return Err("Профиль не переключился.");
            }
        }
        Job::Zone(side, v) => {
            v.validate(side)?;
            if matches!(v.mode, 21 | 22) {
                return Err("Реактивная подсветка SyncHUB требует USB.");
            }
            let h = v.header(side);
            l.write(packet(&h, &[]))?;
            if l.simple(h[0] + 128)?[1..8] != h[1..8] {
                return Err("Параметры подсветки не подтверждены. Перечитай настройки.");
            }
        }
        Job::Sync(independent) => {
            let o = l.simple(137)?;
            if o[1] > 1 || o[2] != 0 {
                return Err("Неизвестный режим Fn.");
            }
            l.write(packet(&[9, o[2], 0, (!independent) as u8], &[]))?;
            if (l.simple(137)?[3] == 0) != independent {
                return Err("Синхронизация не подтверждена.");
            }
        }
        Job::Timing(d, s) if d <= 10 && s <= 64800 => {
            let mut t = l.simple(145)?;
            if t[8..16] != l.simple(145)?[8..16] {
                return Err("Таймеры различаются.");
            }
            t[10..12].copy_from_slice(&s.to_le_bytes());
            l.write(packet(&[17], &t[8..16]))?;
            if l.simple(145)?[8..16] != t[8..16] {
                return Err("Таймер не подтверждён.");
            }
            l.write(packet(&[6, d], &[]))?;
            if l.simple(134)?[1] != d {
                return Err("Дребезг не подтверждён.");
            }
        }
        Job::Pair(layer, a, b, kind) if layer < 3 && a != b && matches!(kind, 22 | 23) => {
            use super::super::layout::{index, standard};
            let (i, j) = (index(a), index(b));
            let mut map = vec![];
            for p in 0..8 {
                for v in l.key_block(layer, p)?.chunks_exact(4) {
                    map.push(<[u8; 4]>::try_from(v).unwrap())
                }
            }
            let old = [map[i], map[j]];
            let default = [standard(layer, i), standard(layer, j)];
            let vals = if old == default {
                let n = (0..4)
                    .find(|n| !map.iter().any(|v| v[0] == kind && v[1] == *n))
                    .ok_or("Нет свободной пары.")?;
                [[kind, n, a, 0], [kind, n, b, 0]]
            } else if old[0][0] == kind && old[0][..2] == old[1][..2] {
                default
            } else {
                return Err("Выбери две свободные клавиши или существующую пару.");
            };
            for (pos, v) in [(i, vals[0]), (j, vals[1])] {
                l.write(packet(&[10, layer, pos as u8, 0, 0, 1, 0], &v))
                    .map_err(|_| "Пара могла записаться частично. Перечитай профиль.")?;
                map[pos] = v;
            }
            for pos in [i, j] {
                let p = l.key_block(layer, (pos / 16) as u8)?;
                let x = pos % 16 * 4;
                if p[x..x + 4] != map[pos] {
                    return Err("Пара не подтверждена. Перечитай профиль.");
                }
            }
            return Ok(Output::Keys(layer, map));
        }
        Job::ReadKeys(layer) if layer < 5 => {
            let mut map = vec![];
            for i in 0..8 {
                for v in l.key_block(layer, i)?.chunks_exact(4) {
                    map.push(<[u8; 4]>::try_from(v).unwrap())
                }
            }
            return Ok(Output::Keys(layer, map));
        }
        Job::Key(layer, pos, v) if layer < 5 && pos < 128 => {
            let prev = l.key_block(layer, pos / 16)?;
            let x = usize::from(pos % 16) * 4;
            if matches!(prev[x], 22 | 23) {
                return Err("Сперва сними назначенную пару.");
            }
            if prev[x..x + 4] != v {
                let p = if layer < 3 {
                    packet(&[10, layer, pos, 0, 0, 1, 0], &v)
                } else {
                    packet(&[16, layer - 3, 0, pos], &v)
                };
                l.write(p)?;
                let mut expected = prev;
                expected[x..x + 4].copy_from_slice(&v);
                if l.key_block(layer, pos / 16)? != expected {
                    return Err("Проверка блока клавиш после записи не прошла.");
                }
            }
            return Ok(Output::Key(layer, pos, v));
        }
        Job::Macro(slot, m) if slot < 16 => {
            l.upload(11, slot, &m.encode()?)?;
            return Ok(Output::Saved);
        }
        Job::Picture(slot, pic) if slot < 5 && pic.len() == 126 => {
            l.upload(12, slot, &pic.concat())?;
            let v = Light {
                mode: 13,
                option: slot,
                ..Default::default()
            };
            l.write(packet(&v.header(false), &[]))?;
            if l.simple(135)?[1] != 13 {
                return Err("Карта записана, включение не подтверждено.");
            }
        }
        Job::ReadPic(slot) if slot < 5 => {
            let mut data = Vec::new();
            for i in 0..6 {
                data.extend(l.block(&[140, slot, 255, i])?)
            }
            return Ok(Output::Picture(
                slot,
                data[..378]
                    .chunks_exact(3)
                    .map(|v| [v[0], v[1], v[2]])
                    .collect(),
            ));
        }
        _ => return Err("Некорректные параметры."),
    }
    Ok(Output::Settings(l.config()?))
}
