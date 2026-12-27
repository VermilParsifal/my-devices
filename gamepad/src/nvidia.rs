//! NVIDIA App's local stdio MCP transport. Only explicitly bound commands
//! reach this worker. Only an explicit rate rejection admits hotkey fallback.
use crate::bindings::{Direct, Nvidia};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

type Response = Result<Value, String>;
struct Relay {
    limited: Option<Duration>,
    child: Child,
    rx: mpsc::Receiver<Value>,
    id: u32,
}
impl Drop for Relay {
    fn drop(&mut self) {
        self.child.stdin.take();
        // Only our own short-lived stdio relay, never NVIDIA's main server.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Relay {
    fn connect() -> Result<Self, String> {
        let mut child = Command::new(
            r"C:\Program Files\NVIDIA Corporation\NVIDIA App\McpServer\NvAppMcpServer.exe",
        )
        .creation_flags(crate::drivers::CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Не удалось запустить MCP NVIDIA App · {e}"))?;
        let output = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        let mut relay = Self {
            child,
            rx,
            id: 0,
            limited: None,
        };
        std::thread::Builder::new()
            .name("nvidia-replies".into())
            .spawn(move || {
                for line in BufReader::new(output).lines().map_while(Result::ok) {
                    if let Ok(value) = serde_json::from_str(&line) {
                        if tx.send(value).is_err() {
                            break;
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let init=relay.request("initialize",json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"my-devices","version":"0.1.0"}}))?;
        if init["serverInfo"]["name"] != "nvidia-app" {
            return Err("Неизвестный сервер NVIDIA".into());
        }
        relay.write(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
        Ok(relay)
    }
    fn write(&mut self, msg: Value) -> Result<(), String> {
        writeln!(self.child.stdin.as_mut().unwrap(), "{msg}").map_err(|e| e.to_string())
    }
    fn request(&mut self, method: &str, params: Value) -> Response {
        self.id += 1;
        self.write(json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params}))?;
        let deadline = std::time::Instant::now() + Duration::from_secs(6);
        loop {
            let msg = self
                .rx
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .map_err(|_| "Нет ответа NVIDIA App. Проверь доступ MCP и оверлей.".to_string())?;
            if msg["id"] != self.id {
                continue;
            }
            if let Some(error) = msg.get("error") {
                self.limited = rate_limit(error);
                return Err(error["message"]
                    .as_str()
                    .unwrap_or("Ошибка MCP NVIDIA")
                    .into());
            }
            let result = &msg["result"];
            if result["isError"] == true {
                self.limited = rate_limit(result);
                return Err(message(result));
            }
            return Ok(result.clone());
        }
    }
    fn call(&mut self, name: &str, args: Value) -> Response {
        self.request("tools/call", json!({"name":name,"arguments":args}))
    }
}

fn message(result: &Value) -> String {
    result["content"][0]["text"]
        .as_str()
        .unwrap_or("NVIDIA App не вернул описание результата")
        .to_owned()
}

fn status_field(cmd: Direct) -> Option<&'static str> {
    match cmd {
        Direct::Record => Some("recordingActive"),
        Direct::Replay => Some("instantReplayEnabled"),
        Direct::Stats => Some("statsOverlayEnabled"),
        Direct::Highlights => Some("highlightsEnabled"),
        _ => None,
    }
}

fn plan(cmd: Direct, status: &Value) -> Result<(&'static str, Value), String> {
    let mut args = json!({"action":cmd.code()});
    if let Some(field) = status_field(cmd) {
        let current = status[field]
            .as_bool()
            .ok_or_else(|| format!("NVIDIA не вернула состояние {field}"))?;
        if cmd == Direct::Stats {
            return Ok(("nvapp_overlay_configure_stats", json!({"enable":!current})));
        }
        args["enable"] = json!(!current);
    } else if matches!(
        cmd,
        Direct::Start | Direct::Stop | Direct::ReplayOn | Direct::ReplayOff
    ) {
        args["enable"] = json!(matches!(cmd, Direct::Start | Direct::ReplayOn));
    }
    Ok(("nvapp_overlay_capture", args))
}

pub(crate) fn foreground_game(pid: u32) -> Option<String> {
    let mut relay = Relay::connect().ok()?;
    let reply = relay
        .call("nvapp_overlay_get_current_game_info", json!({}))
        .ok()?;
    let game = &reply["structuredContent"];
    if pid == 0 || game["running"] != true || game["processId"] != pid {
        return None;
    }
    game["gameName"].as_str().map(str::to_owned)
}

fn rate_limit(error: &Value) -> Option<Duration> {
    let text = error
        .to_string()
        .to_ascii_lowercase()
        .replace(['_', '-'], " ");
    if !["rate limit", "too many requests", "ratelimit"]
        .iter()
        .any(|s| text.contains(s))
        && ![&error["code"], &error["status"], &error["data"]["status"]]
            .iter()
            .any(|v| v.as_i64() == Some(429))
    {
        return None;
    }
    // Honor only a stated retry interval. With no interval, try MCP again on the next press.
    let delay = [
        "retryafterseconds",
        "retry after seconds",
        "retryafter",
        "retry after",
        "retry in",
        "try again in",
    ]
    .iter()
    .find_map(|key| {
        let suffix = text.split_once(key)?.1;
        let rest = suffix
            .strip_prefix("ms")
            .unwrap_or(suffix)
            .trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        let n = rest[..end].parse::<u64>().ok()?;
        let unit = rest[end..].trim_start();
        Some(if suffix.starts_with("ms") || unit.starts_with("ms") {
            Duration::from_millis(n)
        } else {
            Duration::from_secs(n)
        })
    });
    Some(delay.unwrap_or_default())
}

pub(crate) fn fallback(cmd: Direct) -> Option<Nvidia> {
    Some(match cmd {
        Direct::Record => Nvidia::Record,
        Direct::SaveReplay => Nvidia::SaveReplay,
        Direct::Replay => Nvidia::Replay,
        Direct::Screenshot => Nvidia::Screenshot,
        Direct::Stats => Nvidia::Stats,
        // A toggle can do the opposite of an explicit start/stop.
        _ => return None,
    })
}
fn send_fallback(cmd: Direct) -> Result<String, String> {
    let key = fallback(cmd).ok_or("Лимит NVIDIA. Для этой команды нет равнозначного сочетания.")?;
    let keys = crate::config::nvidia_keys(key)
        .ok_or("Лимит NVIDIA. Сочетание отключено или недоступно.")?;
    crate::actions::send_hotkey(&keys)?;
    Ok(format!("Лимит NVIDIA · отправлено {keys}"))
}

#[derive(Default)]
pub(crate) struct Worker {
    status: Option<(Instant, Value)>,
    retry_at: Option<Instant>,
}
impl Worker {
    pub fn execute(&mut self, cmd: Direct) -> Result<String, String> {
        self.route(
            cmd,
            |worker| {
                let mut relay = match Relay::connect() {
                    Ok(r) => r,
                    Err(e) => return (Err(e), None),
                };
                let result = worker.direct(cmd, |name, args| relay.call(name, args));
                (result, relay.limited)
            },
            send_fallback,
        )
    }
    fn route(
        &mut self,
        cmd: Direct,
        attempt: impl FnOnce(&mut Self) -> (Result<String, String>, Option<Duration>),
        hotkey: impl FnOnce(Direct) -> Result<String, String>,
    ) -> Result<String, String> {
        if self.retry_at.is_some_and(|t| Instant::now() < t) {
            return hotkey(cmd);
        }
        self.retry_at = None;
        let (result, limited) = attempt(self);
        if result.is_err() {
            self.status = None;
            if let Some(delay) = limited {
                self.retry_at = Instant::now().checked_add(delay);
                return hotkey(cmd);
            }
        }
        result
    }
    fn direct(
        &mut self,
        cmd: Direct,
        mut call: impl FnMut(&str, Value) -> Response,
    ) -> Result<String, String> {
        // Limit staleness when the user also controls the overlay outside this app.
        let mut status = self
            .status
            .take()
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(4));
        if let Some(field) = status_field(cmd) {
            if status
                .as_ref()
                .and_then(|(_, s)| s[field].as_bool())
                .is_none()
            {
                let reply = call("nvapp_overlay_get_status", json!({}))?;
                status = Some((Instant::now(), reply["structuredContent"].clone()));
            }
        }
        let (tool, args) = plan(cmd, status.as_ref().map_or(&Value::Null, |(_, s)| s))?;
        let enable = args["enable"].as_bool();
        let reply = call(tool, args)?;
        let field = match cmd {
            Direct::Start | Direct::Stop => status_field(Direct::Record),
            Direct::ReplayOn | Direct::ReplayOff => status_field(Direct::Replay),
            _ => status_field(cmd),
        };
        if let (Some(field), Some(value)) = (field, enable) {
            let (_, state) = status.get_or_insert_with(|| (Instant::now(), json!({})));
            state[field] = json!(reply["structuredContent"][field].as_bool().unwrap_or(value));
        }
        self.status = status;
        Ok(message(&reply))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejected_press_and_following_press_each_send_one_shortcut() {
        let mut worker = Worker::default();
        let mut sent = Vec::new();
        let mut shortcut = |cmd| {
            sent.push(cmd);
            Ok(String::new())
        };
        worker
            .route(
                Direct::Record,
                |_| (Err("rate limit".into()), Some(Duration::from_secs(45))),
                &mut shortcut,
            )
            .unwrap();
        worker
            .route(
                Direct::Stats,
                |_| panic!("must respect retry interval"),
                &mut shortcut,
            )
            .unwrap();
        worker.retry_at = Some(Instant::now());
        assert!(worker
            .route(
                Direct::Stats,
                |_| (Err("timeout".into()), None),
                &mut shortcut
            )
            .is_err());
        assert_eq!(sent, [Direct::Record, Direct::Stats]);
    }
    #[test]
    fn paired_toggles_share_a_snapshot_and_expire() {
        let mut worker = Worker::default();
        let mut calls = vec![];
        for cmd in [Direct::Record, Direct::Stats, Direct::Record] {
            worker.direct(cmd, |name, args| {
                calls.push((name.to_owned(), args));
                Ok(if name == "nvapp_overlay_get_status" {
                    json!({"structuredContent":{"recordingActive":false,"statsOverlayEnabled":true}})
                } else {
                    json!({})
                })
            }).unwrap();
        }
        assert_eq!(calls.len(), 4);
        assert_eq!(calls[1].1["enable"], true);
        assert_eq!(calls[2].1["enable"], false);
        assert_eq!(calls[3].1["enable"], false);
        worker.status.as_mut().unwrap().0 -= Duration::from_secs(5);
        assert!(worker
            .direct(Direct::Record, |name, _| {
                assert_eq!(name, "nvapp_overlay_get_status");
                Err("timeout".into())
            })
            .is_err());
        assert!(worker.status.is_none());
    }
    #[test]
    fn fallback_only_for_explicit_limits_and_equivalent_keys() {
        assert_eq!(
            rate_limit(&json!({"message":"Rate limit exceeded","data":{"retryAfter":45}})),
            Some(Duration::from_secs(45))
        );
        assert_eq!(
            rate_limit(&json!({"content":[{"text":"Too many requests. Retry after 3s"}]})),
            Some(Duration::from_secs(3))
        );
        assert_eq!(rate_limit(&json!({"code":429})), Some(Duration::ZERO));
        assert_eq!(rate_limit(&json!({"message":"Timeout"})), None);
        assert_eq!(fallback(Direct::Stats), Some(Nvidia::Stats));
        assert_eq!(fallback(Direct::Record), Some(Nvidia::Record));
        for cmd in [
            Direct::Start,
            Direct::Stop,
            Direct::ReplayOn,
            Direct::ReplayOff,
            Direct::Highlights,
        ] {
            assert!(fallback(cmd).is_none());
        }
    }
    #[test]
    #[ignore = "requires NVIDIA App registry shortcuts, never presses any keys"]
    fn live_shortcuts() {
        for cmd in [
            Direct::Record,
            Direct::SaveReplay,
            Direct::Replay,
            Direct::Stats,
            Direct::Screenshot,
        ] {
            let keys = crate::config::nvidia_keys(fallback(cmd).unwrap()).unwrap();
            crate::actions::parse_hotkey(&keys).unwrap();
            println!("{cmd:?} {keys}");
        }
    }
    #[test]
    fn direct_commands_use_only_the_requested_action() {
        for (cmd, action) in [
            (Direct::SaveReplay, "save_instant_replay"),
            (Direct::Screenshot, "capture_screenshot"),
        ] {
            assert_eq!(
                plan(cmd, &Value::Null).unwrap(),
                ("nvapp_overlay_capture", json!({"action":action}))
            );
        }
        assert!(plan(Direct::Record, &Value::Null).is_err());
        assert_eq!(
            plan(Direct::Record, &json!({"recordingActive":true}))
                .unwrap()
                .1,
            json!({"action":"toggle_recording","enable":false})
        );
        assert_eq!(
            plan(Direct::Stats, &json!({"statsOverlayEnabled":false})).unwrap(),
            ("nvapp_overlay_configure_stats", json!({"enable":true}))
        );
    }
    #[test]
    #[ignore = "requires NVIDIA App MCP and Overlay"]
    fn live_read_only() {
        let mut relay = Relay::connect().unwrap();
        let tools = relay.request("tools/list", json!({})).unwrap();
        for name in [
            "nvapp_overlay_get_status",
            "nvapp_overlay_capture",
            "nvapp_overlay_configure_stats",
        ] {
            assert!(tools["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tool| tool["name"] == name));
        }
        let snapshot = relay.call("nvapp_overlay_get_status", json!({})).unwrap();
        for cmd in [
            Direct::Record,
            Direct::Replay,
            Direct::Stats,
            Direct::Highlights,
        ] {
            plan(cmd, &snapshot["structuredContent"]).unwrap();
        }
    }
}
