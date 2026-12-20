//! The organise sheet's state: the joins a Protocol's model holds, each ticked as it was decided
//! and as the analyst has since ticked it, and the keys that move between them, tick them and
//! apply the change. It draws nothing; [`crate::organise_joins_view`] draws it.
//!
//! The sheet answers the Browser context's verbs, so `j`, `k`, `Space`, `Enter` and `Esc` mean
//! here what they mean on the sources browser's canvas. A join opens ticked when it is part of
//! the model and unticked when it is a proposal waiting on the analyst, by the model pane's own
//! test ([`brightfield_ossie::is_proposal`]): a likely join discovery found is already the
//! model's, and only a possible one waits to be kept. Applying turns only what the analyst
//! changed into the model pane's own edits: a proposal ticked is kept, a join unticked is dropped,
//! and a join left as it opened is not touched, so a proposal the analyst looked past is not
//! rejected and kept out of later discovery.

use std::path::{Path, PathBuf};

use brightfield_ossie::{is_proposal, Model};

use crate::model_inspector::{self, ModelAction};
use crate::sources_browser::{
    browser_verb, ADD, CLOSE, GO_IN_OR_ADD, MARK_OR_ACCEPT, MOVE_DOWN, MOVE_UP,
};
use crate::sources_browser_view::CanvasJoin;

/// One join on the sheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The relationship's name in the model.
    pub relationship: String,
    /// The table the join reads from.
    pub left_table: String,
    /// The table the join reads into.
    pub right_table: String,
    /// How the row reads: `orders.customer_id → customers.id`, every key column on each side.
    pub label: String,
    /// Whether it was part of the model, not a proposal, when the sheet opened.
    pub was_kept: bool,
    /// Whether it is ticked now.
    pub kept: bool,
    /// Formatted match percentage when measured (e.g. `"98%"`), or `None` when unmeasured.
    pub match_pct: Option<String>,
    /// Cardinality recorded on the join (e.g. `"N:1"`).
    pub cardinality: String,
    /// Warning carried by the join, if any.
    pub warning: Option<String>,
}

/// Inline `+ Add join` builder at the foot of the organise sheet.
#[derive(Debug, Clone, PartialEq)]
pub struct OrganiseBuilder {
    /// Materialised tables in the model and their non-lineage columns, in model order.
    pub tables: Vec<(String, Vec<String>)>,
    /// Selected left (`from`) table.
    pub from_table: String,
    /// Selected left (`from`) column.
    pub from_col: String,
    /// Selected right (`to`) table.
    pub to_table: String,
    /// Selected right (`to`) column.
    pub to_col: String,
    /// Cached distinct-value overlap percentage (`0.0..=100.0`) for [`Self::overlap_for`].
    pub overlap_pct: Option<f64>,
    /// The `(from_table, from_col, to_table, to_col)` key [`Self::overlap_pct`] was sampled for.
    pub overlap_for: Option<(String, String, String, String)>,
}

impl OrganiseBuilder {
    /// Build an inline `+ Add join` builder from `model`'s materialised tables. Returns `None`
    /// when fewer than two materialised tables exist.
    #[must_use]
    pub fn from_model(model: &Model) -> Option<Self> {
        let tables: Vec<(String, Vec<String>)> = model
            .datasets
            .iter()
            .filter(|d| model_inspector::materialised(model, &d.name))
            .map(|d| (d.name.clone(), model_inspector::columns(model, &d.name)))
            .collect();
        if tables.len() < 2 {
            return None;
        }
        let from_table = tables[0].0.clone();
        let to_table = tables[1].0.clone();
        let (from_col, to_col) = pick_default_pair(&tables[0].1, &tables[1].1);
        Some(Self {
            tables,
            from_table,
            from_col,
            to_table,
            to_col,
            overlap_pct: None,
            overlap_for: None,
        })
    }

    /// Columns available on `table`.
    #[must_use]
    pub fn columns_for(&self, table: &str) -> &[String] {
        self.tables
            .iter()
            .find(|(t, _)| t == table)
            .map_or(&[], |(_, cols)| cols.as_slice())
    }

    /// Materialised table names available on the `to` side, excluding `from_table`.
    #[must_use]
    pub fn to_table_choices(&self) -> Vec<&str> {
        self.tables
            .iter()
            .filter(|(t, _)| t != &self.from_table)
            .map(|(t, _)| t.as_str())
            .collect()
    }

    /// Change the left (`from`) table, keeping `to_table` distinct and updating columns to valid
    /// defaults.
    pub fn set_from_table(&mut self, table: String) {
        if self.from_table == table || !self.tables.iter().any(|(t, _)| t == &table) {
            return;
        }
        self.from_table = table;
        if self.to_table == self.from_table {
            if let Some(other) = self
                .tables
                .iter()
                .find(|(t, _)| t != &self.from_table)
                .map(|(t, _)| t.clone())
            {
                self.to_table = other;
            }
        }
        let from_cols = self.columns_for(&self.from_table).to_vec();
        let to_cols = self.columns_for(&self.to_table).to_vec();
        let (fc, tc) = pick_default_pair(&from_cols, &to_cols);
        self.from_col = fc;
        self.to_col = tc;
        self.invalidate_overlap();
    }

    /// Change the right (`to`) table (must differ from `from_table`) and pick a matching or first
    /// column on it.
    pub fn set_to_table(&mut self, table: String) {
        if self.to_table == table
            || table == self.from_table
            || !self.tables.iter().any(|(t, _)| t == &table)
        {
            return;
        }
        self.to_table = table;
        let to_cols = self.columns_for(&self.to_table);
        self.to_col = if to_cols.contains(&self.from_col) {
            self.from_col.clone()
        } else {
            to_cols.first().cloned().unwrap_or_default()
        };
        self.invalidate_overlap();
    }

    /// Change the left (`from`) column.
    pub fn set_from_col(&mut self, col: String) {
        if self.from_col != col {
            self.from_col = col;
            self.invalidate_overlap();
        }
    }

    /// Change the right (`to`) column.
    pub fn set_to_col(&mut self, col: String) {
        if self.to_col != col {
            self.to_col = col;
            self.invalidate_overlap();
        }
    }

    /// Whether the builder holds two distinct tables and non-empty columns on both sides.
    #[must_use]
    pub fn can_submit(&self) -> bool {
        !self.from_table.is_empty()
            && !self.to_table.is_empty()
            && self.from_table != self.to_table
            && !self.from_col.is_empty()
            && !self.to_col.is_empty()
    }

    /// Emit [`Effect::AddJoin`] for the currently selected endpoints, or [`Effect::None`] if
    /// incomplete.
    #[must_use]
    pub fn submit(&self) -> Effect {
        if !self.can_submit() {
            return Effect::None;
        }
        Effect::AddJoin {
            from: self.from_table.clone(),
            from_col: self.from_col.clone(),
            to: self.to_table.clone(),
            to_col: self.to_col.clone(),
        }
    }

    /// Sample and cache distinct-value overlap for the currently selected pair over `dir`'s
    /// Protocol database whenever the selection changes.
    pub fn refresh_overlap(&mut self, dir: &Path) {
        if !self.can_submit() {
            self.invalidate_overlap();
            return;
        }
        let key = (
            self.from_table.clone(),
            self.from_col.clone(),
            self.to_table.clone(),
            self.to_col.clone(),
        );
        if self.overlap_for.as_ref() == Some(&key) {
            return;
        }
        self.overlap_pct = crate::model_pane::sample_pair_overlap_pct(
            dir,
            &self.from_table,
            &self.from_col,
            &self.to_table,
            &self.to_col,
        );
        self.overlap_for = Some(key);
    }

    fn invalidate_overlap(&mut self) {
        self.overlap_pct = None;
        self.overlap_for = None;
    }
}

fn pick_default_pair(from: &[String], to: &[String]) -> (String, String) {
    match from.iter().find(|c| to.contains(c)) {
        Some(c) => (c.clone(), c.clone()),
        None => (
            from.first().cloned().unwrap_or_default(),
            to.first().cloned().unwrap_or_default(),
        ),
    }
}

/// What a key or button asks of the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Nothing beyond the sheet.
    None,
    /// Perform these edits, in order, and close the sheet.
    Apply(Vec<ModelAction>),
    /// Add a new join from the inline `+ Add join` builder.
    AddJoin {
        from: String,
        from_col: String,
        to: String,
        to_col: String,
    },
    /// Close the sheet and inspect this join's profile in the model view.
    InspectProfile(String),
    /// Close the sheet and change nothing.
    Close,
}

/// Widget rects recorded while drawing [`Organise`], for end-to-end pointer tests.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OrganiseDrawn {
    /// Where each row's `Inspect profile` button was laid out, in row order.
    pub inspect_buttons: Vec<egui::Rect>,
    /// Where the inline builder's `Add` button was laid out, when present.
    pub add_button: Option<egui::Rect>,
}

/// The organise sheet: its rows, the cursor among them, and the inline `+ Add join` builder.
#[derive(Debug, Clone, PartialEq)]
pub struct Organise {
    /// The model's joins, in the model's order.
    pub rows: Vec<Row>,
    /// The row the keys act on.
    pub cursor: usize,
    /// Inline `+ Add join` builder at the foot of the list (present whenever 2+ materialised
    /// tables exist, including on 0-join models).
    pub builder: Option<OrganiseBuilder>,
    /// Protocol folder for live overlap sampling in the inline builder, when open over a run.
    pub protocol_dir: Option<PathBuf>,
    /// Button geometry drawn on the last frame.
    pub drawn: OrganiseDrawn,
}

impl Organise {
    /// The sheet over `model`'s joins, or `None` when the model has fewer than two tables and so
    /// no joins to organise.
    #[must_use]
    pub fn over(model: &Model) -> Option<Self> {
        Self::over_with_dir(model, None)
    }

    /// [`Self::over`] with an optional Protocol folder so the inline `+ Add join` builder seeds
    /// overlap-ranked default keys and computes live overlap percentages.
    #[must_use]
    pub fn over_with_dir(model: &Model, dir: Option<&Path>) -> Option<Self> {
        if model.datasets.len() < 2 {
            return None;
        }
        let rows = model
            .relationships
            .iter()
            .map(|r| {
                let kept = !is_proposal(r);
                Row {
                    relationship: r.name.clone(),
                    left_table: r.from.clone(),
                    right_table: r.to.clone(),
                    label: format!(
                        "{}.{} \u{2192} {}.{}",
                        r.from,
                        r.from_columns.join(", "),
                        r.to,
                        r.to_columns.join(", ")
                    ),
                    was_kept: kept,
                    kept,
                    match_pct: crate::model_pane::format_relationship_match_pct(r),
                    cardinality: r.meta.cardinality.clone(),
                    warning: r.meta.warning.clone(),
                }
            })
            .collect();
        let mut builder = OrganiseBuilder::from_model(model);
        if let (Some(d), Some(b)) = (dir, builder.as_mut()) {
            if let Some((fc, tc)) =
                crate::model_pane::sample_best_join_keys_in(d, model, &b.from_table, &b.to_table)
            {
                if b.columns_for(&b.from_table).contains(&fc)
                    && b.columns_for(&b.to_table).contains(&tc)
                {
                    b.from_col = fc;
                    b.to_col = tc;
                }
            }
            b.refresh_overlap(d);
        }
        Some(Self {
            rows,
            cursor: 0,
            builder,
            protocol_dir: dir.map(Path::to_path_buf),
            drawn: OrganiseDrawn::default(),
        })
    }

    /// Trigger inspecting the join profile for the row at `at`.
    #[must_use]
    pub fn inspect(&self, at: usize) -> Effect {
        self.rows.get(at).map_or(Effect::None, |r| {
            Effect::InspectProfile(r.relationship.clone())
        })
    }

    /// Answer the Browser-context verb `verb`. A verb the sheet does not answer does nothing.
    pub fn key(&mut self, verb: &str) -> Effect {
        match verb {
            MOVE_DOWN => {
                if self.cursor + 1 < self.rows.len() {
                    self.cursor += 1;
                }
                Effect::None
            }
            MOVE_UP => {
                self.cursor = self.cursor.saturating_sub(1);
                Effect::None
            }
            MARK_OR_ACCEPT => {
                self.toggle(self.cursor);
                Effect::None
            }
            GO_IN_OR_ADD | ADD => Effect::Apply(self.changes()),
            CLOSE => Effect::Close,
            _ => Effect::None,
        }
    }

    /// Answer a keystroke as the Browser context binds it. None of the sheet's verbs is a chord.
    pub fn press(&mut self, keystroke: &str) -> Effect {
        browser_verb(keystroke).map_or(Effect::None, |verb| self.key(verb))
    }

    /// Tick or untick the row at `at`, and put the cursor on it.
    pub fn toggle(&mut self, at: usize) {
        if let Some(row) = self.rows.get_mut(at) {
            row.kept = !row.kept;
            self.cursor = at;
        }
    }

    /// The rows as the shared join canvas draws them.
    #[must_use]
    pub fn canvas_joins(&self) -> Vec<CanvasJoin> {
        self.rows
            .iter()
            .map(|r| CanvasJoin {
                left_table: r.left_table.clone(),
                right_table: r.right_table.clone(),
                label: r.label.clone(),
                accepted: r.kept,
            })
            .collect()
    }

    /// The edits that turn the model's joins into the sheet's, in row order: Keep for each row
    /// ticked since it opened, Drop for each unticked.
    #[must_use]
    pub fn changes(&self) -> Vec<ModelAction> {
        self.rows
            .iter()
            .filter_map(|r| match (r.was_kept, r.kept) {
                (false, true) => Some(ModelAction::Keep(r.relationship.clone())),
                (true, false) => Some(ModelAction::Drop(r.relationship.clone())),
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources_browser::GO_UP;
    use brightfield_ossie::{DecidedBy, Grade};

    const RETAIL: &str =
        include_str!("../../brightfield-ossie/fixtures/retail_extract/model.ossie.yaml");

    /// Three tables, `a`, `b` and `c`, and three possible joins: `a_to_b` the analyst kept,
    /// `c_to_b` a proposal on two columns, and `a_to_b_2`, a second proposal between `a` and `b`.
    fn model() -> Model {
        let mut m = brightfield_ossie::read(RETAIL).unwrap();
        m.datasets.truncate(3);
        for (d, name) in m.datasets.iter_mut().zip(["a", "b", "c"]) {
            d.name = name.to_string();
        }
        let template = m.relationships[0].clone();
        let join = |name: &str, from: &str, fc: &[&str], to: &str, tc: &[&str], by| {
            let mut r = template.clone();
            r.name = name.to_string();
            r.from = from.to_string();
            r.to = to.to_string();
            r.from_columns = fc.iter().map(|c| (*c).to_string()).collect();
            r.to_columns = tc.iter().map(|c| (*c).to_string()).collect();
            r.meta.grade = Grade::Possible;
            r.meta.decided_by = by;
            r
        };
        m.relationships = vec![
            join("a_to_b", "a", &["b_id"], "b", &["id"], DecidedBy::Analyst),
            join(
                "c_to_b",
                "c",
                &["b_id", "region"],
                "b",
                &["id", "region"],
                DecidedBy::Dovetail,
            ),
            join(
                "a_to_b_2",
                "a",
                &["other_b"],
                "b",
                &["id"],
                DecidedBy::Dovetail,
            ),
        ];
        m
    }

    fn sheet() -> Organise {
        Organise::over(&model()).unwrap()
    }

    fn kept(s: &Organise) -> Vec<bool> {
        s.rows.iter().map(|r| r.kept).collect()
    }

    #[test]
    fn fewer_than_two_tables_has_nothing_to_organise() {
        let mut m = model();
        m.datasets.truncate(1);
        assert!(Organise::over(&m).is_none());
    }

    #[test]
    fn rows_open_ticked_as_decided() {
        let s = sheet();
        assert_eq!(kept(&s), vec![true, false, false]);
        assert_eq!(s.rows[1].label, "c.b_id, region \u{2192} b.id, region");
    }

    #[test]
    fn a_likely_join_discovery_found_is_already_the_models() {
        let mut m = model();
        m.relationships[1].meta.grade = Grade::Likely;
        let s = Organise::over(&m).unwrap();
        assert_eq!(kept(&s), vec![true, true, false]);
    }

    #[test]
    fn two_joins_between_the_same_tables_are_two_rows() {
        let mut s = sheet();
        let canvas = s.canvas_joins();
        assert_eq!(canvas.len(), 3);
        let between_a_and_b = canvas
            .iter()
            .filter(|j| j.left_table == "a" && j.right_table == "b")
            .count();
        assert_eq!(between_a_and_b, 2);
        s.toggle(2);
        assert_eq!(kept(&s), vec![true, false, true]);
    }

    #[test]
    fn space_and_enter_keep_a_proposal() {
        let mut s = sheet();
        assert_eq!(s.key(MOVE_DOWN), Effect::None);
        assert_eq!(s.key(MARK_OR_ACCEPT), Effect::None);
        assert_eq!(
            s.key(GO_IN_OR_ADD),
            Effect::Apply(vec![ModelAction::Keep("c_to_b".into())])
        );
    }

    #[test]
    fn unticking_a_kept_join_drops_it() {
        let mut s = sheet();
        s.toggle(0);
        assert_eq!(
            s.key(ADD),
            Effect::Apply(vec![ModelAction::Drop("a_to_b".into())])
        );
    }

    #[test]
    fn toggling_twice_applies_nothing() {
        let mut s = sheet();
        s.toggle(1);
        s.toggle(1);
        assert_eq!(s.key(GO_IN_OR_ADD), Effect::Apply(vec![]));
    }

    #[test]
    fn close_is_close_and_other_verbs_do_nothing() {
        let mut s = sheet();
        assert_eq!(s.key(CLOSE), Effect::Close);
        assert_eq!(s.key(GO_UP), Effect::None);
        assert_eq!(kept(&s), vec![true, false, false]);
        assert_eq!(s.cursor, 0);
    }

    #[test]
    fn press_resolves_in_the_browser_context() {
        let mut s = sheet();
        assert_eq!(s.press("space"), Effect::None);
        assert_eq!(kept(&s), vec![false, false, false]);
        assert_eq!(
            s.press("enter"),
            Effect::Apply(vec![ModelAction::Drop("a_to_b".into())])
        );
        assert_eq!(s.press("escape"), Effect::Close);
    }

    #[test]
    fn organise_builder_present_when_model_has_zero_joins_and_adds_join() {
        let mut m = model();
        m.datasets.truncate(2);
        m.relationships.clear();
        let mut s = Organise::over(&m).expect("two tables open the organise sheet");
        assert!(s.rows.is_empty());
        let builder = s
            .builder
            .as_mut()
            .expect("inline add-join builder is present even with zero joins");
        assert_eq!(builder.tables.len(), 2);
        assert_ne!(builder.from_table, builder.to_table);
        assert!(!builder.from_col.is_empty());
        assert!(!builder.to_col.is_empty());
        assert!(builder.can_submit());
        assert_eq!(
            builder.submit(),
            Effect::AddJoin {
                from: builder.from_table.clone(),
                from_col: builder.from_col.clone(),
                to: builder.to_table.clone(),
                to_col: builder.to_col.clone(),
            }
        );
    }

    #[test]
    fn organise_rows_carry_match_pct_cardinality_warning_and_inspect_profile() {
        let mut m = model();
        m.relationships[0].meta.verified = brightfield_ossie::Verified::Full;
        m.relationships[0].meta.evidence.value_overlap = 0.94;
        m.relationships[0].meta.evidence.child_rows = 100;
        m.relationships[0].meta.evidence.orphans = 6;
        m.relationships[0].meta.cardinality = "N:1".to_string();
        m.relationships[0].meta.warning = Some("6 unmatched rows".to_string());
        m.relationships[1].meta.verified = brightfield_ossie::Verified::Unmeasured;
        m.relationships[1].meta.evidence.child_rows = 0;
        m.relationships[1].meta.cardinality = "1:1".to_string();
        m.relationships[1].meta.warning = None;

        let s = Organise::over(&m).expect("sheet opens");
        assert_eq!(s.rows[0].match_pct.as_deref(), Some("94%"));
        assert_eq!(s.rows[0].cardinality, "N:1");
        assert_eq!(s.rows[0].warning.as_deref(), Some("6 unmatched rows"));
        assert_eq!(s.rows[1].match_pct, None);
        assert_eq!(s.rows[1].cardinality, "1:1");
        assert_eq!(s.rows[1].warning, None);
        assert_eq!(s.inspect(0), Effect::InspectProfile("a_to_b".into()));
        assert_eq!(s.inspect(99), Effect::None);
    }
}
