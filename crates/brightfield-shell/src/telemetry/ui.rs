//! Front-door opt-in card and shared copy for Brightfield usage telemetry.
//!
//! Renders a non-blocking card on the front door with two equal-weight,
//! unfilled buttons (**Send usage** and **Don't send**) and a **See what's
//! sent** link, styled with Meridian design tokens.

use brightfield_workbench::chrome;
use meridian_design::{radius, spacing};

/// Heading of the front-door opt-in card.
pub const CARD_HEADING: &str = "Help shape Brightfield";

/// Body copy shown on both the front-door card and the Preferences Usage section.
pub const CARD_BODY: &str = "Send Meridian what you do here, such as which stages you use and \
    whether a chart got made, under a random ID for this Mac that isn't tied to you. Never your \
    files, column names, data, or precise location (only your Mac's region setting). Nothing is \
    sent unless you choose Send usage.";

/// Label of the opt-in button.
pub const SEND_USAGE_LABEL: &str = "Send usage";

/// Label of the opt-out / decline button.
pub const DONT_SEND_LABEL: &str = "Don't send";

/// Label of the public documentation link.
pub const SEE_WHATS_SENT_LABEL: &str = "See what's sent \u{203A}";

/// Label of the button that opens `telemetry.log`.
pub const OPEN_LOG_LABEL: &str = "Open usage log";

/// Copy shown in Preferences when a managed preference forces telemetry off.
pub const MANAGED_OFF_NOTE: &str = "Managed by your organisation: usage sending is kept off.";

/// Fixed size shared by both equal-weight consent buttons.
pub const CONSENT_BUTTON_SIZE: egui::Vec2 = egui::vec2(108.0, 26.0);

/// Action chosen on the front-door telemetry card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TelemetryCardAction {
    SendUsage,
    DontSend,
    SeeWhatsSent,
}

/// Action and button rectangles reported by [`front_door_card`].
#[derive(Debug, Clone, Copy)]
pub struct TelemetryCardLayout {
    pub action: Option<TelemetryCardAction>,
    pub send_rect: egui::Rect,
    pub dont_send_rect: egui::Rect,
}

/// Draw an equal-weight, unfilled consent button of [`CONSENT_BUTTON_SIZE`].
pub(crate) fn equal_consent_button(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
    selected: bool,
) -> egui::Response {
    let sem = meridian_design::semantic(ui.visuals().dark_mode);
    let stroke = if selected {
        egui::Stroke::new(1.5, chrome::colour(sem.borders.strong))
    } else {
        egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle))
    };
    let button = egui::Button::new(label)
        .min_size(CONSENT_BUTTON_SIZE)
        .fill(egui::Color32::TRANSPARENT)
        .stroke(stroke);
    ui.add_enabled(enabled, button)
}

/// Draw the non-blocking opt-in card inside the front door's centred column.
pub fn front_door_card(ui: &mut egui::Ui, width: f32) -> TelemetryCardLayout {
    let sem = meridian_design::semantic(ui.visuals().dark_mode);
    let mut action = None;
    let mut send_rect = egui::Rect::NOTHING;
    let mut dont_send_rect = egui::Rect::NOTHING;

    let frame = egui::Frame::new()
        .fill(chrome::colour(sem.surfaces.raised))
        .stroke(egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)))
        .corner_radius(egui::CornerRadius::same(radius::CONTROL as u8))
        .inner_margin(egui::Margin::symmetric(14, 12));

    frame.show(ui, |ui| {
        ui.set_width((width - 28.0).max(200.0));
        ui.label(
            egui::RichText::new(CARD_HEADING)
                .strong()
                .color(chrome::colour(sem.text.primary)),
        );
        ui.add_space(spacing::SPACE_2);
        ui.label(egui::RichText::new(CARD_BODY).color(chrome::colour(sem.text.secondary)));
        ui.add_space(spacing::SPACE_3);
        ui.horizontal(|ui| {
            let send = equal_consent_button(ui, SEND_USAGE_LABEL, true, false);
            send_rect = send.rect;
            if send.clicked() {
                action = Some(TelemetryCardAction::SendUsage);
            }
            ui.add_space(spacing::SPACE_2);
            let dont = equal_consent_button(ui, DONT_SEND_LABEL, true, false);
            dont_send_rect = dont.rect;
            if dont.clicked() {
                action = Some(TelemetryCardAction::DontSend);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let link = ui.add(
                    egui::Button::new(
                        egui::RichText::new(SEE_WHATS_SENT_LABEL)
                            .color(chrome::colour(sem.text.secondary)),
                    )
                    .frame(false),
                );
                if link.clicked() {
                    action = Some(TelemetryCardAction::SeeWhatsSent);
                }
            });
        });
    });

    TelemetryCardLayout {
        action,
        send_rect,
        dont_send_rect,
    }
}
