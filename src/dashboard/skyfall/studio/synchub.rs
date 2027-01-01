//! Translation of a single HTK3100UA config_new payload, separate from studio.json.
use super::*;
use serde_json::{Value, json};
use std::io::Read;

type Result<T> = std::result::Result<T, &'static str>;
const FORMAT: &str = "Неверный формат профиля SyncHUB.";
const UNSUPPORTED: &str = "Профиль содержит неподдерживаемые назначения или встроенные макросы.";
const MOUSE: [i64; 5] = [-1000, -999, -998, -996, -997];

fn original(i: usize) -> u32 {
    match standard(0, i) {
        [0, 0, k, 0] => k as u32,
        v => u32::from_be_bytes(v),
    }
}
fn parse(data: &[u8], layer: u8) -> Result<Preset> {
    let v: Value = serde_json::from_slice(data).map_err(|_| FORMAT)?;
    if v["deviceType"]["id"] != 3057 || layer >= 5 || v["fn"].as_bool() != Some(layer >= 3) {
        return Err("Проверь модель и тип выбранного слоя (основной или Fn).");
    }
    if v["magnetismModes"]
        .as_array()
        .is_some_and(|a| a.iter().any(|e| e["option"] != "normal"))
    {
        return Err(UNSUPPORTED);
    }
    let mut bindings: Vec<_> = (0..128).map(|i| standard(layer, i)).collect();
    let mut seen = [false; 128];
    for a in v["value"].as_array().ok_or(FORMAT)? {
        let b = |name: &str| {
            a[name]
                .as_u64()
                .and_then(|n| u8::try_from(n).ok())
                .ok_or(FORMAT)
        };
        let id = a["original"].as_u64().ok_or(FORMAT)?;
        let i = (0..128)
            .find(|&i| original(i) as u64 == id)
            .ok_or(UNSUPPORTED)?;
        if id == 0 || seen[i] || a["index"].as_u64().unwrap_or(0) != 0 || i == 59 {
            return Err(UNSUPPORTED);
        }
        seen[i] = true;
        let binding = match a["type"].as_str().ok_or(FORMAT)? {
            "forbidden" => [0; 4],
            "combo" => [0, b("skey")?, b("key")?, b("key2")?],
            "ConfigUnknown" | "ConfigFunction" => {
                serde_json::from_value(a["value"].clone()).map_err(|_| UNSUPPORTED)?
            }
            "ConfigMouse" => [
                1,
                0,
                240 + MOUSE
                    .iter()
                    .position(|&k| a["key"] == k)
                    .ok_or(UNSUPPORTED)? as u8,
                0,
            ],
            "ConfigMT" => {
                let t = a["time"].as_u64().ok_or(FORMAT)?;
                if t % 10 != 0 || t > 1000 {
                    return Err(FORMAT);
                }
                [24, b("keyCode")?, b("keyCode2")?, (t / 10) as u8]
            }
            _ => return Err(UNSUPPORTED),
        };
        if !keyboard::safe_binding(binding, bindings[i]) || binding[0] == 9 {
            return Err(UNSUPPORTED);
        }
        bindings[i] = binding;
    }
    Ok(Preset {
        name: v["name"]
            .as_str()
            .unwrap_or("SyncHUB")
            .chars()
            .take(30)
            .collect(),
        date: "Импорт".into(),
        layer,
        bindings,
    })
}
pub(super) fn load(path: PathBuf, layer: u8) -> Result<Preset> {
    const LIMIT: u64 = 2 * 1024 * 1024;
    let mut input = Vec::new();
    fs::File::open(path)
        .map_err(|_| FORMAT)?
        .take(LIMIT + 1)
        .read_to_end(&mut input)
        .map_err(|_| FORMAT)?;
    if input.len() as u64 > LIMIT {
        return Err(FORMAT);
    }
    if input.iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'{') {
        return parse(&input, layer);
    }
    let mut raw = Vec::new();
    flate2::read::DeflateDecoder::new(input.as_slice())
        .take(LIMIT + 1)
        .read_to_end(&mut raw)
        .map_err(|_| FORMAT)?;
    if raw.len() as u64 > LIMIT {
        return Err(FORMAT);
    }
    parse(&raw, layer)
}
pub(super) fn encode(p: &Preset) -> Result<Vec<u8>> {
    let mut entries = vec![];
    for (i, &v) in p.bindings.iter().enumerate() {
        if standard(p.layer, i) == v {
            continue;
        }
        let mut item = match v {
            [0, 0, 0, 0] => json!({"type":"forbidden"}),
            [0, m, k, b] => json!({"type":"combo","skey":m,"key":k,"key2":b}),
            [1, 0, k @ 240..=244, 0] => json!({"type":"ConfigMouse","key":MOUSE[k as usize-240]}),
            [24, a, b, t] => json!({"type":"ConfigMT","keyCode":a,"keyCode2":b,"time":t as u16*10}),
            _ => json!({"type":"ConfigUnknown","value":v}),
        };
        item["original"] = original(i).into();
        item["index"] = 0.into();
        entries.push(item);
    }
    let doc = json!({"fn":p.layer>=3,"name":p.name,"deviceType":{"id":3057,"company":"Hator","displayName":"HTK3100UA","name":"yc3123_fl_k2507mxc_soc"},"value":entries,"configValuesForAllSonProfiles":[entries]});
    let bytes = serde_json::to_vec_pretty(&doc).map_err(|_| FORMAT)?;
    if parse(&bytes, p.layer)?.bindings != p.bindings {
        return Err(UNSUPPORTED);
    }
    Ok(bytes)
}
#[test]
fn format_roundtrip() {
    let mut p = Preset {
        layer: 0,
        bindings: (0..128).map(|i| standard(0, i)).collect(),
        date: String::new(),
        name: "Тест".into(),
    };
    p.bindings[65] = [0, 0, 104, 0];
    p.bindings[96] = [1, 0, 244, 0];
    p.bindings[102] = [0; 4];
    let bytes = encode(&p).unwrap();
    assert_eq!(parse(&bytes, 0).unwrap().bindings, p.bindings);
    assert!(parse(&bytes, 3).is_err());
    p.bindings[96] = [9, 0, 1, 0];
    assert!(encode(&p).is_err());
}
