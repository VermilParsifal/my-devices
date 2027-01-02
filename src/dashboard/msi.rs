use super::*;
use gamepad::MsiState;

pub(super) fn card(ui: &mut Ui) {
    panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let state = gamepad::msi_state();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("MSI FORCE GC30 V2").size(19.).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| match state {
                MsiState::Active => status_label(ui, "Недавний ввод", READY),
                MsiState::Receiver => status_label(ui, "Приёмник · нет активности", MUTED),
                MsiState::Absent => status_label(ui, "Приёмник не найден", MUTED),
            });
        });
        ui.separator();
        let w = ui.available_width();
        let scale = (w / 480.).min(1.08);
        let (rect, _) = ui.allocate_exact_size(vec2(w, 374. * scale), Sense::hover());
        if ui.is_rect_visible(rect) {
            let input = gamepad::msi_input();
            if input.is_some() {
                ui.ctx().request_repaint_after(Duration::from_millis(16));
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            }
            gamepad::draw_gc30(ui.painter(), rect, input);
            if state != MsiState::Absent && input.is_none() {
                ui.colored_label(
                    SUN,
                    "Проверка ввода недоступна. Выбери стандартный режим XInput.",
                );
            }
        }
        ui.vertical_centered(|ui| {
            ui.colored_label(
                MUTED,
                "2,4 ГГц  ·  Приёмник не сообщает заряд и состояние зарядки",
            );
        });
    });
}

#[test]
fn gc30_card_fits_dashboard() {
    for width in [440., 720., 1080.] {
        let ctx = Context::default();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 480.))),
                ..Default::default()
            },
            |ui| {
                card(ui);
                assert!(ui.min_rect().width() <= width + 1.);
            },
        );
        output.textures_delta.clear();
    }
}
