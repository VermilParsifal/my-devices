use super::*;
use std::{os::windows::process::CommandExt, process::Command as Process};

#[derive(Default)]
pub(super) struct Transfer {
    pending: Option<Receiver<String>>,
    status: Option<String>,
}

impl Transfer {
    pub(super) fn buttons(&mut self, ui: &mut Ui) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(msg) => {
                    self.status = (!msg.is_empty()).then_some(msg);
                    self.pending = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ui.spinner();
                    return;
                }
                Err(_) => {
                    self.status = Some("Ошибка переноса".into());
                    self.pending = None;
                }
            }
        }
        for (label, import) in [("Экспорт", false), ("Импорт", true)] {
            if ui
                .add(egui::Button::new(label).min_size(vec2(86., 32.)))
                .clicked()
            {
                let (tx, rx) = std::sync::mpsc::channel();
                self.pending = Some(rx);
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let msg = run(import).unwrap_or_else(|e| e.to_string());
                    let _ = tx.send(msg);
                    ctx.request_repaint();
                });
                break;
            }
        }
        if let Some(msg) = &self.status {
            let modal =
                egui::Modal::new(egui::Id::unique("transfer-result")).show(ui.ctx(), |ui| {
                    ui.set_width(410.);
                    ui.heading("Перенос настроек");
                    ui.label(msg.as_str());
                    ui.button("Закрыть").clicked()
                });
            if modal.inner || modal.should_close() {
                self.status = None;
            }
        }
    }
}

fn run(import: bool) -> std::io::Result<String> {
    let script = concat!(
        "function Export-DeviceSettings {\n",
        include_str!("../../export-settings.ps1"),
        "\n}\n",
        include_str!("../../import-settings.ps1"),
        "\n",
        include_str!("transfer.ps1")
    );
    let exe = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_default())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let output = Process::new(exe)
        .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", script])
        .env(
            "MY_DEVICES_TRANSFER",
            if import { "import" } else { "export" },
        )
        .env(
            "MY_DEVICES_KIYO",
            if import {
                kiyo::current_path().unwrap_or_default()
            } else {
                String::new()
            },
        )
        .creation_flags(0x08000000)
        .output()?;
    Ok(if output.status.success() {
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    } else {
        format!(
            "Ошибка переноса · {}",
            String::from_utf8_lossy(&output.stderr)
                .chars()
                .take(300)
                .collect::<String>()
        )
    })
}
