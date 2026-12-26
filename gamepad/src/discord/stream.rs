use super::*;
use std::time::{Duration, Instant};

const GAME_BUTTON: &str = "activity-panel-go-live";

fn same_name(a: &str, b: &str) -> bool {
    !a.trim().is_empty() && a.trim().to_lowercase() == b.trim().to_lowercase()
}

fn game_matches(title: &str, game: Option<&str>, label: &str) -> bool {
    let lower = label.trim().to_lowercase();
    ![
        "экран ",
        "screen ",
        "monitor ",
        "монитор ",
        "desktop",
        "рабочий стол",
    ]
    .iter()
    .any(|s| lower.starts_with(s))
        && (same_name(title, label) || game.is_some_and(|name| same_name(name, label)))
}

fn game_button(
    uia: &IUIAutomation,
    root: &IUIAutomationElement,
) -> Option<(IUIAutomationElement, String)> {
    unsafe {
        let condition = uia
            .CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(GAME_BUTTON))
            .ok()?;
        let button = root.FindFirst(TreeScope_Descendants, &condition).ok()?;
        let walker = uia.RawViewWalker().ok()?;
        let mut node = button.clone();
        let mut candidates = Vec::new();
        // Only read text in the activity strip immediately preceding Go Live.
        for _ in 0..4 {
            let Ok(prev) = walker.GetPreviousSiblingElement(&node) else {
                break;
            };
            node = prev;
            if node.CurrentControlType().ok()? == UIA_TextControlTypeId {
                candidates.push(node.CurrentName().ok()?.to_string());
            } else if node.CurrentAutomationId().ok()?.to_string() != "activity-panel-clips" {
                break;
            }
        }
        let foreground = GetForegroundWindow();
        if foreground.is_null() || actions::is_discord_window(foreground) || candidates.is_empty() {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(foreground, &mut pid);
        let mut text = [0; 512];
        let n = GetWindowTextW(foreground, text.as_mut_ptr(), text.len() as i32) as usize;
        let title = String::from_utf16_lossy(&text[..n]);
        let game = if candidates
            .iter()
            .any(|name| game_matches(&title, None, name))
        {
            None
        } else {
            crate::nvidia::foreground_game(pid)
        };
        let name = candidates
            .into_iter()
            .find(|s| game_matches(&title, game.as_deref(), s))?;
        if GetForegroundWindow() != foreground {
            return None;
        }
        Some((button, name))
    }
}

// Restrict confirmation to a new Discord UI containing the exact application
// name and an unambiguous Go Live button. Never select a screen or press Enter.
fn confirm(
    uia: &IUIAutomation,
    root: &IUIAutomationElement,
    game: &str,
) -> Option<IUIAutomationInvokePattern> {
    unsafe {
        let buttons = uia
            .CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_ButtonControlTypeId.0),
            )
            .ok()?;
        let nodes = root.FindAll(TreeScope_Descendants, &buttons).ok()?;
        let walker = uia.RawViewWalker().ok()?;
        let source = uia
            .CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(game))
            .ok()?;
        let mut matched = None;
        for i in 0..nodes.Length().ok()? {
            let b = nodes.GetElement(i).ok()?;
            if !matches!(
                b.CurrentName()
                    .ok()?
                    .to_string()
                    .trim()
                    .to_lowercase()
                    .as_str(),
                "go live"
                    | "начать стрим"
                    | "начать трансляцию"
                    | "выйти в эфир"
                    | "начать показ"
                    | "начать демонстрацию"
                    | "начать показ экрана"
            ) {
                continue;
            }
            if b.CurrentAutomationId().ok()?.to_string() == GAME_BUTTON
                || !b.CurrentIsEnabled().ok()?.as_bool()
            {
                continue;
            }
            let mut parent = b.clone();
            for _ in 0..5 {
                let Ok(group) = walker.GetParentElement(&parent) else {
                    break;
                };
                if uia.CompareElements(root, &group).ok()?.as_bool() {
                    break;
                }
                parent = group;
                if parent.FindFirst(TreeScope_Descendants, &source).is_err() {
                    continue;
                }
                if parent
                    .FindFirst(
                        TreeScope_Descendants,
                        &uia.CreatePropertyCondition(
                            UIA_AutomationIdPropertyId,
                            &VARIANT::from(GAME_BUTTON),
                        )
                        .ok()?,
                    )
                    .is_ok()
                {
                    break;
                }
                if matched.is_some() {
                    return None;
                }
                matched = Some(b.GetCurrentPatternAs(UIA_InvokePatternId).ok()?);
                break;
            }
        }
        matched
    }
}

fn active(pattern: &IUIAutomationTogglePattern) -> Result<bool, String> {
    match unsafe { pattern.CurrentToggleState() } {
        Ok(s) if s == ToggleState_On => Ok(true),
        Ok(s) if s == ToggleState_Off => Ok(false),
        _ => Err("Не удалось проверить статус трансляции".into()),
    }
}

fn focus(window: HWND) {
    unsafe {
        if IsIconic(window.0) != 0 {
            ShowWindowAsync(window.0, SW_RESTORE);
        }
        SetForegroundWindow(window.0);
    }
}

fn stop_label(name: &str) -> bool {
    matches!(
        name.trim().to_lowercase().as_str(),
        "прекратить стрим"
            | "остановить стрим"
            | "завершить трансляцию"
            | "остановить демонстрацию"
            | "stop streaming"
            | "stop sharing"
            | "end stream"
    )
}

// rtc-stream opens the stream menu when broadcasting. Prefer the activity
// panel action and never target the neighbouring "stop watching" item.
pub(super) fn stop_button(
    uia: &IUIAutomation,
    root: &IUIAutomationElement,
) -> Option<IUIAutomationInvokePattern> {
    unsafe {
        let condition = uia
            .CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(GAME_BUTTON))
            .ok()?;
        if let Ok(button) = root.FindFirst(TreeScope_Descendants, &condition) {
            if stop_label(&button.CurrentName().ok()?.to_string())
                && button.CurrentIsEnabled().ok()?.as_bool()
            {
                if let Ok(invoke) = button.GetCurrentPatternAs(UIA_InvokePatternId) {
                    return Some(invoke);
                }
            }
        }
        let all = uia.CreateTrueCondition().ok()?;
        let nodes = root.FindAll(TreeScope_Descendants, &all).ok()?;
        for i in 0..nodes.Length().ok()? {
            let Ok(node) = nodes.GetElement(i) else {
                continue;
            };
            if !node
                .CurrentControlType()
                .is_ok_and(|t| t == UIA_ButtonControlTypeId || t == UIA_MenuItemControlTypeId)
            {
                continue;
            }
            if node.CurrentName().is_ok_and(|n| stop_label(&n.to_string()))
                && node.CurrentIsEnabled().is_ok_and(|v| v.as_bool())
            {
                if let Ok(invoke) = node.GetCurrentPatternAs(UIA_InvokePatternId) {
                    return Some(invoke);
                }
            }
        }
    }
    None
}

fn stop(
    uia: &IUIAutomation,
    window: HWND,
    pattern: &IUIAutomationTogglePattern,
) -> Result<&'static str, String> {
    unsafe {
        let root = uia.ElementFromHandle(window).map_err(|e| e.to_string())?;
        let mut target = stop_button(uia, &root);
        if target.is_none() && active(pattern)? {
            pattern.Toggle().map_err(|e| e.to_string())?;
            for _ in 0..8 {
                std::thread::sleep(Duration::from_millis(90));
                target = stop_button(uia, &root);
                if target.is_some() {
                    break;
                }
            }
        }
        if active(pattern)? {
            let action = target.ok_or("Не нашёл кнопку остановки своей трансляции")?;
            action.Invoke().map_err(|e| e.to_string())?;
        }
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(120));
            if let Ok((_, _, false)) = control(uia, Discord::SmartShare) {
                return Ok("Демонстрация остановлена");
            }
        }
        Err("Discord не подтвердил остановку демонстрации".into())
    }
}
pub(super) fn toggle(
    uia: &IUIAutomation,
    window: HWND,
    pattern: IUIAutomationTogglePattern,
    on: bool,
    shared: &Arc<SharedState>,
) -> Result<&'static str, String> {
    unsafe {
        if on {
            shared.picker.store(0, Ordering::Release);
            return stop(uia, window, &pattern);
        }
        let root = uia.ElementFromHandle(window).map_err(|e| e.to_string())?;
        let target = game_button(uia, &root);
        if active(&pattern)? {
            return Ok("Показ уже начался");
        }
        if let Some((button, name)) = target {
            let game_window = GetForegroundWindow();
            let invoke: IUIAutomationInvokePattern = button
                .GetCurrentPatternAs(UIA_InvokePatternId)
                .map_err(|e| e.to_string())?;
            if confirm(uia, &root, &name).is_some() {
                return Err("Закрой предыдущий диалог Discord".into());
            }
            if GetForegroundWindow() != game_window {
                return Err("Активное окно сменилось".into());
            }
            invoke.Invoke().map_err(|e| e.to_string())?;
            for _ in 0..10 {
                std::thread::sleep(Duration::from_millis(100));
                if matches!(active(&pattern), Ok(true)) {
                    return Ok("Показ игры начат");
                }
                let current = GetForegroundWindow();
                if current != game_window && current != window.0 {
                    let mut pid = 0;
                    GetWindowThreadProcessId(window.0, &mut pid);
                    if pid != 0 && super::belongs_to(current, pid as usize) {
                        start_picker(shared, window);
                        return Ok("Правый стик — курсор, A — выбрать, B — отменить");
                    }
                    return Err("Подтверди показ в Discord".into());
                }
                if let Some(go) = confirm(uia, &root, &name) {
                    go.Invoke().map_err(|e| e.to_string())?;
                    return Ok("Запрошен показ игры");
                }
            }
            focus(window);
        } else {
            focus(window);
            pattern.Toggle().map_err(|e| e.to_string())?;
        }

        start_picker(shared, window);
        Ok("Правый стик — курсор, A — выбрать, B — отменить")
    }
}

fn start_picker(shared: &Arc<SharedState>, window: HWND) {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(window.0, &mut pid);
    }
    if pid == 0 {
        return;
    }
    let state = shared.clone();
    let _ = std::thread::Builder::new()
        .name("discord-picker".into())
        .spawn(move || {
            for _ in 0..60 {
                if state.quit.load(Ordering::Relaxed) || state.paused.load(Ordering::Relaxed) {
                    return;
                }
                let foreground = unsafe { GetForegroundWindow() };
                if super::belongs_to(foreground, pid as usize) {
                    unsafe {
                        let mut rect = std::mem::zeroed();
                        if GetWindowRect(foreground, &mut rect) != 0 {
                            SetCursorPos(
                                (rect.left + rect.right) / 2,
                                (rect.top + rect.bottom) / 2,
                            );
                        }
                    }
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            if !super::belongs_to(unsafe { GetForegroundWindow() }, pid as usize)
                || state.live_telemetry().0.is_none()
            {
                return;
            }
            let until = Instant::now() + Duration::from_secs(90);
            state.picker.store(pid as usize, Ordering::Release);
            let _ = with_automation(|uia| {
                while Instant::now() < until
                    && !state.quit.load(Ordering::Relaxed)
                    && state.picker.load(Ordering::Acquire) == pid as usize
                {
                    std::thread::sleep(Duration::from_millis(300));
                    if let Ok((hwnd, _, true)) = control(uia, Discord::SmartShare) {
                        // Phoenix can mark the picker as expanded before sharing.
                        if let Ok(root) = unsafe { uia.ElementFromHandle(hwnd) } {
                            if stop_button(uia, &root).is_some() {
                                break;
                            }
                        }
                    }
                }
                Ok(())
            });
            let _ =
                state
                    .picker
                    .compare_exchange(pid as usize, 0, Ordering::AcqRel, Ordering::Relaxed);
        });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stop_own_stream_only() {
        assert!(stop_label("Прекратить стрим"));
        assert!(stop_label("Stop Streaming"));
        assert!(!stop_label("Прекратить просмотр — участник"));
        assert!(!stop_label("Изменить источник"));
    }
    #[test]
    fn match_only_the_foreground_game() {
        assert!(game_matches("Dota 2", None, "DOTA 2"));
        assert!(game_matches("Game - Vulkan", Some("Game"), "Game"));
        assert!(!game_matches("Game launcher", None, "Game"));
        assert!(!game_matches("Экран 1", Some("Экран 1"), "Экран 1"));
        assert!(!game_matches("", None, ""));
    }
}
