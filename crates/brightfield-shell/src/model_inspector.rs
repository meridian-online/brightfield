//! The model pane's inspector: what the analyst selected on the diagram or the list, and what can
//! be done with it.
//!
//! For a join it shows the keys and cardinality, the grade, each piece of evidence, how much of
//! the data that evidence was measured on, and a sample of the joined rows read from the
//! Protocol's database. For a table it shows the role, each column with its FineType type and how
//! many of its values failed to cast, the tables folded into it, and the first of the failed
//! values with the row each came from.
//!
//! Its buttons do nothing themselves: each one is a [`ModelAction`] the pane dispatches, so a
//! click, a test and a key reach the same change. An action that needs a choice first, such as
//! the table to fold into, opens a [`ModelPicker`] under the buttons, and the picker's answer is
//! the edit itself, as [`ModelAction::Edit`].

use std::path::{Path, PathBuf};

use brightfield_engine::semantic::SchemaCatalogue;
use brightfield_ossie::{
    CombinationKind, Dataset, DecidedBy, Edit, Grade, Model, Role, Verified, LINEAGE,
};
use brightfield_protocol::silver::has_silver;
use brightfield_render::model_scene::Selection;
use brightfield_workbench::chrome;
use meridian_design::{control, semantic, spacing};

use crate::design::Mode;
use crate::protocol::{mono_font, ui_font};

/// How many joined rows the preview samples, and how many failed values a table lists.
pub const PREVIEW_ROWS: usize = 20;

/// The width of the inspector, beside the view it inspects.
pub const INSPECTOR_WIDTH: f32 = 360.0;

/// The folder inside the Protocol that holds the snapshots opened in the grid.
pub(crate) const GRID_DIR: &str = ".grid";

/// The roles in the order the role picker lists them.
pub const ROLES: [Role; 6] = [
    Role::Entity,
    Role::Event,
    Role::Reference,
    Role::Bridge,
    Role::Snapshot,
    Role::Unclear,
];

/// One thing the inspector offers to do to the model or with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelAction {
    /// Keep a possible join as the analyst's.
    Keep(String),
    /// Drop a join.
    Drop(String),
    /// Change a join's key columns.
    ChangeKeys(String),
    /// Show the Ossie file.
    ShowInFile,
    /// Give a table another role.
    ChangeRole { dataset: String, role: Role },
    /// Fold a table into another.
    FoldInto(String),
    /// Unfold a table from the one it is folded into.
    Unfold(String),
    /// Split a combined table back into the tables it was made from.
    Split(String),
    /// Leave a table out of the model.
    LeaveOut(String),
    /// Bring a table left out of the model back into it.
    Include(String),
    /// Give one of a table's columns another type.
    RetypeColumn(String),
    /// Add a join from a table to another.
    AddJoin(String),
    /// Choose a table's role from a picker, as the keyboard does; the inspector's own role picker
    /// answers [`ModelAction::ChangeRole`] directly.
    PickRole(String),
    /// Open the selection's rows in the grid: a table's silver rows, or a join's joined rows.
    OpenInGrid(Selection),
    /// Materialise this join into a Protocol step, or open its existing step in the grid.
    MaterialiseJoin(String),
    /// Select and inspect a join's profile and settings.
    InspectJoin(String),
    /// Open the add-join picker from the Model header or a table row, with optional endpoints.
    OpenAddJoin {
        from: Option<String>,
        to: Option<String>,
    },
    /// Run discovery again around the analyst's decisions.
    Rediscover,
    /// Make one edit, as a picker answers once its choices are made.
    Edit(Edit),
    /// Accept a suggested join to a hosted or bundled reference dataset.
    AcceptReferenceJoin(Box<crate::reference_joins::ReferenceJoinRequest>),
    /// Undo the last accepted reference join in this Protocol.
    UndoReferenceJoin,
}

impl ModelAction {
    /// The words on the action's button. Unfold names the table it unfolds, since a host's
    /// inspector offers one for each table folded into it.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            ModelAction::Keep(_) => "Keep".into(),
            ModelAction::Drop(_) => "Drop".into(),
            ModelAction::ChangeKeys(_) => "Change keys\u{2026}".into(),
            ModelAction::ShowInFile => "Show in file".into(),
            ModelAction::ChangeRole { .. } => "Change role".into(),
            ModelAction::FoldInto(_) => "Fold into\u{2026}".into(),
            ModelAction::Unfold(name) => format!("Unfold {name}"),
            ModelAction::Split(name) => format!("Split {name}"),
            ModelAction::LeaveOut(_) => "Leave out".into(),
            ModelAction::Include(_) => "Include".into(),
            ModelAction::RetypeColumn(_) => "Retype column\u{2026}".into(),
            ModelAction::AddJoin(_) => "Add join\u{2026}".into(),
            ModelAction::PickRole(_) => "Change role".into(),
            ModelAction::OpenInGrid(_) => "Open in grid".into(),
            ModelAction::MaterialiseJoin(_) => "Materialise step \u{2192}".into(),
            ModelAction::InspectJoin(_) => "Edit".into(),
            ModelAction::OpenAddJoin { .. } => "+ Add join".into(),
            ModelAction::Rediscover => "Rediscover".into(),
            ModelAction::Edit(_) => "Apply".into(),
            ModelAction::AcceptReferenceJoin(_) => "Join".into(),
            ModelAction::UndoReferenceJoin => "Undo reference join".into(),
        }
    }

    /// Whether carrying out this action can open the Protocol database for
    /// writing (via saving and running loads, rediscovering the model, or
    /// removing recorded steps).
    #[must_use]
    pub const fn writes_protocol_db(&self) -> bool {
        matches!(
            self,
            Self::Keep(_)
                | Self::Drop(_)
                | Self::ChangeRole { .. }
                | Self::Unfold(_)
                | Self::Split(_)
                | Self::LeaveOut(_)
                | Self::Include(_)
                | Self::Rediscover
                | Self::Edit(_)
        )
    }
}

/// Whether `dataset` has tables of its own in the Protocol's database: it is neither left out,
/// folded into another nor a part of a combination.
#[must_use]
pub fn materialised(model: &Model, dataset: &str) -> bool {
    model
        .datasets
        .iter()
        .any(|d| d.name == dataset && has_silver(d))
}

/// The buttons a join's inspector offers, in order. Keep is offered for a possible join the
/// analyst has not yet settled; a likely one needs no keeping.
#[must_use]
pub fn join_actions(model: &Model, relationship: &str) -> Vec<ModelAction> {
    let Some(r) = model.relationships.iter().find(|r| r.name == relationship) else {
        return Vec::new();
    };
    let name = r.name.clone();
    let mut actions = Vec::new();
    if r.meta.grade == Grade::Possible && r.meta.decided_by != DecidedBy::Analyst {
        actions.push(ModelAction::Keep(name.clone()));
    }
    actions.push(ModelAction::Drop(name.clone()));
    actions.push(ModelAction::ChangeKeys(name.clone()));
    actions.push(ModelAction::ShowInFile);
    actions.push(ModelAction::OpenInGrid(Selection::Relationship(name)));
    actions
}

/// The buttons a table's inspector offers, in order, besides its role picker: a folded table's
/// Unfold, or Fold into…; an Unfold for each table folded into this one and not left out; Split
/// for a combined table; Leave out, or Include for a table already left out; then Retype column…, and for a table with a
/// silver table of its own Add join…; Show in file; and, again for a table with a silver table of
/// its own, Open in grid.
#[must_use]
pub fn table_actions(model: &Model, dataset: &str) -> Vec<ModelAction> {
    let Some(d) = model.datasets.iter().find(|d| d.name == dataset) else {
        return Vec::new();
    };
    let name = d.name.clone();
    let mut actions = Vec::new();
    if d.meta.folded_into.is_some() {
        actions.push(ModelAction::Unfold(name.clone()));
    } else {
        actions.push(ModelAction::FoldInto(name.clone()));
    }
    let mut folded: Vec<&str> = model
        .datasets
        .iter()
        .filter(|f| !f.meta.excluded && f.meta.folded_into.as_deref() == Some(dataset))
        .map(|f| f.name.as_str())
        .collect();
    folded.sort_unstable();
    actions.extend(
        folded
            .into_iter()
            .map(|f| ModelAction::Unfold(f.to_string())),
    );
    if d.meta.combination.is_some() {
        actions.push(ModelAction::Split(name.clone()));
    }
    if d.meta.excluded {
        actions.push(ModelAction::Include(name.clone()));
    } else {
        actions.push(ModelAction::LeaveOut(name.clone()));
    }
    actions.push(ModelAction::RetypeColumn(name.clone()));
    if materialised(model, dataset) {
        actions.push(ModelAction::AddJoin(name.clone()));
    }
    actions.push(ModelAction::ShowInFile);
    if materialised(model, dataset) {
        actions.push(ModelAction::OpenInGrid(Selection::Dataset(name)));
    }
    actions
}

/// A choice the inspector asks for before it can make an edit, drawn under its buttons. Each holds
/// what it offers, read from the model when it opened, and what is chosen so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelPicker {
    /// The columns a join matches on: one pair for each of its keys.
    Keys {
        relationship: String,
        from: String,
        to: String,
        from_choices: Vec<String>,
        to_choices: Vec<String>,
        from_columns: Vec<String>,
        to_columns: Vec<String>,
    },
    /// The table to fold `dataset` into: each table a relationship joins it to.
    Fold { dataset: String, hosts: Vec<String> },
    /// One of `dataset`'s columns, and the FineType label to give it. Choosing another column puts
    /// the label it has now in `finetype`, so the type offered is always the chosen column's.
    Retype {
        dataset: String,
        /// Each column, with the label the model gives it now.
        fields: Vec<(String, Option<String>)>,
        labels: Vec<String>,
        field: String,
        finetype: String,
        /// The column `finetype` was last set for.
        typed_for: String,
    },
    /// The role to give `dataset`.
    Role { dataset: String },
    /// A join from `from` to another table, and the column on each side.
    AddJoin {
        from: String,
        from_choices: Vec<String>,
        /// Each table the join can go to, with its columns.
        tables: Vec<(String, Vec<String>)>,
        to: String,
        from_column: String,
        to_column: String,
    },
}

impl ModelPicker {
    /// What the picker is about: the join whose keys it changes, or the table it acts on.
    #[must_use]
    pub fn subject(&self) -> Selection {
        match self {
            ModelPicker::Keys { relationship, .. } => Selection::Relationship(relationship.clone()),
            ModelPicker::Fold { dataset, .. }
            | ModelPicker::Retype { dataset, .. }
            | ModelPicker::Role { dataset } => Selection::Dataset(dataset.clone()),
            ModelPicker::AddJoin { from, .. } => Selection::Dataset(from.clone()),
        }
    }

    /// The line the picker asks its question in.
    #[must_use]
    pub fn prompt(&self) -> String {
        match self {
            ModelPicker::Keys { relationship, .. } => {
                format!("Choose the columns {relationship} matches on")
            }
            ModelPicker::Fold { dataset, .. } => format!("Fold {dataset} into"),
            ModelPicker::Retype { dataset, .. } => {
                format!("Choose a column of {dataset} and its type")
            }
            ModelPicker::Role { dataset } => format!("Choose the role of {dataset}"),
            ModelPicker::AddJoin { from, .. } => {
                format!("Join {from} to another table on a column of each")
            }
        }
    }
}

/// `dataset`'s columns, without the lineage columns every table carries.
pub(crate) fn columns(model: &Model, dataset: &str) -> Vec<String> {
    model
        .datasets
        .iter()
        .find(|d| d.name == dataset)
        .map(|d| {
            d.fields
                .iter()
                .filter(|f| !LINEAGE.contains(&f.name.as_str()))
                .map(|f| f.name.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// The picker for the columns `relationship` matches on, opened on the ones it has now.
///
/// # Errors
///
/// When the model has no join of that name.
pub fn keys_picker(model: &Model, relationship: &str) -> Result<ModelPicker, String> {
    let r = model
        .relationships
        .iter()
        .find(|r| r.name == relationship)
        .ok_or_else(|| format!("the model has no join named {relationship}"))?;
    Ok(ModelPicker::Keys {
        relationship: r.name.clone(),
        from: r.from.clone(),
        to: r.to.clone(),
        from_choices: columns(model, &r.from),
        to_choices: columns(model, &r.to),
        from_columns: r.from_columns.clone(),
        to_columns: r.to_columns.clone(),
    })
}

/// The tables `dataset` can be folded into: each one a relationship joins it to that is in the
/// model and has a table of its own, and is not the one it is folded into already. In name order.
#[must_use]
pub fn fold_hosts(model: &Model, dataset: &str) -> Vec<String> {
    let current = model
        .datasets
        .iter()
        .find(|d| d.name == dataset)
        .and_then(|d| d.meta.folded_into.as_deref());
    let mut hosts: Vec<String> = model
        .relationships
        .iter()
        .filter_map(|r| {
            if r.from == dataset {
                Some(&r.to)
            } else if r.to == dataset {
                Some(&r.from)
            } else {
                None
            }
        })
        .filter(|host| {
            host.as_str() != dataset && Some(host.as_str()) != current && materialised(model, host)
        })
        .cloned()
        .collect();
    hosts.sort_unstable();
    hosts.dedup();
    hosts
}

/// The picker for the table to fold `dataset` into.
///
/// # Errors
///
/// When no relationship joins it to a table it could fold into, so there is nothing to offer.
pub fn fold_picker(model: &Model, dataset: &str) -> Result<ModelPicker, String> {
    let hosts = fold_hosts(model, dataset);
    if hosts.is_empty() {
        return Err(format!(
            "{dataset} cannot fold into another table: no relationship joins it to one"
        ));
    }
    Ok(ModelPicker::Fold {
        dataset: dataset.to_string(),
        hosts,
    })
}

/// The picker for a column of `dataset` and its type, offering every label FineType's vendored
/// transformation contracts define, and opened on the first column and the label it has.
///
/// # Errors
///
/// When the table has no columns to retype.
pub fn retype_picker(model: &Model, dataset: &str) -> Result<ModelPicker, String> {
    let fields: Vec<(String, Option<String>)> = columns(model, dataset)
        .into_iter()
        .map(|f| {
            let label = label_of(model, dataset, &f);
            (f, label)
        })
        .collect();
    let Some(field) = fields.first().map(|(f, _)| f.clone()) else {
        return Err(format!("{dataset} has no columns to retype"));
    };
    let labels: Vec<String> = brightfield_protocol::silver::FinetypeTransforms::vendored()
        .labels()
        .map(str::to_string)
        .collect();
    let finetype = offered_label(&fields, &labels, &field);
    Ok(ModelPicker::Retype {
        dataset: dataset.to_string(),
        fields,
        labels,
        typed_for: field.clone(),
        field,
        finetype,
    })
}

/// [`retype_picker`] opened on `field` and the label it has, for the inspector's Column section,
/// which retypes the column selected in the grid.
///
/// # Errors
///
/// When `field` is not one of the table's columns, or the table has none.
pub fn retype_picker_on(model: &Model, dataset: &str, field: &str) -> Result<ModelPicker, String> {
    let mut picker = retype_picker(model, dataset)?;
    if let ModelPicker::Retype {
        fields,
        labels,
        field: chosen,
        finetype,
        typed_for,
        ..
    } = &mut picker
    {
        if !fields.iter().any(|(f, _)| f == field) {
            return Err(not_a_field(dataset, field));
        }
        *finetype = offered_label(fields, labels, field);
        *chosen = field.to_string();
        *typed_for = field.to_string();
    }
    Ok(picker)
}

/// Whether `field` is one of the columns of `dataset` the model types, lineage left out.
#[must_use]
pub fn is_field(model: &Model, dataset: &str, field: &str) -> bool {
    columns(model, dataset).iter().any(|f| f == field)
}

/// What the retype says of a column the model does not type in `dataset`.
#[must_use]
pub fn not_a_field(dataset: &str, field: &str) -> String {
    format!("{field} is not one of {dataset}'s columns in the model, so it has no type to change")
}

/// The label the Retype picker offers for `field`: the one the model gives it, or else the first
/// label FineType defines.
fn offered_label(fields: &[(String, Option<String>)], labels: &[String], field: &str) -> String {
    fields
        .iter()
        .find(|(f, _)| f == field)
        .and_then(|(_, label)| label.clone())
        .or_else(|| labels.first().cloned())
        .unwrap_or_default()
}

/// The FineType label the model gives `field` of `dataset`, if any.
fn label_of(model: &Model, dataset: &str, field: &str) -> Option<String> {
    model
        .datasets
        .iter()
        .find(|d| d.name == dataset)?
        .fields
        .iter()
        .find(|f| f.name == field)?
        .meta
        .finetype
        .clone()
}

/// The picker for `dataset`'s role.
///
/// # Errors
///
/// When the model has no table of that name.
pub fn role_picker_for(model: &Model, dataset: &str) -> Result<ModelPicker, String> {
    if !model.datasets.iter().any(|d| d.name == dataset) {
        return Err(format!("the model has no table named {dataset}"));
    }
    Ok(ModelPicker::Role {
        dataset: dataset.to_string(),
    })
}

/// The picker for a join from `from`: to `to` when one is given, as a drag from one card to another
/// gives it, or else to the first other table. Each side opens on a column the two tables share by
/// name, or on its first column.
///
/// # Errors
///
/// When `from` has no table of its own, or there is no other table to join it to.
pub fn add_join_picker(model: &Model, from: &str, to: Option<&str>) -> Result<ModelPicker, String> {
    add_join_picker_with_default(model, from, to, None)
}

/// [`add_join_picker`] with an optional overlap-ranked or pre-selected `(from_column, to_column)`
/// pair. Any pre-selected side that is present on its table takes precedence over name-matching
/// fallback.
///
/// # Errors
///
/// When `from` has no table of its own, or there is no other table to join it to.
pub fn add_join_picker_with_default(
    model: &Model,
    from: &str,
    to: Option<&str>,
    default_keys: Option<(Option<String>, Option<String>)>,
) -> Result<ModelPicker, String> {
    if !materialised(model, from) {
        return Err(format!(
            "{from} has no table of its own to join: it is left out or folded into another"
        ));
    }
    let tables: Vec<(String, Vec<String>)> = model
        .datasets
        .iter()
        .filter(|d| d.name != from && materialised(model, &d.name))
        .map(|d| (d.name.clone(), columns(model, &d.name)))
        .collect();
    let to = match to {
        Some(to) if tables.iter().any(|(t, _)| t == to) => to.to_string(),
        Some(to) => {
            return Err(format!(
                "{from} cannot join {to}: {to} has no table of its own"
            ))
        }
        None => match tables.first() {
            Some((t, _)) => t.clone(),
            None => return Err(format!("there is no other table to join {from} to")),
        },
    };
    let from_choices = columns(model, from);
    let to_choices = to_columns(&tables, &to);
    let (fallback_from, fallback_to) = shared_column(&from_choices, &to_choices);
    let (pref_from, pref_to) = default_keys.unwrap_or((None, None));
    let pref_to = pref_to.filter(|c| to_choices.contains(c));
    let from_column = pref_from
        .filter(|c| from_choices.contains(c))
        .unwrap_or_else(|| {
            if let Some(tc) = pref_to.as_ref().filter(|tc| from_choices.contains(tc)) {
                tc.clone()
            } else {
                fallback_from
            }
        });
    let to_column = pref_to.unwrap_or_else(|| {
        if to_choices.contains(&from_column) {
            from_column.clone()
        } else {
            fallback_to
        }
    });
    Ok(ModelPicker::AddJoin {
        from: from.to_string(),
        from_choices,
        tables,
        to,
        from_column,
        to_column,
    })
}

/// The columns of `table` among the picker's `tables`.
fn to_columns(tables: &[(String, Vec<String>)], table: &str) -> Vec<String> {
    tables
        .iter()
        .find(|(t, _)| t == table)
        .map(|(_, c)| c.clone())
        .unwrap_or_default()
}

/// The first column of `from` that `to` also has, on both sides; or each side's first column.
fn shared_column(from: &[String], to: &[String]) -> (String, String) {
    match from.iter().find(|c| to.contains(c)) {
        Some(c) => (c.clone(), c.clone()),
        None => (
            from.first().cloned().unwrap_or_default(),
            to.first().cloned().unwrap_or_default(),
        ),
    }
}

/// Draw `picker` into `ui`, and answer whether it stays open. A choice made pushes the edit it
/// makes onto `chosen` and closes it, and so does Cancel, with nothing pushed.
pub fn picker_ui(
    ui: &mut egui::Ui,
    picker: &mut ModelPicker,
    chosen: &mut Vec<ModelAction>,
    drawn: &mut InspectorDrawn,
) -> bool {
    ui.add(
        egui::Label::new(
            egui::RichText::new(picker.prompt())
                .font(ui_font())
                .strong(),
        )
        .wrap(),
    );
    drawn.lines.push(picker.prompt());
    let mut open = true;
    let button = picker_button;
    match picker {
        ModelPicker::Fold { dataset, hosts } => {
            ui.horizontal_wrapped(|ui| {
                for host in hosts.iter() {
                    if button(ui, host, drawn) {
                        chosen.push(ModelAction::Edit(Edit::Fold {
                            dataset: dataset.clone(),
                            into: host.clone(),
                        }));
                        open = false;
                    }
                }
            });
        }
        ModelPicker::Role { dataset } => {
            ui.horizontal_wrapped(|ui| {
                for role in ROLES {
                    if button(ui, role_label(role), drawn) {
                        chosen.push(ModelAction::ChangeRole {
                            dataset: dataset.clone(),
                            role,
                        });
                        open = false;
                    }
                }
            });
        }
        ModelPicker::Keys {
            relationship,
            from,
            to,
            from_choices,
            to_choices,
            from_columns,
            to_columns,
        } => {
            for (i, (f, t)) in from_columns
                .iter_mut()
                .zip(to_columns.iter_mut())
                .enumerate()
            {
                ui.horizontal(|ui| {
                    combo(ui, ("model-keys-from", i), from, f, from_choices);
                    ui.label("=");
                    combo(ui, ("model-keys-to", i), to, t, to_choices);
                });
            }
            ui.horizontal(|ui| {
                if button(ui, "Change keys", drawn) {
                    chosen.push(ModelAction::Edit(Edit::ChangeKeys {
                        relationship: relationship.clone(),
                        from_columns: from_columns.clone(),
                        to_columns: to_columns.clone(),
                    }));
                    open = false;
                }
                if button(ui, "Cancel", drawn) {
                    open = false;
                }
            });
        }
        ModelPicker::Retype {
            dataset,
            fields,
            labels,
            field,
            finetype,
            typed_for,
        } => {
            let names: Vec<String> = fields.iter().map(|(f, _)| f.clone()).collect();
            ui.horizontal(|ui| {
                combo(ui, "model-retype-field", "Column", field, &names);
            });
            // Another column chosen, by the combo or otherwise: offer the type it has now.
            if field != typed_for {
                *finetype = offered_label(fields, labels, field);
                typed_for.clone_from(field);
            }
            ui.horizontal(|ui| {
                combo(ui, "model-retype-type", "Type", finetype, labels);
            });
            ui.horizontal(|ui| {
                if button(ui, "Retype", drawn) {
                    chosen.push(ModelAction::Edit(Edit::Retype {
                        dataset: dataset.clone(),
                        field: field.clone(),
                        finetype: finetype.clone(),
                    }));
                    open = false;
                }
                if button(ui, "Cancel", drawn) {
                    open = false;
                }
            });
        }
        ModelPicker::AddJoin {
            from,
            from_choices,
            tables,
            to,
            from_column,
            to_column,
        } => {
            let names: Vec<String> = tables.iter().map(|(t, _)| t.clone()).collect();
            ui.horizontal(|ui| {
                combo(ui, "model-join-from", from, from_column, from_choices);
            });
            let before = to.clone();
            ui.horizontal(|ui| {
                combo(ui, "model-join-to-table", "to", to, &names);
            });
            let choices = to_columns(tables, to);
            if *to != before {
                *to_column = shared_column(std::slice::from_ref(from_column), &choices).1;
            }
            ui.horizontal(|ui| {
                combo(ui, "model-join-to", to.as_str(), to_column, &choices);
            });
            ui.horizontal(|ui| {
                if button(ui, "Add join", drawn) {
                    chosen.push(ModelAction::Edit(Edit::AddJoin {
                        from: from.clone(),
                        from_columns: vec![from_column.clone()],
                        to: to.clone(),
                        to_columns: vec![to_column.clone()],
                    }));
                    open = false;
                }
                if button(ui, "Cancel", drawn) {
                    open = false;
                }
            });
        }
    }
    open
}

/// One of a picker's buttons, recorded in `drawn`; answers whether it was clicked.
fn picker_button(ui: &mut egui::Ui, label: &str, drawn: &mut InspectorDrawn) -> bool {
    let response = ui.button(label);
    drawn.picker.push(label.to_string());
    drawn.picker_rects.push(response.rect);
    response.clicked()
}

/// A labelled drop-down that sets `value` to one of `choices`.
fn combo(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    value: &mut String,
    choices: &[String],
) {
    ui.label(egui::RichText::new(label).font(ui_font()));
    egui::ComboBox::from_id_salt(id)
        .selected_text(value.as_str())
        .show_ui(ui, |ui| {
            for c in choices {
                if chrome::selectable_row(ui, *value == *c, c.as_str()).clicked() {
                    value.clone_from(c);
                }
            }
        });
}

/// Rows read back from the Protocol's database, every value as text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rows {
    /// The columns' names, in order.
    pub columns: Vec<String>,
    /// Each row's values, `None` for a NULL.
    pub rows: Vec<Vec<Option<String>>>,
}

impl Rows {
    /// The value of `column` in row `row`, when both exist and it is not NULL.
    #[must_use]
    pub fn value(&self, row: usize, column: &str) -> Option<&str> {
        let at = self.columns.iter().position(|c| c == column)?;
        self.rows.get(row)?.get(at)?.as_deref()
    }
}

/// `name` as a SQL identifier.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// `s` as a SQL string literal.
fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// A connection with the Protocol in `dir`'s database attached read-only as the default catalogue.
/// The database is held only while the connection lives.
fn attach(dir: &Path) -> Result<duckdb::Connection, String> {
    let db = arc::spec::protocol_db_path(dir).map_err(|e| e.to_string())?;
    if !db.is_file() {
        return Err(format!(
            "the Protocol has not been run, so {} does not exist yet",
            db.display()
        ));
    }
    let conn = duckdb::Connection::open_in_memory().map_err(|e| e.to_string())?;
    conn.execute_batch(&format!(
        "ATTACH {} AS __run (READ_ONLY); USE __run",
        literal(&db.to_string_lossy())
    ))
    .map_err(|e| format!("{}: {e}", db.display()))?;
    Ok(conn)
}

/// Run `sql` against the database of the Protocol in `dir` and read back what it selects.
///
/// # Errors
///
/// The reason when the database cannot be opened or the statement fails.
pub fn query(dir: &Path, sql: &str) -> Result<Rows, String> {
    let conn = attach(dir)?;
    let mut stmt = conn
        .prepare(&format!("SELECT COLUMNS(*)::VARCHAR FROM ({sql})"))
        .map_err(|e| e.to_string())?;
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    let columns = rows
        .as_ref()
        .map(duckdb::Statement::column_names)
        .unwrap_or_default();
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let mut values = Vec::with_capacity(columns.len());
        for i in 0..columns.len() {
            values.push(row.get::<_, Option<String>>(i).map_err(|e| e.to_string())?);
        }
        out.push(values);
    }
    Ok(Rows { columns, rows: out })
}

/// The statement that lists `dataset`'s silver rows without their lineage columns: what Open in
/// grid shows for a table.
#[must_use]
pub fn silver_rows_sql(dataset: &str) -> String {
    format!(
        "SELECT * EXCLUDE ({}) FROM {}",
        LINEAGE.join(", "),
        quoted(dataset)
    )
}

/// Whether the Protocol in `dir`'s database currently holds a table or view named `table`
/// (compared case-insensitively as DuckDB resolves identifiers).
///
/// # Errors
///
/// The reason when the database cannot be opened or queried.
pub fn table_exists(dir: &Path, table: &str) -> Result<bool, String> {
    let conn = attach(dir)?;
    let count: i64 = conn
        .query_row(
            "SELECT count(*) FROM ( \
                SELECT table_name AS name FROM duckdb_tables() \
                WHERE database_name = '__run' AND lower(table_name) = lower(?) \
                UNION ALL \
                SELECT view_name AS name FROM duckdb_views() \
                WHERE database_name = '__run' AND lower(view_name) = lower(?) \
             )",
            [table, table],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    Ok(count > 0)
}

/// Write `table` from the Protocol in `dir`'s database to a Parquet file named `table` in the
/// Protocol's `.grid` folder, omitting Brightfield's internal staging lineage columns
/// (`__source_file`, `__source_part`, `__source_row`) on non-quarantine, non-raw tables when at
/// least one other column remains, matching [`crate::node_rows::rows_from_run`].
///
/// # Errors
///
/// The reason when the folder cannot be made, the database cannot be opened or the copy fails.
pub fn snapshot_table(dir: &Path, table: &str) -> Result<PathBuf, String> {
    let folder = dir.join(GRID_DIR);
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let file = folder.join(format!("{table}.parquet"));
    let conn = attach(dir)?;
    let raw_tables = crate::protocol_panels::raw_load_tables(dir);
    let select =
        crate::protocol_panels::select_without_lineage(&conn, &quoted(table), table, &raw_tables);
    conn.execute_batch(&format!(
        "COPY ({select}) TO {} (FORMAT parquet)",
        literal(&file.to_string_lossy())
    ))
    .map_err(|e| format!("could not copy the rows to {}: {e}", file.display()))?;
    Ok(file)
}

/// Write what `sql` selects from the Protocol in `dir`'s database to a Parquet file named `name`
/// in the Protocol's `.grid` folder, and answer its path. The grid opens that file as it opens any
/// Parquet file, so the database is free again for the next run.
///
/// # Errors
///
/// The reason when the folder cannot be made, the database cannot be opened or the copy fails.
pub fn snapshot(dir: &Path, name: &str, sql: &str) -> Result<PathBuf, String> {
    let folder = dir.join(GRID_DIR);
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let file = folder.join(format!("{name}.parquet"));
    let conn = attach(dir)?;
    conn.execute_batch(&format!(
        "COPY ({sql}) TO {} (FORMAT parquet)",
        literal(&file.to_string_lossy())
    ))
    .map_err(|e| format!("could not copy the rows to {}: {e}", file.display()))?;
    Ok(file)
}

/// One column of a table, as its inspector lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnDetail {
    /// The column's name.
    pub name: String,
    /// What its chip says: the FineType title of its label, the label itself when the catalogue
    /// gives no title, or `untyped`.
    pub chip: String,
    /// How many of its values failed to cast.
    pub failed: u64,
}

/// What a table's inspector shows.
#[derive(Debug, Clone, PartialEq)]
pub struct TableDetails {
    /// The table's name.
    pub dataset: String,
    /// Its role.
    pub role: Role,
    /// How sure discovery was of the role, a line each ([`role_score_lines`]).
    pub role_scores: Vec<String>,
    /// The combined table it is a part of, or what it is combined from ([`combination_line`]).
    pub combination: Option<String>,
    /// The table it is folded into, if any.
    pub folded_into: Option<String>,
    /// Whether it is left out of the model.
    pub excluded: bool,
    /// Its columns.
    pub columns: Vec<ColumnDetail>,
    /// The tables folded into it.
    pub folded: Vec<String>,
    /// The first of its failed values, with their lineage, or why they could not be read. `None`
    /// for a table with no tables of its own.
    pub failed: Option<Result<Rows, String>>,
    /// Suggested joins from this table's columns to hosted/bundled reference datasets.
    pub reference_joins: crate::reference_joins::TableReferenceSuggestions,
}

/// What a join's inspector shows.
#[derive(Debug, Clone, PartialEq)]
pub struct JoinDetails {
    /// The relationship's name.
    pub relationship: String,
    /// `transactions (customer_id) → customers (customer_id) · N:1`.
    pub keys: String,
    /// Its grade.
    pub grade: Grade,
    /// Who settled it.
    pub decided_by: DecidedBy,
    /// Each piece of evidence, as a line.
    pub evidence: Vec<String>,
    /// `Verified on the full data`, `Sample only`, or that nothing was measured.
    pub verified: String,
    /// Its warning, if it carries one.
    pub warning: Option<String>,
    /// A sample of the joined rows, or why they could not be read.
    pub preview: Result<Rows, String>,
}

/// What the inspector shows for the selection.
#[derive(Debug, Clone, PartialEq)]
pub enum Inspected {
    Join(JoinDetails),
    Table(TableDetails),
}

/// The words for how much of the data a join's evidence was measured on.
#[must_use]
pub fn verified_line(verified: Verified) -> &'static str {
    match verified {
        Verified::Full => "Verified on the full data",
        Verified::Sample => "Sample only",
        Verified::Unmeasured => "Added by hand: no discovery pass has verified it",
    }
}

/// What the inspector says of `d`'s role scores: whether the call was marginal, or why discovery
/// made none, and then the scores themselves, highest first, with the roles that scored nothing
/// left out. Empty with no scores, and for a part of a combined table, whose scores are the
/// combined table's.
#[must_use]
pub fn role_score_lines(d: &Dataset) -> Vec<String> {
    let Some(scores) = d
        .meta
        .role_scores
        .as_ref()
        .filter(|_| d.meta.combined_into.is_none())
    else {
        return Vec::new();
    };
    let ranked = scores.ranked();
    let mut lines = Vec::new();
    if d.role_is_marginal() {
        lines.push("Marginal: check this role before relying on it".to_string());
    } else if d.meta.role == Role::Unclear && d.meta.decided_by == DecidedBy::Dovetail {
        lines.push("No role stood out: choose one if you know it".to_string());
    }
    let scored: Vec<String> = ranked
        .iter()
        .filter(|(_, score)| *score > 0.0)
        .map(|(role, score)| format!("{} {score:.2}", role_label(*role)))
        .collect();
    if !scored.is_empty() {
        lines.push(format!("Role scores: {}", scored.join(", ")));
    }
    lines
}

/// What the inspector says of the combination `d` is or is part of: the tables and how they
/// relate, with the column that tells their rows apart. `None` for a table in no combination.
#[must_use]
pub fn combination_line(d: &Dataset) -> Option<String> {
    if let Some(combined) = &d.meta.combined_into {
        return Some(format!("Part of {combined}"));
    }
    let c = d.meta.combination.as_ref()?;
    let parts = c.parts.join(", ");
    let mut text = match &c.kind {
        CombinationKind::Partition => {
            format!("Combined from {parts}, each holding some of the rows")
        }
        CombinationKind::Snapshot => {
            format!("Combined from {parts}, the same things at different dates")
        }
        CombinationKind::Duplicate => format!("Combined from {parts}, which hold the same rows"),
        CombinationKind::Other(kind) => format!("Combined from {parts} ({kind})"),
    };
    if let Some(column) = &c.token_column {
        text.push_str(&format!(
            ". The {column} column says which table a row came from"
        ));
    }
    Some(text)
}

/// What the model was found from: the rows its pass read and where the column types came from.
/// `None` when no discovery pass is recorded, as for a model written by hand.
#[must_use]
pub fn provenance_line(model: &Model) -> Option<String> {
    let meta = &model.meta;
    let sample = meta.sample_rows.map(|n| {
        format!(
            "a sample of up to {} rows per table",
            brightfield_model::profile_model::thousands(n)
        )
    });
    let mut said = Vec::new();
    match (meta.pass.as_deref(), sample) {
        (Some("sample"), Some(sample)) => said.push(format!("Found from {sample}")),
        (Some("sample"), None) => said.push("Found from a sample of the rows".to_string()),
        // A full pass that checked a sample's proposal keeps the roles as the sample scored them.
        (Some("full"), Some(sample)) => {
            said.push(format!(
                "Joins checked on every row, roles scored on {sample}"
            ));
        }
        (Some("full"), None) => said.push("Found from every row".to_string()),
        _ => return None,
    }
    let source = meta
        .typing
        .as_ref()
        .and_then(|t| t.get("source"))
        .and_then(serde_json::Value::as_str);
    match source {
        Some("packages") => said.push("column types from the data packages".to_string()),
        Some("profiled") => said.push("column types from FineType".to_string()),
        Some("floor") => said.push("column types from the database only".to_string()),
        _ => {}
    }
    Some(said.join(" \u{b7} "))
}

/// Read what the inspector shows for `selection` from `model` and the Protocol's database in
/// `dir`. `None` when the model holds no table or join of the selection's name.
#[must_use]
pub fn inspect(
    dir: &Path,
    model: &Model,
    selection: &Selection,
    catalogue: Option<&SchemaCatalogue>,
) -> Option<Inspected> {
    match selection {
        Selection::Relationship(name) => {
            let r = model.relationships.iter().find(|r| r.name == *name)?;
            let e = &r.meta.evidence;
            let types = match (&e.child_type, &e.parent_type) {
                (Some(c), Some(p)) => format!("{c} \u{2192} {p}"),
                _ => "not recorded".to_string(),
            };
            let evidence = vec![
                format!("Value overlap: {:.0}%", e.value_overlap * 100.0),
                format!(
                    "Orphans: {} of {} {} rows",
                    crate::column_header::thousands(e.orphans),
                    crate::column_header::thousands(e.child_rows),
                    r.from
                ),
                format!(
                    "Key types: {types}, {}",
                    if e.types_agree { "agree" } else { "differ" }
                ),
                format!("Name similarity: {:.2}", e.name_similarity),
            ];
            Some(Inspected::Join(JoinDetails {
                relationship: r.name.clone(),
                keys: format!(
                    "{} ({}) \u{2192} {} ({}) \u{b7} {}",
                    r.from,
                    r.from_columns.join(", "),
                    r.to,
                    r.to_columns.join(", "),
                    r.meta.cardinality
                ),
                grade: r.meta.grade,
                decided_by: r.meta.decided_by,
                evidence,
                verified: verified_line(r.meta.verified).to_string(),
                warning: r.meta.warning.clone(),
                preview: query(
                    dir,
                    &brightfield_protocol::preview::join_preview_sql(model, name, PREVIEW_ROWS),
                ),
            }))
        }
        Selection::Dataset(name) => {
            let d = model.datasets.iter().find(|d| d.name == *name)?;
            let failed_table = quoted(&format!("{name}__failed"));
            let (counts, failed) = if materialised(model, name) {
                let counts = query(
                    dir,
                    &format!(
                        "SELECT \"column\", count(*) AS n FROM {failed_table} GROUP BY \"column\""
                    ),
                )
                .unwrap_or_default();
                let failed = query(
                    dir,
                    &format!(
                        "SELECT {}, \"column\", \"value\" FROM {failed_table} \
                         ORDER BY \"__source_file\", \"__source_part\", \"__source_row\", \"column\" \
                         LIMIT {PREVIEW_ROWS}",
                        LINEAGE.join(", ")
                    ),
                );
                (counts, Some(failed))
            } else {
                (Rows::default(), None)
            };
            let failed_in = |column: &str| {
                counts
                    .rows
                    .iter()
                    .find(|row| row.first().and_then(Option::as_deref) == Some(column))
                    .and_then(|row| row.get(1)?.as_deref()?.parse().ok())
                    .unwrap_or(0)
            };
            let columns = d
                .fields
                .iter()
                .filter(|f| !LINEAGE.contains(&f.name.as_str()))
                .map(|f| ColumnDetail {
                    name: f.name.clone(),
                    chip: match f.meta.finetype.as_deref() {
                        Some(label) => catalogue
                            .and_then(|c| c.title(label))
                            .unwrap_or(label)
                            .to_string(),
                        None => "untyped".to_string(),
                    },
                    failed: failed_in(&f.name),
                })
                .collect();
            Some(Inspected::Table(TableDetails {
                dataset: d.name.clone(),
                role: d.meta.role,
                role_scores: role_score_lines(d),
                combination: combination_line(d),
                folded_into: d.meta.folded_into.clone(),
                excluded: d.meta.excluded,
                columns,
                folded: model
                    .datasets
                    .iter()
                    .filter(|f| f.meta.folded_into.as_deref() == Some(name.as_str()))
                    .map(|f| f.name.clone())
                    .collect(),
                failed,
                reference_joins: crate::reference_joins::TableReferenceSuggestions::default(),
            }))
        }
    }
}

/// What the inspector drew in the last frame it was drawn in, for a test to read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InspectorDrawn {
    /// Its heading.
    pub title: String,
    /// Each line of text it drew under the heading, in order.
    pub lines: Vec<String>,
    /// The words on each button it drew, in order.
    pub actions: Vec<String>,
    /// Where each of those buttons was laid out, in the order of [`InspectorDrawn::actions`]. The
    /// role picker, which [`InspectorDrawn::actions`] names first as "Change role", is not a button
    /// and has no rect here.
    pub button_rects: Vec<egui::Rect>,
    /// The columns of the rows table it drew, and how many rows it held.
    pub table: Option<(Vec<String>, usize)>,
    /// The words on each of the open picker's buttons, in order.
    pub picker: Vec<String>,
    /// Where each of those buttons was laid out, in the order of [`InspectorDrawn::picker`].
    pub picker_rects: Vec<egui::Rect>,
}

/// The name a role is written as.
#[must_use]
pub fn role_label(role: Role) -> &'static str {
    match role {
        Role::Entity => "entity",
        Role::Event => "event",
        Role::Reference => "reference",
        Role::Bridge => "bridge",
        Role::Snapshot => "snapshot",
        Role::Unclear => "unclear",
    }
}

/// Draw the inspector for `inspected` into `ui`, offering `actions` and, under them, the open
/// `picker`, and push each one the analyst chose onto `chosen`. A picker that is answered or
/// cancelled is taken out of `picker`.
pub fn ui(
    ui: &mut egui::Ui,
    inspected: &Inspected,
    actions: &[ModelAction],
    picker: &mut Option<ModelPicker>,
    mode: Mode,
    chosen: &mut Vec<ModelAction>,
    drawn: &mut InspectorDrawn,
) {
    let sem = semantic(mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let secondary = chrome::colour(sem.text.secondary);
    let warning = chrome::colour(sem.role(meridian_design::Role::Warning).foreground.base);
    let line = |ui: &mut egui::Ui, drawn: &mut InspectorDrawn, text: String, ink| {
        ui.add(egui::Label::new(egui::RichText::new(&text).font(ui_font()).color(ink)).wrap());
        drawn.lines.push(text);
    };
    egui::ScrollArea::vertical()
        .id_salt("model-inspector")
        .auto_shrink([false, false])
        .show(ui, |ui| match inspected {
            Inspected::Join(j) => {
                drawn.title = format!("Join {}", j.relationship);
                heading(ui, &drawn.title, primary);
                line(ui, drawn, j.keys.clone(), primary);
                let grade = match j.grade {
                    Grade::Likely => "likely",
                    Grade::Possible => "possible",
                };
                let who = match j.decided_by {
                    DecidedBy::Dovetail => "found by discovery",
                    DecidedBy::Analyst => "settled by the explorer",
                };
                line(ui, drawn, format!("Grade: {grade}, {who}"), primary);
                line(ui, drawn, j.verified.clone(), secondary);
                for e in &j.evidence {
                    line(ui, drawn, e.clone(), secondary);
                }
                if let Some(w) = &j.warning {
                    line(ui, drawn, w.clone(), warning);
                }
                ui.add_space(spacing::SPACE_2);
                buttons(ui, actions, chosen, drawn);
                open_picker(ui, picker, chosen, drawn);
                ui.add_space(spacing::SPACE_2);
                line(
                    ui,
                    drawn,
                    format!("Joined rows, a sample of up to {PREVIEW_ROWS}"),
                    primary,
                );
                rows_ui(ui, "join-preview", &j.preview, mode, drawn);
            }
            Inspected::Table(t) => {
                drawn.title = format!("Table {}", t.dataset);
                heading(ui, &drawn.title, primary);
                role_picker(ui, t, chosen, drawn);
                for scores in &t.role_scores {
                    line(ui, drawn, scores.clone(), secondary);
                }
                if let Some(combination) = &t.combination {
                    line(ui, drawn, combination.clone(), secondary);
                }
                if let Some(host) = &t.folded_into {
                    line(ui, drawn, format!("Folded into {host}"), secondary);
                }
                if t.excluded {
                    line(ui, drawn, "Left out of the model".to_string(), secondary);
                }
                if !t.folded.is_empty() {
                    line(
                        ui,
                        drawn,
                        format!("Folded in: {}", t.folded.join(", ")),
                        secondary,
                    );
                }
                ui.add_space(spacing::SPACE_2);
                for c in &t.columns {
                    column_row(ui, c, mode, drawn);
                }
                reference_joins_section(ui, &t.reference_joins, mode, chosen, drawn);
                ui.add_space(spacing::SPACE_2);
                buttons(ui, actions, chosen, drawn);
                open_picker(ui, picker, chosen, drawn);
                if let Some(failed) = &t.failed {
                    ui.add_space(spacing::SPACE_2);
                    line(
                        ui,
                        drawn,
                        format!("Values that did not cast, the first {PREVIEW_ROWS}"),
                        primary,
                    );
                    rows_ui(ui, "failed-rows", failed, mode, drawn);
                }
            }
        });
}

/// Bounded Reference joins section drawn inside a table's Model inspector.
fn reference_joins_section(
    ui: &mut egui::Ui,
    refs: &crate::reference_joins::TableReferenceSuggestions,
    mode: Mode,
    chosen: &mut Vec<ModelAction>,
    drawn: &mut InspectorDrawn,
) {
    if !refs.checking && refs.items.is_empty() && refs.undo_label.is_none() {
        return;
    }
    let sem = semantic(mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let secondary = chrome::colour(sem.text.secondary);
    let muted = chrome::colour(sem.text.muted);

    ui.add_space(spacing::SPACE_3);
    heading(ui, "Reference joins", primary);
    drawn.lines.push("Reference joins".to_string());

    if let Some(undo_label) = &refs.undo_label {
        let btn_text = format!("Undo {undo_label}");
        let resp = ui.button(&btn_text);
        if resp.clicked() {
            chosen.push(ModelAction::UndoReferenceJoin);
        }
        drawn.actions.push(btn_text);
        drawn.button_rects.push(resp.rect);
        ui.add_space(spacing::SPACE_1);
    }

    if refs.checking && refs.items.is_empty() {
        let msg = "Checking reference datasets\u{2026}".to_string();
        ui.label(egui::RichText::new(&msg).font(ui_font()).color(secondary));
        drawn.lines.push(msg);
        return;
    }

    egui::ScrollArea::vertical()
        .id_salt("model-inspector-reference-joins")
        .max_height(180.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (idx, item) in refs.items.iter().enumerate() {
                if idx > 0 {
                    ui.add_space(spacing::SPACE_2);
                    ui.separator();
                    ui.add_space(spacing::SPACE_1);
                }
                let s = &item.suggestion;
                let title_line = format!(
                    "{} ({}) \u{b7} {}",
                    s.dataset_title,
                    s.dataset_id,
                    s.grade.label()
                );
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&title_line)
                            .font(ui_font())
                            .strong()
                            .color(primary),
                    )
                    .wrap(),
                );
                drawn.lines.push(title_line);

                let matched = item.matched_column_line();
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&matched)
                            .font(mono_font())
                            .color(primary),
                    )
                    .wrap(),
                );
                drawn.lines.push(matched);

                let share = s.match_share_line();
                ui.add(
                    egui::Label::new(egui::RichText::new(&share).font(ui_font()).color(secondary))
                        .wrap(),
                )
                .on_hover_text(s.verification.tooltip());
                drawn.lines.push(share);

                let gained = s.columns_gained_line(4);
                let full_cols = s.enrichment_columns.join(", ");
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&gained)
                            .font(ui_font())
                            .color(secondary),
                    )
                    .wrap(),
                )
                .on_hover_text(full_cols);
                drawn.lines.push(gained);

                let lic_size = item.licence_and_size_line();
                let lic_resp = ui.add(
                    egui::Label::new(egui::RichText::new(&lic_size).font(ui_font()).color(muted))
                        .wrap(),
                );
                if !s.attribution.is_empty() {
                    lic_resp.on_hover_text(&s.attribution);
                }
                drawn.lines.push(lic_size);

                if item.already_joined {
                    let msg = "Already joined".to_string();
                    ui.label(egui::RichText::new(&msg).font(ui_font()).color(muted));
                    drawn.lines.push(msg);
                } else {
                    let btn_label = if crate::reference_joins::needs_download_confirmation(s) {
                        "Download & join"
                    } else {
                        "Join"
                    };
                    let enabled = item.unavailable.is_none();
                    let btn = ui.add_enabled(enabled, egui::Button::new(btn_label));
                    let btn = if let Some(why) = &item.unavailable {
                        btn.on_disabled_hover_text(why.as_str())
                    } else {
                        btn
                    };
                    if btn.clicked() {
                        chosen.push(ModelAction::AcceptReferenceJoin(Box::new(
                            item.into_request(),
                        )));
                    }
                    drawn.actions.push(format!("{btn_label} {}", s.dataset_id));
                    drawn.button_rects.push(btn.rect);
                }
            }
        });
}

/// The open picker, if any, under the buttons; closed once it is answered or cancelled.
fn open_picker(
    ui: &mut egui::Ui,
    picker: &mut Option<ModelPicker>,
    chosen: &mut Vec<ModelAction>,
    drawn: &mut InspectorDrawn,
) {
    if let Some(p) = picker {
        ui.add_space(spacing::SPACE_2);
        if !picker_ui(ui, p, chosen, drawn) {
            *picker = None;
        }
    }
}

fn heading(ui: &mut egui::Ui, text: &str, ink: egui::Color32) {
    ui.label(
        egui::RichText::new(text)
            .font(ui_font())
            .strong()
            .color(ink),
    );
    ui.add_space(spacing::SPACE_1);
}

fn buttons(
    ui: &mut egui::Ui,
    actions: &[ModelAction],
    chosen: &mut Vec<ModelAction>,
    drawn: &mut InspectorDrawn,
) {
    ui.horizontal_wrapped(|ui| {
        for action in actions {
            let label = action.label();
            let response = ui.button(&label);
            if response.clicked() {
                chosen.push(action.clone());
            }
            drawn.button_rects.push(response.rect);
            drawn.actions.push(label);
        }
    });
}

/// The role, as a picker of the six: choosing another is a Change role action.
fn role_picker(
    ui: &mut egui::Ui,
    t: &TableDetails,
    chosen: &mut Vec<ModelAction>,
    drawn: &mut InspectorDrawn,
) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Role").font(ui_font()));
        let mut role = t.role;
        egui::ComboBox::from_id_salt(("model-role", &t.dataset))
            .selected_text(role_label(role))
            .show_ui(ui, |ui| {
                for r in ROLES {
                    if chrome::selectable_row(ui, role == r, role_label(r)).clicked() {
                        role = r;
                    }
                }
            });
        if role != t.role {
            chosen.push(ModelAction::ChangeRole {
                dataset: t.dataset.clone(),
                role,
            });
        }
    });
    drawn.lines.push(format!("Role: {}", role_label(t.role)));
    drawn.actions.push(
        ModelAction::ChangeRole {
            dataset: t.dataset.clone(),
            role: t.role,
        }
        .label(),
    );
}

/// A column's row: its name, its type as a chip, and how many of its values failed.
fn column_row(ui: &mut egui::Ui, c: &ColumnDetail, mode: Mode, drawn: &mut InspectorDrawn) {
    let sem = semantic(mode.is_dark());
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(&c.name)
                .font(mono_font())
                .color(chrome::colour(sem.text.primary)),
        );
        let font = ui_font();
        let width = chrome::chip_width(ui, &c.chip, font.clone());
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(width, control::HEIGHT_XS), egui::Sense::hover());
        chrome::chip(ui, rect, &c.chip, font, false, egui::Sense::hover(), mode);
        if c.failed > 0 {
            ui.label(
                egui::RichText::new(format!("{} failed", c.failed))
                    .font(ui_font())
                    .color(chrome::colour(
                        sem.role(meridian_design::Role::Warning).foreground.base,
                    )),
            );
        }
    });
    let mut text = format!("{} [{}]", c.name, c.chip);
    if c.failed > 0 {
        text.push_str(&format!(" {} failed", c.failed));
    }
    drawn.lines.push(text);
}

/// Rows read from the database as a grid of mono text, or why they could not be read.
fn rows_ui(
    ui: &mut egui::Ui,
    id: &str,
    rows: &Result<Rows, String>,
    mode: Mode,
    drawn: &mut InspectorDrawn,
) {
    let sem = semantic(mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let secondary = chrome::colour(sem.text.secondary);
    match rows {
        Err(e) => {
            let text = format!("Could not read the rows: {e}");
            ui.add(
                egui::Label::new(egui::RichText::new(&text).font(ui_font()).color(secondary))
                    .wrap(),
            );
            drawn.lines.push(text);
        }
        Ok(rows) if rows.rows.is_empty() => {
            ui.label(egui::RichText::new("None").font(ui_font()).color(secondary));
            drawn.table = Some((rows.columns.clone(), 0));
        }
        Ok(rows) => {
            egui::ScrollArea::horizontal().id_salt(id).show(ui, |ui| {
                egui::Grid::new(id).striped(true).show(ui, |ui| {
                    for c in &rows.columns {
                        ui.label(egui::RichText::new(c).font(mono_font()).color(secondary));
                    }
                    ui.end_row();
                    for row in &rows.rows {
                        for value in row {
                            ui.label(
                                egui::RichText::new(value.as_deref().unwrap_or("NULL"))
                                    .font(mono_font())
                                    .color(primary),
                            );
                        }
                        ui.end_row();
                    }
                });
            });
            drawn.table = Some((rows.columns.clone(), rows.rows.len()));
        }
    }
}
