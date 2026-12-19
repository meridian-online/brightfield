//! The organise sheet's body, inside the window's modal card: enriched join rows with match
//! percentage, cardinality, warning badges, and an `Inspect profile` action, plus an always-visible
//! inline `+ Add join` builder at the foot with live overlap sampling. Its state and keys are
//! [`crate::organise_joins`]'s.

use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing, Role};
use meridian_egui::{list_row, ListRow, MeridianUi as _, RowHeight};

use crate::design::{to_color32, Mode};
use crate::organise_joins::{Effect, Organise, OrganiseBuilder};
use crate::sources_browser_view::token;

/// **Draw the organise sheet's body into `ui`**, in the theme of `mode`, and answer what its keys
/// and clicks asked of the window this frame.
///
/// The keys are read before the sheet is drawn and taken out of the frame's input, so a `j`
/// moves the sheet's cursor and not the graph's behind it, and `Esc` closes the sheet rather
/// than a layer under it. A key with a modifier held is left in the input for the window, and
/// keys are left untouched while an inline builder ComboBox popup is open.
pub fn show(ui: &mut egui::Ui, sheet: &mut Organise, mode: Mode) -> Effect {
    let popup_open = egui::Popup::is_any_open(ui.ctx());
    if !popup_open {
        let effect = keys(ui, sheet);
        if effect != Effect::None {
            return effect;
        }
    }
    let sem = semantic(mode.is_dark());
    // A row is the click target, so the words on it are not selectable text that would take the
    // click from the row under them.
    ui.style_mut().interaction.selectable_labels = false;
    let t = ui.tokens();
    let mut clicked: Option<usize> = None;
    let mut action_effect = Effect::None;
    let mut inspect_buttons = Vec::with_capacity(sheet.rows.len());
    let mut add_button = None;

    if sheet.rows.is_empty() {
        ui.label(
            egui::RichText::new("No joins yet. Add one below.").color(to_color32(sem.text.muted)),
        );
    } else {
        let list_max_h = t.rows[2] * 8.0;
        let cursor = sheet.cursor.min(sheet.rows.len().saturating_sub(1));
        egui::ScrollArea::vertical()
            .id_salt("bf-organise-joins-rows")
            .max_height(list_max_h)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (at, row) in sheet.rows.iter().enumerate() {
                    let word = if row.kept { "kept" } else { "proposed" };
                    let mut inspect_clicked = false;
                    let mut inspect_rect = egui::Rect::NOTHING;
                    let drawn_row =
                        list_row(
                            ui,
                            ListRow::new(RowHeight::Grid).selected(at == cursor),
                            |ui, _| {
                                let (mark, ink) = if row.kept {
                                    ("\u{2611} ", sem.text.link)
                                } else {
                                    ("\u{2610} ", sem.text.secondary)
                                };
                                ui.label(
                                    egui::RichText::new(mark)
                                        .font(crate::protocol::mono_font())
                                        .color(to_color32(ink)),
                                );
                                ui.label(
                                    egui::RichText::new(&row.label)
                                        .font(crate::protocol::mono_font())
                                        .color(to_color32(sem.text.primary)),
                                );
                                ui.label(
                                    egui::RichText::new(word)
                                        .small()
                                        .color(to_color32(sem.text.muted)),
                                );
                                ui.label(
                                    egui::RichText::new(&row.cardinality)
                                        .small()
                                        .color(to_color32(sem.text.secondary)),
                                );
                                if let Some(pct) = &row.match_pct {
                                    ui.label(
                                        egui::RichText::new(pct)
                                            .small()
                                            .color(to_color32(sem.text.secondary)),
                                    );
                                }
                                if let Some(warn) = &row.warning {
                                    ui.label(egui::RichText::new("!").small().strong().color(
                                        to_color32(sem.role(Role::Warning).foreground.base),
                                    ))
                                    .on_hover_text(warn);
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let resp =
                                            ui.add(egui::Button::new("Inspect profile").small());
                                        inspect_rect = resp.rect;
                                        if resp.clicked() {
                                            inspect_clicked = true;
                                        }
                                    },
                                );
                            },
                        );
                    inspect_buttons.push(inspect_rect);
                    if inspect_clicked {
                        action_effect = sheet.inspect(at);
                    } else if drawn_row.clicked() {
                        clicked = Some(at);
                    }
                }
            });
    }

    if let Some(at) = clicked {
        sheet.toggle(at);
    }

    if let Some(builder) = sheet.builder.as_mut() {
        let dir = sheet.protocol_dir.as_deref();
        if let Some(d) = dir {
            builder.refresh_overlap(d);
        }
        ui.add_space(t.section_gap);
        ui.separator();
        ui.add_space(spacing::SPACE_1);
        let (added, add_rect) = draw_builder(ui, builder, dir, mode);
        add_button = Some(add_rect);
        if added != Effect::None && action_effect == Effect::None {
            action_effect = added;
        }
    }
    sheet.drawn.inspect_buttons = inspect_buttons;
    sheet.drawn.add_button = add_button;

    ui.add_space(t.section_gap);
    ui.label(
        egui::RichText::new("Space ticks or unticks the join under the cursor")
            .small()
            .color(to_color32(sem.text.muted)),
    );
    // The sheet answers `Space` itself when no builder popup is open, so egui's own focus is kept
    // off its rows, where `Space` would click one as well.
    if !popup_open && !egui::Popup::is_any_open(ui.ctx()) {
        if let Some(id) = ui.ctx().memory(egui::Memory::focused) {
            ui.ctx().memory_mut(|m| m.surrender_focus(id));
        }
    }
    action_effect
}

fn draw_builder(
    ui: &mut egui::Ui,
    builder: &mut OrganiseBuilder,
    dir: Option<&std::path::Path>,
    mode: Mode,
) -> (Effect, egui::Rect) {
    let sem = semantic(mode.is_dark());
    ui.label(
        egui::RichText::new("+ Add join")
            .strong()
            .color(to_color32(sem.text.primary)),
    );
    ui.add_space(spacing::SPACE_1);

    let mut effect = Effect::None;
    let mut add_rect = egui::Rect::NOTHING;
    let all_tables: Vec<String> = builder.tables.iter().map(|(t, _)| t.clone()).collect();
    let to_tables: Vec<String> = builder
        .to_table_choices()
        .into_iter()
        .map(str::to_string)
        .collect();
    let from_cols = builder.columns_for(&builder.from_table).to_vec();
    let to_cols = builder.columns_for(&builder.to_table).to_vec();

    let mut next_from_table = builder.from_table.clone();
    let mut next_from_col = builder.from_col.clone();
    let mut next_to_table = builder.to_table.clone();
    let mut next_to_col = builder.to_col.clone();

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = spacing::SPACE_1;
        egui::ComboBox::from_id_salt("bf-organise-from-table")
            .selected_text(&next_from_table)
            .show_ui(ui, |ui| {
                for t in &all_tables {
                    if chrome::selectable_row(ui, next_from_table == *t, t.as_str()).clicked() {
                        next_from_table.clone_from(t);
                    }
                }
            });
        ui.label(egui::RichText::new(".").color(to_color32(sem.text.muted)));
        egui::ComboBox::from_id_salt("bf-organise-from-col")
            .selected_text(&next_from_col)
            .show_ui(ui, |ui| {
                for c in &from_cols {
                    if chrome::selectable_row(ui, next_from_col == *c, c.as_str()).clicked() {
                        next_from_col.clone_from(c);
                    }
                }
            });
        ui.label(egui::RichText::new("\u{2192}").color(to_color32(sem.text.secondary)));
        egui::ComboBox::from_id_salt("bf-organise-to-table")
            .selected_text(&next_to_table)
            .show_ui(ui, |ui| {
                for t in &to_tables {
                    if chrome::selectable_row(ui, next_to_table == *t, t.as_str()).clicked() {
                        next_to_table.clone_from(t);
                    }
                }
            });
        ui.label(egui::RichText::new(".").color(to_color32(sem.text.muted)));
        egui::ComboBox::from_id_salt("bf-organise-to-col")
            .selected_text(&next_to_col)
            .show_ui(ui, |ui| {
                for c in &to_cols {
                    if chrome::selectable_row(ui, next_to_col == *c, c.as_str()).clicked() {
                        next_to_col.clone_from(c);
                    }
                }
            });
        if let Some(pct) = builder.overlap_pct {
            let ink = if pct >= 80.0 {
                sem.role(Role::Success).foreground.base
            } else if pct > 0.0 {
                sem.role(Role::Warning).foreground.base
            } else {
                sem.text.muted
            };
            let formatted = crate::model_pane::format_overlap_pct(pct, pct >= 100.0);
            ui.label(
                egui::RichText::new(format!("{formatted} overlap"))
                    .small()
                    .color(to_color32(ink)),
            );
        }
        let add_resp = ui.button("Add");
        add_rect = add_resp.rect;
        if add_resp.clicked() && builder.can_submit() {
            effect = builder.submit();
        }
    });

    let changed = next_from_table != builder.from_table
        || next_to_table != builder.to_table
        || next_from_col != builder.from_col
        || next_to_col != builder.to_col;
    if next_from_table != builder.from_table {
        builder.set_from_table(next_from_table);
    } else if next_to_table != builder.to_table {
        builder.set_to_table(next_to_table);
    } else {
        if next_from_col != builder.from_col {
            builder.set_from_col(next_from_col);
        }
        if next_to_col != builder.to_col {
            builder.set_to_col(next_to_col);
        }
    }
    if changed {
        if let Some(d) = dir {
            builder.refresh_overlap(d);
        }
        ui.ctx().request_repaint();
    }
    (effect, add_rect)
}

/// Answer the frame's keystrokes, in the order they were pressed, and take each one answered out
/// of the input. The first that asks something of the window ends the frame's keys.
fn keys(ui: &mut egui::Ui, sheet: &mut Organise) -> Effect {
    let pressed: Vec<(usize, &'static str)> = ui.input(|i| {
        i.events
            .iter()
            .enumerate()
            .filter_map(|(at, e)| match e {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.is_none() => token(*key).map(|t| (at, t)),
                _ => None,
            })
            .collect()
    });
    if pressed.is_empty() {
        return Effect::None;
    }
    let mut effect = Effect::None;
    let mut taken = Vec::new();
    for (at, keystroke) in pressed {
        taken.push(at);
        effect = sheet.press(keystroke);
        if effect != Effect::None {
            break;
        }
    }
    let mut index = 0;
    ui.input_mut(|i| {
        i.events.retain(|_| {
            let keep = !taken.contains(&index);
            index += 1;
            keep
        });
    });
    ui.ctx().request_repaint();
    effect
}
