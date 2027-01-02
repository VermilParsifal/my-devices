#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verified_side_and_bindings() {
        let mut p = [0; 64];
        p[0] = 137;
        assert_eq!(independent(&p), Ok(false));
        p[3] = 1;
        assert_eq!(independent(&p), Ok(true));
        let mut base = vec![[0; 4]; 128];
        for (i, v) in [
            (65, [10, 36, 0, 0]),
            (96, [13, 6, 0, 0]),
            (102, [13, 6, 1, 0]),
        ] {
            base[i] = v;
        }
        let mut mapped = base.clone();
        for (i, h) in [(65, 104), (96, 105), (102, 106)] {
            mapped[i] = [0, 0, h, 0];
        }
        assert_eq!(changes(0, &base, &mapped).unwrap(), vec![65, 96, 102]);
        assert_eq!(changes(0, &mapped, &base).unwrap(), vec![65, 96, 102]);
        mapped[59] = [0, 0, 4, 0];
        assert!(changes(0, &base, &mapped).is_err());
    }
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
use super::super::studio::{Config, Job, Light, Output, Sequence, Timers, keyboard::safe_binding};
use super::*;
mod live;
mod encoder;
mod reactive;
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
// HTK3100UA v104: 00 follows the keys, 01 renders the independent strip.
fn independent(o: &Packet) -> Res<bool> {
    match o[3] {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err("Неизвестный режим синхронизации."),
    }
}
struct Link {
    file: File,
    wired: bool,
}
impl Link {
    fn status(&self) -> Res<Packet> {
        let s = request(&self.file, &[247], true).ok_or(ERR)?;
        battery(&s).ok_or(ERR)?;
        Ok(s)
    }
    fn send(&self, p: Packet) -> Res<()> {
        if self.wired {
            request(&self.file, &p, false).ok_or(ERR)?;
            return Ok(());
        }
        let s = self.status()?;
        if s[0] != 0 || s[5] != 1 {
            return Err("Приёмник занят. Повтори операцию.");
        }
        thread::sleep(Duration::from_millis(70));
        request(&self.file, &p, false).ok_or(ERR)?;
        Ok(())
    }
    fn read(&self, h: &[u8]) -> Res<Packet> {
        if self.wired {
            return request(&self.file, &packet(h, &[]), true).ok_or(ERR);
        }
        self.send(packet(h, &[]))?;
        for _ in 0..6 {
            thread::sleep(Duration::from_millis(105));
            if self.status()?[0] == 1 {
                return request(&self.file, &[252], true).ok_or(ERR);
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
            independent: independent(&o)?,
            debounce: d,
            mac: o[1] == 1,
            timers: Some(Timers::decode(&t)),
            ..Default::default()
        };
        for i in 0..2 {
            let r = self.simple(135 + i)?;
            c.lights[i as usize] = Light::decode(&r);
        }
        c.validate()?;
        Ok(c)
    }
    fn layer(&self, layer: u8) -> Res<Vec<[u8; 4]>> {
        let mut map = Vec::new();
        for page in 0..8 {
            for v in self.key_block(layer, page)?.chunks_exact(4) {
                map.push(v.try_into().unwrap());
            }
        }
        Ok(map)
    }
    fn bind(&self, layer: u8, pos: u8, v: [u8; 4]) -> Res<()> {
        let prev = self.key_block(layer, pos / 16)?;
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
            self.write(p)?;
            let mut expected = prev;
            expected[x..x + 4].copy_from_slice(&v);
            if self.key_block(layer, pos / 16)? != expected {
                return Err("Проверка блока клавиш после записи не прошла.");
            }
        }
        Ok(())
    }
    fn strip(&self) -> Res<Vec<u8>> {
        let mut data = Vec::new();
        for i in 0..6 {
            data.extend(self.block(&[147, 0, 255, i])?);
        }
        data.truncate(378);
        Ok(data)
    }
    fn upload(&self, cmd: u8, slot: u8, bytes: &[u8]) -> Res<()> {
        let count = bytes.len().div_ceil(56);
        for (i, b) in bytes.chunks(56).enumerate() {
            let end = u8::from(i + 1 == count);
            let p = if matches!(cmd, 12 | 19) {
                packet(&[cmd, slot, 255, i as u8, b.len() as u8, end], b)
            } else {
                packet(&[11, slot, i as u8, 56, end], b)
            };
            self.write(p)?;
        }
        for (i, b) in bytes.chunks(64).enumerate() {
            let r = if matches!(cmd, 12 | 19) {
                self.block(&[128 + cmd, slot, 255, i as u8])?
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
fn changes(layer: u8, current: &[[u8; 4]], map: &[[u8; 4]]) -> Res<Vec<usize>> {
    use super::super::layout::{ROWS, index, standard};
    let mut result = vec![];
    for (i, (&prev, &v)) in current.iter().zip(map).enumerate() {
        if prev == v {
            continue;
        }
        let base = standard(layer, i);
        if !ROWS.iter().flat_map(|r| r.iter()).any(|&h| index(h) == i)
            || (i == 59 && layer < 3 && v != base)
            || !safe_binding(v, base)
            || !safe_binding(prev, base)
        {
            return Err(
                "Есть системная клавиша, пара или неизвестное назначение. Слой не изменён.",
            );
        }
        result.push(i);
    }
    Ok(result)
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
const VERSION: &str = "Для настройки требуется HTK3100UA v104.";
pub(super) fn verify_usb(file: &File) -> Res<()> {
    let id = request(file, &packet(&[143], &[]), true).ok_or(ERR)?;
    if id[..10] != [143, 241, 11, 0, 0, 6, 0, 4, 1, 0] {
        return Err(VERSION);
    }
    Ok(())
}
fn checked_link() -> Res<Link> {
    let ids = devices::connected_ids().ok_or(ERR)?;
    if ids.iter().any(|id| id.starts_with(devices::SKYFALL_USB)) {
        devices::skyfall_usb(&ids).ok_or(ERR)?;
        let file = open(true).ok_or(ERR)?;
        verify_usb(&file)?;
        return Ok(Link { file, wired: true });
    }
    let l = Link { file: open(false).ok_or(ERR)?, wired: false };
    match verify(&l.file, &l.status()?) {
        Some(true) => (),
        Some(false) => return Err(OTHER_MODEL),
        None => return Err("Нет ответа на запрос модели. Операция отменена."),
    }
    let id = l.simple(143)?;
    if id[1..5] != 3057u32.to_le_bytes() || id[7..9] != [4, 1] {
        return Err(VERSION);
    }
    Ok(l)
}
pub(in crate::dashboard::skyfall) fn execute(job: Job) -> Res<Output> {
    if let Job::Custom(mut fx, monitor, points, stop) = job {
        if !fx.valid() {
            return Err("Проверь настройки эффекта.");
        }
        loop {
            if !matches!(stop.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)) {
                return Ok(Output::Saved);
            }
            if crate::session::remote() || crate::session::play() {
                std::thread::sleep(Duration::from_millis(250));
                continue;
            }
            let link = {
                let _guard = BUS.lock().unwrap_or_else(|e| e.into_inner());
                checked_link()
            };
            let result = link.and_then(|l| live::play(&l, &mut fx, &monitor, &points, &stop));
            if let Ok(mut cache) = LIVE_LEVEL.lock() {
                *cache = None;
            }
            if let Ok(mut view) = monitor.lock() {
                view.frame = None;
                view.latency_ms = None;
            }
            match result {
                Ok(()) => return Ok(Output::Saved),
                Err(e) if e == OTHER_MODEL || e == VERSION => return Err(e),
                Err(_) => {
                    if !matches!(
                        stop.recv_timeout(Duration::from_millis(800)),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    ) {
                        return Ok(Output::Saved);
                    }
                }
            }
        }
    }
    let _guard = BUS.lock().unwrap_or_else(|e| e.into_inner());
    let l = checked_link()?;
    if let Job::Stream(light, microphone, stop) = job {
        let old = l.simple(135)?;
        if l.simple(135)?[1..8] != old[1..8] {
            return Err("Параметры света нестабильны.");
        }
        light.validate(false)?;
        if !matches!(light.mode, 21 | 22) {
            return Err("Неизвестный эффект ПК.");
        }
        let h = light.header(false);
        l.write(packet(&h, &[]))?;
        let active = l.simple(135)?;
        if active[1..8] != h[1..8] {
            return Err("Не удалось включить эффект.");
        }
        drop(_guard);
        let result = reactive::play(&l, light.mode, microphone, stop);
        let _lock = BUS.lock().unwrap_or_else(|e| e.into_inner());
        // The last live frame may still be travelling over the receiver.
        let attempts = if l.wired { 0 } else { 12 };
        for _ in 0..attempts {
            let s = l.status()?;
            if s[0] == 0 && s[5] == 1 {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        if l.simple(135)?[1..8] == h[1..8] {
            let mut restore = old;
            restore[0] = 7;
            l.write(packet(&restore[..8], &[]))?;
            if l.simple(135)?[1..8] != old[1..8] {
                return Err("Не удалось восстановить подсветку.");
            }
        }
        result?;
        return Ok(Output::Saved);
    }
    match job {
        Job::MKeys(on) => return encoder::m_keys(&l,on),
        Job::Function(layer,pos,action) if layer<5 && pos<128=>{
            let prev=l.layer(layer)?;
            if action==crate::functions::Action::ShowDevices {
                for other in 0..5 {
                    let map=if other==layer {&prev} else {&l.layer(other)?};
                    if map.iter().enumerate().any(|(i,v)|{
                        (other!=layer || i!=pos as usize) && matches!(v[0],0|24)
                            && v[1..].contains(&action.binding()[2])
                    }){
                        return Err("F13 уже назначена в другом месте. Сначала освободи её.");
                    }
                }
            }
            action.check_key()?;
            l.bind(layer,pos,action.binding())?;
            if let Err(e)=action.enable(true){
                l.bind(layer,pos,prev[pos as usize])?;
                return Err(e)
            }
            return Ok(Output::Keys(layer,l.layer(layer)?))
        }
        Job::Encoder(on) => return encoder::apply(&l,on),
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
                return Err("Для эффекта с ПК нажми «Запустить».");
            }
            let main = if side {
                if !independent(&l.simple(137)?)? {
                    return Err("Сначала отключи синхронизацию подсветки.");
                }
                Some(l.simple(135)?)
            } else {
                None
            };
            let h = v.header(side);
            l.write(packet(&h, &[]))?;
            let reply = l.simple(h[0] + 128)?;
            if reply[1..8] != h[1..8] {
                return Err("Параметры подсветки не подтверждены. Перечитай настройки.");
            }
            if let Some(old) = main {
                if !independent(&l.simple(137)?)? || l.simple(135)?[1..8] != old[1..8] {
                    return Err("Изменились настройки основной зоны. Перечитай подсветку.");
                }
            }
            return Ok(Output::Zone(side, Light::decode(&reply)));
        }
        Job::Sync(separate) => {
            let o = l.simple(137)?;
            if o[1] != 0 || o[2] != 0 {
                return Err("Неизвестный режим Fn.");
            }
            if independent(&o)? != separate {
                l.write(packet(&[9, 0, 0, separate as u8], &[]))?;
            }
            let check = l.simple(137)?;
            if check[1..3] != o[1..3] || independent(&check)? != separate {
                return Err("Синхронизация не подтверждена.");
            }
            return Ok(Output::Sync(separate));
        }
        Job::Timing(d, s) if d <= 10 && s.valid() => {
            let mut t = l.simple(145)?;
            if t[8..16] != l.simple(145)?[8..16] {
                return Err("Таймеры различаются.");
            }
            if Timers::decode(&t) != s {
                s.patch(&mut t);
                l.write(packet(&[17], &t[8..16]))?;
            }
            if l.simple(145)?[8..16] != t[8..16] {
                return Err("Таймер не подтверждён.");
            }
            if l.simple(134)?[1] != d {
                l.write(packet(&[6, d], &[]))?;
            }
            if l.simple(134)?[1] != d {
                return Err("Дребезг не подтверждён.");
            }
            return Ok(Output::Saved);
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
        Job::ReadKeys(layer) if layer < 5 => return Ok(Output::Keys(layer, l.layer(layer)?)),
        Job::Key(layer, pos, v) if layer < 5 && pos < 128 => {
            let show=crate::functions::Action::ShowDevices;
            let remove=show.enabled() && v!=show.binding() && l.layer(layer)?[pos as usize]==show.binding();
            l.bind(layer, pos, v)?;
            if remove {show.enable(false)?;}
            return Ok(Output::Keys(layer, l.layer(layer)?));
        }
        Job::Restore(layer, map) if layer < 5 && map.len() == 128 => {
            let current = l.layer(layer)?;
            let changes = changes(layer, &current, &map)?;
            for i in changes {
                l.bind(layer, i as u8, map[i]).map_err(
                    |_| "Запись прервана. Перечитай слой, часть назначений могла измениться.",
                )?;
            }
            if l.layer(layer)? != map {
                return Err("Слой не совпал после записи.");
            }
            return Ok(Output::Keys(layer, map));
        }
        Job::ReadMacro(slot) if slot < 16 => {
            let mut data = Vec::new();
            for i in 0..4 {
                data.extend(l.block(&[139, slot, i])?);
            }
            return Ok(Output::Sequence(Sequence::decode(slot, &data)?));
        }
        Job::Macro(slot, m) if slot < 16 => {
            l.upload(11, slot, &m.encode()?)?;
            return Ok(Output::Saved);
        }
        Job::ReadStrip => {
            let data = l.strip()?;
            return Ok(Output::Strip(
                data[..114]
                    .chunks_exact(3)
                    .map(|v| [v[0], v[1], v[2]])
                    .collect(),
            ));
        }
        Job::Strip(pic) if pic.len() == 38 => {
            // v104 ignores the slot byte. Keep all bytes beyond the 38 visible LEDs.
            let mut data = l.strip()?;
            let colors = pic.concat();
            if data[..114] != colors {
                data[..114].copy_from_slice(&colors);
                l.upload(19, 0, &data)?;
            }
            return Ok(Output::Strip(pic));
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

#[cfg(test)]
#[test]
#[ignore = "requires wired Skyfall 100 v104, reads only"]
fn skyfall_usb_read_only() {
    let sample = super::read(&Sample::default());
    println!("{sample:?}");
    assert!(sample.wired() && sample.error.is_none() && sample.level.is_none());
    let _guard = BUS.lock().unwrap();
    let l = checked_link().unwrap();
    assert!(l.wired);
    let c = l.config().unwrap();
    println!("main {} side {} independent {}", c.lights[0].mode, c.lights[1].mode, c.independent);
}
