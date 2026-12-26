//! NVIDIA App's local stdio MCP transport. Only explicitly bound commands
//! reach this worker. Failed calls are never retried or converted to keystrokes.
use crate::bindings::Direct;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

type Response = Result<Value, String>;
struct Relay {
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
        let mut relay = Self { child, rx, id: 0 };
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
                return Err(error["message"]
                    .as_str()
                    .unwrap_or("Ошибка MCP NVIDIA")
                    .into());
            }
            let result = &msg["result"];
            if result["isError"] == true {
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

pub fn execute(cmd: Direct) -> Result<String, String> {
    let mut relay = Relay::connect()?;
    let status = if status_field(cmd).is_some() {
        relay.call("nvapp_overlay_get_status", json!({}))?
    } else {
        Value::Null
    };
    let (tool, args) = plan(cmd, &status["structuredContent"])?;
    relay.call(tool, args).map(|result| message(&result))
}

#[cfg(test)]
mod tests {
    use super::*;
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
