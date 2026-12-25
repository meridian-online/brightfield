//! Collapsible 3-column Join Profile workbench widget, 1-line collapsed summary
//! strip, inline key-cleaning controls, and Join Grid diagnostic tab strip.
//!
//! Colours resolve from `meridian_design::semantic` and
//! `meridian_design::scales` through [`brightfield_workbench::chrome::colour`],
//! box-model measures come from `meridian_design::{spacing, radius}`, and
//! floating popovers render through [`meridian_egui::Popover::show`].

use std::collections::BTreeMap;
use std::f32::consts::PI;

use brightfield_engine::join_profile::{
    tab_mode, JoinClause, JoinCleaningSpec, JoinGridTab, JoinKeyMapping, JoinKind,
    JoinNormaliseFlags, JoinProfile, ProfileScope, TabMode, UnmatchedKeyEntry,
};
use brightfield_workbench::chrome;
use meridian_design::{radius, scales, semantic, spacing, Role};
use meridian_egui::{Anchor, Popover};

use crate::design::Mode;
use crate::join_sql::CleanSide;
use crate::model_pane::format_overlap_pct;
use crate::protocol::mono_font;

/// Default height of the expanded Join Profile workbench, in logical points.
pub const DEFAULT_WORKBENCH_HEIGHT: f32 = 210.0;

/// Minimum user-resized height of the expanded Join Profile workbench.
pub const MIN_WORKBENCH_HEIGHT: f32 = 165.0;

/// Maximum user-resized height of the expanded Join Profile workbench.
pub const MAX_WORKBENCH_HEIGHT: f32 = 320.0;
/// The room the Changes bar takes under the three columns.
const CHANGES_BAR_HEIGHT: f32 = spacing::ROW_GRID + spacing::SPACE_2 + 1.0;

/// Height of the collapsed 1-line Join Profile strip, in logical points.
pub const COLLAPSED_STRIP_HEIGHT: f32 = 28.0;

/// Note shown in Columns 2 and 3 when an advanced SQL `ON` condition is active.
pub const CUSTOM_CONDITION_KEY_NOTE: &str =
    "Key-value lists apply to equality clauses; use L / R tabs to inspect unmatched rows";

/// Note shown in Columns 2 and 3 for a Cartesian cross join.
pub const CROSS_KEY_NOTE: &str = "Cross joins have no join keys.";

/// Context in which the Join Profile workbench is hosted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinWorkbenchMode {
    /// Inspecting or editing a relationship edge on the Model pane.
    ModelEdge {
        relationship: String,
        is_proposal: bool,
        materialised_step: Option<String>,
        schema_warning: Option<String>,
    },
    /// Authoring a live unsaved join draft above the Grid.
    GridDraft,
    /// Editing an existing materialised join step in place above the Grid.
    GridCommitted {
        step_name: String,
        dirty: bool,
        schema_warning: Option<String>,
    },
}

/// Clickable segment of the Summary of Join Results stacked bars.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BarSlice {
    LeftIncluded,
    LeftExcluded,
    RightIncluded,
    RightExcluded,
}

/// Active key-value cross-filter selected from Column 2 or Column 3.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyFilter {
    pub side: CleanSide,
    /// `None` selects NULL-key rows; `Some(v)` selects that display value.
    pub value: Option<String>,
    /// Raw per-clause key values when non-NULL.
    pub key_values: Vec<String>,
    /// Whether this filter was picked from the `Matched keys` section (rather
    /// than unmatched keys or NULL keys).
    pub matched: bool,
}

/// Open state of the inline key-mapping / exclusion popover.
#[derive(Debug, Clone, PartialEq)]
pub struct MappingPopoverState {
    pub side: CleanSide,
    pub column: String,
    pub from_value: String,
    pub custom_target: String,
    pub anchor: egui::Rect,
}

/// Mutable state of one Join Profile workbench instance.
#[derive(Debug, Clone, PartialEq)]
pub struct JoinWorkbenchState {
    pub left_table: String,
    pub right_table: String,
    pub kind: JoinKind,
    pub clauses: Vec<JoinClause>,
    pub advanced_condition: Option<String>,
    pub show_advanced_condition: bool,
    pub prefix: String,
    pub cleaning: JoinCleaningSpec,
    pub expanded: bool,
    pub height: f32,
    pub active_tab: JoinGridTab,
    pub bar_filter: Option<BarSlice>,
    pub key_filter: Option<KeyFilter>,
    pub mapping_popover: Option<MappingPopoverState>,
    pub profile: Option<JoinProfile>,
    pub loading: bool,
    pub error: Option<String>,
}

impl JoinWorkbenchState {
    /// The height the expanded workbench takes: the height the person set,
    /// held to the host's `cap`, plus the Changes bar when a key fix is on.
    /// The bar adds to the panel, so the columns above it keep what they
    /// showed.
    pub(crate) fn expanded_height(&self, cap: f32) -> f32 {
        let set = self
            .height
            .clamp(MIN_WORKBENCH_HEIGHT, MAX_WORKBENCH_HEIGHT)
            .min(cap);
        if self.cleaning.is_empty() {
            set
        } else {
            set + CHANGES_BAR_HEIGHT
        }
    }

    /// Construct a new expanded Join Profile workbench state with default height.
    #[must_use]
    pub fn new(
        left_table: impl Into<String>,
        right_table: impl Into<String>,
        kind: JoinKind,
        clauses: Vec<JoinClause>,
    ) -> Self {
        Self {
            left_table: left_table.into(),
            right_table: right_table.into(),
            kind,
            clauses,
            advanced_condition: None,
            show_advanced_condition: false,
            prefix: String::new(),
            cleaning: JoinCleaningSpec::default(),
            expanded: true,
            height: DEFAULT_WORKBENCH_HEIGHT,
            active_tab: JoinGridTab::All,
            bar_filter: None,
            key_filter: None,
            mapping_popover: None,
            profile: None,
            loading: false,
            error: None,
        }
    }

    /// Show why the join could not be profiled. The profile of the join as it
    /// was before the change goes, since its counts are no longer true and the
    /// workbench draws a profile ahead of an error
    /// (`a_profile_error_replaces_the_previous_profile`).
    pub fn show_profile_error(&mut self, error: String) {
        self.profile = None;
        self.error = Some(error);
    }

    /// Whether this join uses DuckDB's `USING` layout (equality clauses with
    /// matching left and right column names, merging the join keys into one
    /// output column).
    #[must_use]
    pub fn uses_using_layout(&self) -> bool {
        self.advanced_condition.is_none()
            && !self.clauses.is_empty()
            && self
                .clauses
                .iter()
                .all(|c| c.left_column.eq_ignore_ascii_case(&c.right_column))
    }

    /// Effective Grid tab mode for `tab`, routing `USING`-layout tabs that
    /// would need a NULL-probe column through exact `SEMI`/`ANTI` read-only
    /// sub-grids so key-only right tables and matched rows with NULL payload
    /// columns stay accurate, while keeping whole-output tabs (`INNER`/`SEMI`
    /// `Matched`, `ANTI` `LeftUnmatched`) as live `SurvivingSlice` views
    /// (`using_layout_non_all_tabs_route_to_exact_subgrid`).
    #[must_use]
    pub fn effective_tab_mode(&self, tab: JoinGridTab) -> TabMode {
        let base = tab_mode(self.kind, tab);
        let needs_probe = matches!(
            (self.kind, tab),
            (
                JoinKind::Left,
                JoinGridTab::Matched | JoinGridTab::LeftUnmatched
            ) | (
                JoinKind::Right,
                JoinGridTab::Matched | JoinGridTab::RightUnmatched
            ) | (
                JoinKind::Full,
                JoinGridTab::Matched | JoinGridTab::LeftUnmatched | JoinGridTab::RightUnmatched
            )
        );
        if base == TabMode::SurvivingSlice && needs_probe && self.uses_using_layout() {
            TabMode::ReadOnlySubGrid
        } else {
            base
        }
    }

    /// Whether a non-empty custom SQL `ON` condition is currently active.
    #[must_use]
    pub fn is_custom_condition_active(&self) -> bool {
        self.kind.needs_keys()
            && self
                .advanced_condition
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
    }

    /// Concise human-readable clause summary (`orders.country = countries.code`).
    #[must_use]
    pub fn clause_summary(&self) -> String {
        if self.kind == JoinKind::Cross {
            return format!("{} \u{00d7} {}", self.left_table, self.right_table);
        }
        if let Some(cond) = self
            .advanced_condition
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return cond.to_string();
        }
        if self.clauses.is_empty() {
            return format!("{} = {}", self.left_table, self.right_table);
        }
        self.clauses
            .iter()
            .map(|c| {
                format!(
                    "{}.{} = {}.{}",
                    self.left_table, c.left_column, self.right_table, c.right_column
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Title text for the expanded workbench top bar.
    #[must_use]
    pub fn workbench_title(&self) -> String {
        if self.kind == JoinKind::Cross {
            format!(
                "Join Profile: {} \u{00d7} {}",
                self.left_table, self.right_table
            )
        } else if self.is_custom_condition_active() {
            format!(
                "Join Profile: {} \u{22c8} {}",
                self.left_table, self.right_table
            )
        } else {
            format!("Join Profile: {}", self.clause_summary())
        }
    }
}

/// User intent emitted by the Join Profile workbench, collapsed strip, or tab bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinWorkbenchAction {
    SetKind(JoinKind),
    SetClauses(Vec<JoinClause>),
    SetAdvancedCondition(Option<String>),
    SetPrefix(String),
    SetNormalise(JoinNormaliseFlags),
    AddMapping {
        side: CleanSide,
        mapping: JoinKeyMapping,
    },
    RemoveMapping {
        side: CleanSide,
        column: String,
        from: String,
    },
    ExcludeValue {
        side: CleanSide,
        column: String,
        value: String,
    },
    RemoveExcludedValue {
        side: CleanSide,
        column: String,
        value: String,
    },
    SetExcludeNulls {
        side: CleanSide,
        exclude: bool,
    },
    UndoAllCleaning,
    ToggleBarFilter(Option<BarSlice>),
    ToggleKeyFilter(Option<KeyFilter>),
    MaterialiseStep,
    OpenStep(String),
    KeepJoin,
    DropJoin,
    ShowInFile,
    ApplyInPlace,
    ConfirmSchemaBreakingApply,
    CancelSchemaBreakingApply,
    CommitDraft,
    CancelDraft,
    SelectTab(JoinGridTab),
    OpenSourceTable(String),
    DeduplicateTable(String),
    ToggleExpanded(bool),
}

/// Recorded visual and interactive telemetry from one frame of [`draw_workbench`]
/// or [`draw_collapsed_strip`].
#[derive(Debug, Clone, PartialEq)]
pub struct JoinWorkbenchDrawn {
    pub rect: egui::Rect,
    pub title: Option<String>,
    pub collapsed_strip_text: Option<String>,
    pub verification_badge: Option<String>,
    pub cardinality_pill: Option<String>,
    pub unmatched_pill: Option<String>,
    pub prefix_shown: bool,
    pub venn_kinds: Vec<(JoinKind, egui::Rect)>,
    /// Each drawn key picker: its side, the column it shows and its rect.
    pub key_pickers: Vec<(CleanSide, String, egui::Rect)>,
    pub summary_bars: Vec<(BarSlice, String, egui::Rect)>,
    pub fanout_warning: Option<String>,
    /// The reason drawn when the join could not be profiled.
    pub profile_error: Option<String>,
    pub normalise_chips: Vec<(String, egui::Rect)>,
    pub normalise_recovery_badge: Option<(String, egui::Rect)>,
    pub left_column_note: Option<String>,
    pub right_column_note: Option<String>,
    pub left_unmatched_keys: Vec<String>,
    pub right_unmatched_keys: Vec<String>,
    pub map_buttons: Vec<(String, String, egui::Rect)>,
    pub edit_buttons: Vec<(CleanSide, String, egui::Rect)>,
    pub exclude_nulls_toggles: Vec<(CleanSide, egui::Rect)>,
    /// The popover's suggestions, by target value.
    pub popover_suggestions: Vec<(String, egui::Rect)>,
    pub popover_exclude_button: Option<egui::Rect>,
    pub changes_bar_text: Option<String>,
    pub action_buttons: Vec<(String, egui::Rect)>,
    pub schema_warning_bar: Option<String>,
}

impl Default for JoinWorkbenchDrawn {
    fn default() -> Self {
        Self {
            rect: egui::Rect::NOTHING,
            title: None,
            collapsed_strip_text: None,
            verification_badge: None,
            cardinality_pill: None,
            unmatched_pill: None,
            prefix_shown: false,
            venn_kinds: Vec::new(),
            key_pickers: Vec::new(),
            summary_bars: Vec::new(),
            fanout_warning: None,
            profile_error: None,
            normalise_chips: Vec::new(),
            normalise_recovery_badge: None,
            left_column_note: None,
            right_column_note: None,
            left_unmatched_keys: Vec::new(),
            right_unmatched_keys: Vec::new(),
            map_buttons: Vec::new(),
            edit_buttons: Vec::new(),
            exclude_nulls_toggles: Vec::new(),
            popover_suggestions: Vec::new(),
            popover_exclude_button: None,
            changes_bar_text: None,
            action_buttons: Vec::new(),
            schema_warning_bar: None,
        }
    }
}

/// Recorded visual and interactive telemetry from one frame of [`draw_join_grid_tabs`].
#[derive(Debug, Clone, PartialEq)]
pub struct JoinGridTabsDrawn {
    pub rect: egui::Rect,
    pub tabs: Vec<(JoinGridTab, String, egui::Rect)>,
    pub read_only_subgrid: bool,
    pub readonly_banner_text: Option<String>,
    pub banner_buttons: Vec<(String, egui::Rect)>,
}

impl Default for JoinGridTabsDrawn {
    fn default() -> Self {
        Self {
            rect: egui::Rect::NOTHING,
            tabs: Vec::new(),
            read_only_subgrid: false,
            readonly_banner_text: None,
            banner_buttons: Vec::new(),
        }
    }
}

/// Token-derived colours for one theme mode, resolved from `meridian_design`
/// into egui via [`chrome::colour`].
#[derive(Clone, Copy)]
struct Palette {
    surface_raised: egui::Color32,
    surface_sunken: egui::Color32,
    surface_header: egui::Color32,
    border_subtle: egui::Color32,
    border_default: egui::Color32,
    border_focus: egui::Color32,
    divider: egui::Color32,
    text_primary: egui::Color32,
    text_secondary: egui::Color32,
    text_muted: egui::Color32,
    selected_bg: egui::Color32,
    accent_wash: egui::Color32,
    accent_ink: egui::Color32,
    venn_fill: egui::Color32,
    venn_fill_soft: egui::Color32,
    venn_stroke_active: egui::Color32,
    venn_stroke_muted: egui::Color32,
    danger_solid: egui::Color32,
    danger_wash: egui::Color32,
    danger_border: egui::Color32,
    danger_ink: egui::Color32,
    warning_wash: egui::Color32,
    warning_border: egui::Color32,
    warning_ink: egui::Color32,
    success_wash: egui::Color32,
    success_border: egui::Color32,
    success_ink: egui::Color32,
    info_wash: egui::Color32,
    info_border: egui::Color32,
    info_ink: egui::Color32,
    tab_bar_bg: egui::Color32,
    tab_active_bar: egui::Color32,
}

impl Palette {
    fn from_mode(mode: Mode) -> Self {
        let dark = mode.is_dark();
        let sem = semantic(dark);
        let red = if dark {
            scales::RED_DARK
        } else {
            scales::RED_LIGHT
        };
        let amber = if dark {
            scales::AMBER_DARK
        } else {
            scales::AMBER_LIGHT
        };
        let green = if dark {
            scales::GREEN_DARK
        } else {
            scales::GREEN_LIGHT
        };
        let blue = if dark {
            scales::BLUE_DARK
        } else {
            scales::BLUE_LIGHT
        };
        let maritime = if dark {
            scales::MARITIME_DARK
        } else {
            scales::MARITIME_LIGHT
        };
        let gray = if dark {
            scales::GRAY_DARK
        } else {
            scales::GRAY_LIGHT
        };

        Self {
            surface_raised: chrome::colour(sem.surfaces.raised),
            surface_sunken: chrome::colour(sem.surfaces.sunken),
            surface_header: chrome::colour(sem.surfaces.header),
            border_subtle: chrome::colour(sem.borders.subtle),
            border_default: chrome::colour(sem.borders.default_),
            border_focus: chrome::colour(sem.borders.focus),
            divider: chrome::colour(sem.borders.divider),
            text_primary: chrome::colour(sem.text.primary),
            text_secondary: chrome::colour(sem.text.secondary),
            text_muted: chrome::colour(sem.text.muted),
            selected_bg: chrome::colour(sem.rows.selected_background),
            accent_wash: chrome::colour(maritime[2]),
            accent_ink: chrome::colour(maritime[10]),
            venn_fill: chrome::colour(maritime[4]),
            venn_fill_soft: chrome::colour(maritime[2]),
            venn_stroke_active: chrome::colour(maritime[8]),
            venn_stroke_muted: chrome::colour(gray[7]),
            danger_solid: chrome::colour(sem.role(Role::Danger).background.base),
            danger_wash: chrome::colour(red[2]),
            danger_border: chrome::colour(red[6]),
            danger_ink: chrome::colour(red[10]),
            warning_wash: chrome::colour(amber[2]),
            warning_border: chrome::colour(amber[6]),
            warning_ink: chrome::colour(amber[10]),
            success_wash: chrome::colour(green[2]),
            success_border: chrome::colour(green[6]),
            success_ink: chrome::colour(green[10]),
            info_wash: chrome::colour(blue[2]),
            info_border: chrome::colour(blue[6]),
            info_ink: chrome::colour(blue[10]),
            tab_bar_bg: chrome::colour(sem.tabs.bar_background),
            tab_active_bar: chrome::colour(sem.tabs.active_bar),
        }
    }
}

/// Shared read-only context passed to internal workbench section drawers.
struct WorkbenchCtx<'a> {
    mode_ctx: &'a JoinWorkbenchMode,
    left_cols: &'a [String],
    right_cols: &'a [String],
    pal: Palette,
}

/// Mutable output accumulators passed through internal workbench drawers.
struct DrawOut<'a> {
    actions: &'a mut Vec<JoinWorkbenchAction>,
    drawn: &'a mut JoinWorkbenchDrawn,
}

/// Format an unsigned integer with comma thousands separators (`2148` -> `"2,148"`).
#[must_use]
pub fn format_int(n: u64) -> String {
    let raw = n.to_string();
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len() + raw.len() / 3);
    for (idx, &b) in bytes.iter().enumerate() {
        if idx > 0 && (bytes.len() - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

fn plural<'a>(count: u64, singular: &'a str, plural_word: &'a str) -> &'a str {
    if count == 1 {
        singular
    } else {
        plural_word
    }
}

/// Whether `profile` has an unresolved unmatched-row warning for `kind`.
fn has_unmatched_warning(profile: &JoinProfile, kind: JoinKind) -> bool {
    match kind {
        JoinKind::Left | JoinKind::Inner | JoinKind::Semi => profile.left_unmatched_rows > 0,
        JoinKind::Right => profile.right_unmatched_rows > 0,
        JoinKind::Full => profile.left_unmatched_rows > 0 || profile.right_unmatched_rows > 0,
        JoinKind::Anti | JoinKind::Cross => false,
    }
}

/// Unmatched summary metrics `(distinct_values, unmatched_rows, match_pct, complete, target_tab)`
/// for `kind`.
fn unmatched_metrics(profile: &JoinProfile, kind: JoinKind) -> (u64, u64, f64, bool, JoinGridTab) {
    match kind {
        JoinKind::Right => (
            profile.right_unmatched_distinct,
            profile.right_unmatched_rows,
            profile.right_match_pct(),
            profile.right_unmatched_rows == 0 && profile.right_total_rows > 0,
            JoinGridTab::RightUnmatched,
        ),
        JoinKind::Full => {
            let total = profile
                .left_total_rows
                .saturating_add(profile.right_total_rows);
            let matched = profile
                .left_matched_rows
                .saturating_add(profile.right_matched_rows);
            let pct = if total == 0 {
                0.0
            } else {
                (matched as f64 / total as f64) * 100.0
            };
            let distinct = profile
                .left_unmatched_distinct
                .saturating_add(profile.right_unmatched_distinct);
            let rows = profile
                .left_unmatched_rows
                .saturating_add(profile.right_unmatched_rows);
            let tab = if profile.left_unmatched_rows >= profile.right_unmatched_rows {
                JoinGridTab::LeftUnmatched
            } else {
                JoinGridTab::RightUnmatched
            };
            (distinct, rows, pct, rows == 0 && total > 0, tab)
        }
        JoinKind::Left | JoinKind::Inner | JoinKind::Semi | JoinKind::Anti | JoinKind::Cross => (
            profile.left_unmatched_distinct,
            profile.left_unmatched_rows,
            profile.left_match_pct(),
            profile.left_unmatched_rows == 0 && profile.left_total_rows > 0,
            JoinGridTab::LeftUnmatched,
        ),
    }
}

/// Fan-out summary details `(input_rows, output_rows, dup_keys, dup_table, dup_col, extra_rows)`.
fn fanout_details<'a>(
    state: &'a JoinWorkbenchState,
    profile: &JoinProfile,
) -> (u64, u64, u64, &'a str, &'a str, u64) {
    let extra = profile.extra_rows_for(state.kind);
    match state.kind {
        JoinKind::Right => {
            let col = state
                .clauses
                .first()
                .map_or("key", |c| c.left_column.as_str());
            (
                profile.right_total_rows,
                profile.output_rows,
                profile.left_duplicate_keys,
                state.left_table.as_str(),
                col,
                extra,
            )
        }
        _ => {
            let col = state
                .clauses
                .first()
                .map_or("key", |c| c.right_column.as_str());
            (
                profile.left_total_rows,
                profile.output_rows,
                profile.right_duplicate_keys,
                state.right_table.as_str(),
                col,
                extra,
            )
        }
    }
}

/// Intersect `rect` with `ui.clip_rect()` and return `Some(clip)` only when the
/// visible intersection has positive width and height.
fn clipped_rect(ui: &egui::Ui, rect: egui::Rect) -> Option<egui::Rect> {
    let clip = rect.intersect(ui.clip_rect());
    clip.is_positive().then_some(clip)
}

/// Whether the duplicate-key diagnostic tab and duplicate-key actions are
/// available for `state` and `profile`.
///
/// Requires `DuplicateKeys` to be non-hidden for `state.kind`, no active custom
/// SQL condition, and at least one duplicate key on the multiplying side.
fn duplicate_keys_available(state: &JoinWorkbenchState, profile: &JoinProfile) -> bool {
    if tab_mode(state.kind, JoinGridTab::DuplicateKeys) == TabMode::Hidden {
        return false;
    }
    if state.is_custom_condition_active() || profile.is_custom_condition {
        return false;
    }
    let dup_count = match state.kind {
        JoinKind::Right => profile.left_duplicate_keys,
        _ => profile.right_duplicate_keys,
    };
    dup_count > 0
}

/// Reset `state.active_tab` to `All` whenever the current tab is hidden or
/// refers to `DuplicateKeys` when duplicate-key diagnostics are unavailable.
fn reconcile_active_tab(state: &mut JoinWorkbenchState) {
    let invalid = tab_mode(state.kind, state.active_tab) == TabMode::Hidden
        || (state.active_tab == JoinGridTab::DuplicateKeys
            && !state
                .profile
                .as_ref()
                .is_some_and(|p| duplicate_keys_available(state, p)));
    if invalid {
        state.active_tab = JoinGridTab::All;
    }
}

fn verification_badge_text(scope: ProfileScope) -> &'static str {
    match scope {
        ProfileScope::VerifiedFullData => "Verified on full data",
        ProfileScope::DraftPreview => "Preview sample",
    }
}

fn draw_pill(
    ui: &mut egui::Ui,
    text: &str,
    fill: egui::Color32,
    border: egui::Color32,
    ink: egui::Color32,
) -> egui::Response {
    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, border))
        .corner_radius(radius::CHIP)
        .inner_margin(egui::Margin::symmetric(
            spacing::SPACE_3 as i8,
            spacing::SPACE_1 as i8,
        ))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).small().color(ink))
        })
        .response
}

fn draw_action_button(
    ui: &mut egui::Ui,
    label: &str,
    primary: bool,
    pal: Palette,
    out: &mut DrawOut<'_>,
) -> egui::Response {
    let mut btn = egui::Button::new(egui::RichText::new(label).small().color(if primary {
        pal.accent_ink
    } else {
        pal.text_primary
    }))
    .small();
    if primary {
        btn = btn
            .fill(pal.accent_wash)
            .stroke(egui::Stroke::new(1.0, pal.border_focus));
    }
    let resp = ui.add(btn);
    if let Some(clip) = clipped_rect(ui, resp.rect) {
        out.drawn.action_buttons.push((label.to_string(), clip));
    }
    resp
}

/// Draw the collapsed 1-line Join Profile strip into `ui`.
pub fn draw_collapsed_strip(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    theme: Mode,
) -> (Vec<JoinWorkbenchAction>, JoinWorkbenchDrawn) {
    let pal = Palette::from_mode(theme);
    let mut actions = Vec::new();
    let mut drawn = JoinWorkbenchDrawn::default();

    enum StripTone {
        Clean,
        Warning,
        Danger,
    }

    let (tone, summary, secondary_action): (StripTone, String, Option<(String, JoinGridTab)>) =
        if let Some(p) = &state.profile {
            if p.has_fanout_warning(state.kind) {
                let (in_rows, out_rows, dup_keys, dup_table, dup_col, extra) =
                    fanout_details(state, p);
                if duplicate_keys_available(state, p) {
                    let text = format!(
                        "Row multiplication: {} -> {} rows ({:.2}x) \u{00b7} {} duplicate {} in {dup_table}.{dup_col} (+{} extra {})",
                        format_int(in_rows),
                        format_int(out_rows),
                        p.matched_fanout_ratio,
                        format_int(dup_keys),
                        plural(dup_keys, "key", "keys"),
                        format_int(extra),
                        plural(extra, "row", "rows"),
                    );
                    (
                        StripTone::Danger,
                        text,
                        Some(("Inspect duplicates".to_string(), JoinGridTab::DuplicateKeys)),
                    )
                } else {
                    let text = format!(
                        "Row multiplication: {} -> {} rows ({:.2}x) \u{00b7} +{} extra {}",
                        format_int(in_rows),
                        format_int(out_rows),
                        p.matched_fanout_ratio,
                        format_int(extra),
                        plural(extra, "row", "rows"),
                    );
                    (StripTone::Danger, text, None)
                }
            } else if has_unmatched_warning(p, state.kind) {
                let (distinct, rows, pct, complete, tab) = unmatched_metrics(p, state.kind);
                let pct_str = format_overlap_pct(pct, complete);
                let clauses = state.clause_summary();
                let text = format!(
                    "Join quality: {} on {clauses} \u{00b7} {pct_str} matched \u{00b7} {} unmatched {} ({} {}) \u{00b7} {} ({:.2}x)",
                    state.kind.sql_keyword(),
                    format_int(distinct),
                    plural(distinct, "value", "values"),
                    format_int(rows),
                    plural(rows, "row", "rows"),
                    p.cardinality.label(),
                    p.matched_fanout_ratio,
                );
                (
                    StripTone::Warning,
                    text,
                    Some((format!("Show unmatched ({})", format_int(rows)), tab)),
                )
            } else if state.kind == JoinKind::Cross {
                let text = format!(
                    "Join: {} \u{00b7} Cartesian \u{00b7} {} output {}",
                    state.clause_summary(),
                    format_int(p.output_rows),
                    plural(p.output_rows, "row", "rows"),
                );
                (StripTone::Clean, text, None)
            } else {
                let (_, _, pct, complete, _) = unmatched_metrics(p, state.kind);
                let pct_str = format_overlap_pct(pct, complete);
                let text = format!(
                    "Join: {} \u{00b7} {pct_str} matched \u{00b7} {} ({:.2}x)",
                    state.clause_summary(),
                    p.cardinality.label(),
                    p.matched_fanout_ratio,
                );
                (StripTone::Clean, text, None)
            }
        } else if state.loading {
            (
                StripTone::Clean,
                format!(
                    "Join: {} \u{00b7} Profiling join\u{2026}",
                    state.clause_summary()
                ),
                None,
            )
        } else if let Some(err) = &state.error {
            (
                StripTone::Danger,
                format!(
                    "Join: {} \u{00b7} Profile error: {err}",
                    state.clause_summary()
                ),
                None,
            )
        } else {
            (
                StripTone::Clean,
                format!("Join: {}", state.clause_summary()),
                None,
            )
        };

    let (fill, border, ink) = match tone {
        StripTone::Clean => (pal.surface_header, pal.border_subtle, pal.text_primary),
        StripTone::Warning => (pal.warning_wash, pal.warning_border, pal.warning_ink),
        StripTone::Danger => (pal.danger_wash, pal.danger_border, pal.danger_ink),
    };

    drawn.collapsed_strip_text = Some(summary.clone());

    let frame_resp = egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, border))
        .corner_radius(radius::NONE)
        .inner_margin(egui::Margin::symmetric(
            spacing::SPACE_4 as i8,
            spacing::SPACE_1 as i8,
        ))
        .show(ui, |ui| {
            ui.set_min_height(COLLAPSED_STRIP_HEIGHT - spacing::SPACE_2);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = spacing::SPACE_3;
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut out = DrawOut {
                        actions: &mut actions,
                        drawn: &mut drawn,
                    };
                    if draw_action_button(ui, "Expand Join Profile", false, pal, &mut out).clicked()
                    {
                        state.expanded = true;
                        out.actions.push(JoinWorkbenchAction::ToggleExpanded(true));
                    }
                    if let Some((btn_label, target_tab)) = secondary_action {
                        if draw_action_button(ui, &btn_label, false, pal, &mut out).clicked() {
                            state.active_tab = target_tab;
                            out.actions.push(JoinWorkbenchAction::SelectTab(target_tab));
                        }
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(&summary).small().color(ink))
                                .truncate(),
                        );
                    });
                });
            });
        });

    drawn.rect = frame_resp.response.rect;
    (actions, drawn)
}

/// Draw the expanded 3-column Join Profile workbench into `ui`.
pub fn draw_workbench(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    mode_ctx: &JoinWorkbenchMode,
    left_cols: &[String],
    right_cols: &[String],
    theme: Mode,
) -> (Vec<JoinWorkbenchAction>, JoinWorkbenchDrawn) {
    let pal = Palette::from_mode(theme);
    let mut actions = Vec::new();
    let mut drawn = JoinWorkbenchDrawn::default();

    state.height = state
        .height
        .clamp(MIN_WORKBENCH_HEIGHT, MAX_WORKBENCH_HEIGHT);
    // Where the host has less room than this, the columns give way and the
    // Changes bar stays.
    let total_height = state
        .expanded_height(f32::INFINITY)
        .min(ui.available_height());
    let ctx = WorkbenchCtx {
        mode_ctx,
        left_cols,
        right_cols,
        pal,
    };

    let docked_bottom = matches!(mode_ctx, JoinWorkbenchMode::ModelEdge { .. });
    let draw_resize_divider = |ui: &mut egui::Ui, state: &mut JoinWorkbenchState| -> egui::Rect {
        let (divider_rect, divider_resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width().max(1.0), spacing::SPACE_3),
            egui::Sense::drag(),
        );
        let divider_resp = divider_resp.on_hover_cursor(egui::CursorIcon::ResizeVertical);
        if divider_resp.dragged() {
            let delta = if docked_bottom {
                -divider_resp.drag_delta().y
            } else {
                divider_resp.drag_delta().y
            };
            state.height = (state.height + delta).clamp(MIN_WORKBENCH_HEIGHT, MAX_WORKBENCH_HEIGHT);
        }
        let handle_col = if divider_resp.hovered() || divider_resp.dragged() {
            pal.border_focus
        } else {
            pal.border_subtle
        };
        let mid_y = divider_rect.center().y;
        ui.painter().line_segment(
            [
                egui::pos2(divider_rect.left(), mid_y),
                egui::pos2(divider_rect.right(), mid_y),
            ],
            egui::Stroke::new(1.0, handle_col),
        );
        let grip_half = spacing::SPACE_5;
        ui.painter().line_segment(
            [
                egui::pos2(divider_rect.center().x - grip_half, mid_y),
                egui::pos2(divider_rect.center().x + grip_half, mid_y),
            ],
            egui::Stroke::new(2.0, handle_col),
        );
        divider_rect
    };

    let (frame_rect, divider_rect) = ui
        .scope(|ui| {
            ui.spacing_mut().item_spacing.y = spacing::SPACE_0;

            let top_divider = docked_bottom.then(|| draw_resize_divider(ui, state));

            let frame_resp = egui::Frame::new()
                .fill(pal.surface_raised)
                .stroke(egui::Stroke::new(1.0, pal.border_subtle))
                .corner_radius(radius::NONE)
                .inner_margin(egui::Margin::symmetric(
                    spacing::SPACE_4 as i8,
                    spacing::SPACE_1 as i8,
                ))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = spacing::SPACE_1;
                    let mut out = DrawOut {
                        actions: &mut actions,
                        drawn: &mut drawn,
                    };

                    let content_top = ui.cursor().top();
                    draw_top_bar(ui, state, &ctx, &mut out);

                    let schema_warning = match mode_ctx {
                        JoinWorkbenchMode::GridCommitted { schema_warning, .. }
                        | JoinWorkbenchMode::ModelEdge { schema_warning, .. } => {
                            schema_warning.as_deref()
                        }
                        JoinWorkbenchMode::GridDraft => None,
                    };
                    if let Some(warn) = schema_warning {
                        draw_schema_warning_bar(ui, warn, pal, &mut out);
                    }

                    paint_horizontal_rule(ui, pal.divider);

                    let used_top = (ui.cursor().top() - content_top).max(0.0);
                    let had_changes_bar = !state.cleaning.is_empty();
                    let foot_budget = if had_changes_bar {
                        CHANGES_BAR_HEIGHT
                    } else {
                        spacing::SPACE_0
                    };
                    let outer_chrome = 2.0 * spacing::SPACE_1 + spacing::SPACE_3 + 2.0;
                    let inner_budget = (total_height - outer_chrome).max(0.0);
                    let body_height = (inner_budget - used_top - foot_budget).max(40.0);

                    draw_three_columns(ui, state, &ctx, body_height, &mut out);

                    let has_changes_bar = !state.cleaning.is_empty();
                    if has_changes_bar {
                        paint_horizontal_rule(ui, pal.divider);
                        draw_changes_bar(ui, state, pal, &mut out);
                    }
                    if had_changes_bar == state.cleaning.is_empty() {
                        ui.ctx().request_repaint();
                    }

                    // Keep an open mapping popover anchored to its row's current visible
                    // Edit button; dismiss it if scrolled off-screen or no longer valid.
                    if let Some(pop) = state.mapping_popover.as_mut() {
                        let col_matches = state.clauses.len() == 1
                            && state.clauses.first().is_some_and(|c| match pop.side {
                                CleanSide::Left => c.left_column.eq_ignore_ascii_case(&pop.column),
                                CleanSide::Right => {
                                    c.right_column.eq_ignore_ascii_case(&pop.column)
                                }
                            });
                        let fresh_anchor = col_matches
                            .then(|| {
                                out.drawn
                                    .edit_buttons
                                    .iter()
                                    .find(|(side, val, _)| {
                                        *side == pop.side && val == &pop.from_value
                                    })
                                    .map(|(_, _, rect)| *rect)
                            })
                            .flatten();
                        if let Some(anchor) = fresh_anchor {
                            pop.anchor = anchor;
                        } else {
                            state.mapping_popover = None;
                        }
                    }

                    // Inline mapping popover anchored to whichever Edit button was clicked.
                    draw_mapping_popover(ui, state, pal, &mut out);
                });

            let divider_rect = top_divider.unwrap_or_else(|| draw_resize_divider(ui, state));

            (frame_resp.response.rect, divider_rect)
        })
        .inner;

    drawn.rect = frame_rect.union(divider_rect);
    (actions, drawn)
}

fn paint_horizontal_rule(ui: &mut egui::Ui, colour: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().max(1.0), 1.0),
        egui::Sense::hover(),
    );
    ui.painter().rect_filled(rect, radius::NONE, colour);
}

fn draw_top_bar_title_and_pills(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    title: &str,
    pal: Palette,
    out: &mut DrawOut<'_>,
) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = spacing::SPACE_3;
        ui.spacing_mut().item_spacing.y = spacing::SPACE_1;

        ui.label(egui::RichText::new(title).strong().color(pal.text_primary));

        if let Some(p) = &state.profile {
            let scope_label = verification_badge_text(p.scope);
            out.drawn.verification_badge = Some(scope_label.to_string());
            draw_pill(
                ui,
                scope_label,
                pal.surface_sunken,
                pal.border_subtle,
                pal.text_secondary,
            );

            if state.kind == JoinKind::Cross {
                let pill = "Cartesian".to_string();
                out.drawn.cardinality_pill = Some(pill.clone());
                draw_pill(
                    ui,
                    &pill,
                    pal.warning_wash,
                    pal.warning_border,
                    pal.warning_ink,
                );
            } else if p.has_fanout_warning(state.kind) {
                let pill = format!(
                    "{} \u{00b7} {:.2}x fan-out",
                    p.cardinality.label(),
                    p.matched_fanout_ratio
                );
                out.drawn.cardinality_pill = Some(pill.clone());
                draw_pill(
                    ui,
                    &pill,
                    pal.danger_wash,
                    pal.danger_border,
                    pal.danger_ink,
                );
            } else {
                let pill = format!(
                    "{} \u{00b7} {:.2}x",
                    p.cardinality.label(),
                    p.matched_fanout_ratio
                );
                out.drawn.cardinality_pill = Some(pill.clone());
                draw_pill(
                    ui,
                    &pill,
                    pal.success_wash,
                    pal.success_border,
                    pal.success_ink,
                );
            }

            if has_unmatched_warning(p, state.kind) {
                let (distinct, rows, _, _, _) = unmatched_metrics(p, state.kind);
                let pill = format!(
                    "{} unmatched {} \u{00b7} {} {}",
                    format_int(distinct),
                    plural(distinct, "value", "values"),
                    format_int(rows),
                    plural(rows, "row", "rows"),
                );
                out.drawn.unmatched_pill = Some(pill.clone());
                draw_pill(
                    ui,
                    &pill,
                    pal.warning_wash,
                    pal.warning_border,
                    pal.warning_ink,
                );
            }
        } else if state.loading {
            draw_pill(
                ui,
                "Profiling\u{2026}",
                pal.surface_sunken,
                pal.border_subtle,
                pal.text_muted,
            );
        }

        // Inline prefix chip/input (hidden on Semi and Anti joins).
        if state.kind.includes_right_columns() {
            out.drawn.prefix_shown = true;
            ui.label(
                egui::RichText::new("prefix")
                    .small()
                    .color(pal.text_secondary),
            );
            let hint = format!("{}_", state.right_table);
            let edit = ui.add(
                egui::TextEdit::singleline(&mut state.prefix)
                    .id(egui::Id::new(
                        crate::operation_ui::join_tables::PREFIX_FIELD,
                    ))
                    .desired_width(68.0)
                    .font(mono_font())
                    .hint_text(hint),
            );
            if edit.changed() {
                out.actions
                    .push(JoinWorkbenchAction::SetPrefix(state.prefix.clone()));
            }
        }
    });
}

fn draw_top_bar_actions(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    ctx: &WorkbenchCtx<'_>,
    right_to_left: bool,
    out: &mut DrawOut<'_>,
) {
    let pal = ctx.pal;
    let draw_collapse =
        |ui: &mut egui::Ui, state: &mut JoinWorkbenchState, out: &mut DrawOut<'_>| {
            if draw_action_button(ui, "Collapse", false, pal, out).clicked() {
                state.expanded = false;
                state.mapping_popover = None;
                out.actions.push(JoinWorkbenchAction::ToggleExpanded(false));
            }
        };

    if right_to_left {
        draw_collapse(ui, state, out);
        match ctx.mode_ctx {
            JoinWorkbenchMode::ModelEdge {
                is_proposal,
                materialised_step,
                ..
            } => {
                if let Some(step) = materialised_step {
                    if draw_action_button(ui, "Open step ->", true, pal, out).clicked() {
                        out.actions
                            .push(JoinWorkbenchAction::OpenStep(step.clone()));
                    }
                } else if draw_action_button(ui, "Materialise as Protocol step ->", true, pal, out)
                    .clicked()
                {
                    out.actions.push(JoinWorkbenchAction::MaterialiseStep);
                }
                if draw_action_button(ui, "Drop", false, pal, out).clicked() {
                    out.actions.push(JoinWorkbenchAction::DropJoin);
                }
                if *is_proposal && draw_action_button(ui, "Keep", false, pal, out).clicked() {
                    out.actions.push(JoinWorkbenchAction::KeepJoin);
                }
                if draw_action_button(ui, "Show in file", false, pal, out).clicked() {
                    out.actions.push(JoinWorkbenchAction::ShowInFile);
                }
            }
            JoinWorkbenchMode::GridDraft => {
                if draw_action_button(ui, "Cancel", false, pal, out)
                    .on_hover_text("Cancel join draft (Esc)")
                    .clicked()
                {
                    out.actions.push(JoinWorkbenchAction::CancelDraft);
                }
                if draw_action_button(ui, "Keep join", true, pal, out)
                    .on_hover_text("Keep join (Enter)")
                    .clicked()
                {
                    out.actions.push(JoinWorkbenchAction::CommitDraft);
                }
            }
            JoinWorkbenchMode::GridCommitted { dirty, .. } => {
                if *dirty && draw_action_button(ui, "Apply changes", true, pal, out).clicked() {
                    out.actions.push(JoinWorkbenchAction::ApplyInPlace);
                }
            }
        }
    } else {
        match ctx.mode_ctx {
            JoinWorkbenchMode::ModelEdge {
                is_proposal,
                materialised_step,
                ..
            } => {
                if draw_action_button(ui, "Show in file", false, pal, out).clicked() {
                    out.actions.push(JoinWorkbenchAction::ShowInFile);
                }
                if *is_proposal && draw_action_button(ui, "Keep", false, pal, out).clicked() {
                    out.actions.push(JoinWorkbenchAction::KeepJoin);
                }
                if draw_action_button(ui, "Drop", false, pal, out).clicked() {
                    out.actions.push(JoinWorkbenchAction::DropJoin);
                }
                if let Some(step) = materialised_step {
                    if draw_action_button(ui, "Open step ->", true, pal, out).clicked() {
                        out.actions
                            .push(JoinWorkbenchAction::OpenStep(step.clone()));
                    }
                } else if draw_action_button(ui, "Materialise as Protocol step ->", true, pal, out)
                    .clicked()
                {
                    out.actions.push(JoinWorkbenchAction::MaterialiseStep);
                }
            }
            JoinWorkbenchMode::GridDraft => {
                if draw_action_button(ui, "Keep join", true, pal, out)
                    .on_hover_text("Keep join (Enter)")
                    .clicked()
                {
                    out.actions.push(JoinWorkbenchAction::CommitDraft);
                }
                if draw_action_button(ui, "Cancel", false, pal, out)
                    .on_hover_text("Cancel join draft (Esc)")
                    .clicked()
                {
                    out.actions.push(JoinWorkbenchAction::CancelDraft);
                }
            }
            JoinWorkbenchMode::GridCommitted { dirty, .. } => {
                if *dirty && draw_action_button(ui, "Apply changes", true, pal, out).clicked() {
                    out.actions.push(JoinWorkbenchAction::ApplyInPlace);
                }
            }
        }
        draw_collapse(ui, state, out);
    }
}

fn draw_top_bar(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    ctx: &WorkbenchCtx<'_>,
    out: &mut DrawOut<'_>,
) {
    let pal = ctx.pal;
    let title = state.workbench_title();
    out.drawn.title = Some(title.clone());

    // On wide viewports allocate the right-aligned action cluster first so the
    // left title/pills/prefix wrap inside the exact remaining width without
    // overlap; on narrower viewports stack actions cleanly on a second row.
    if ui.available_width() >= 960.0 {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
            ui.spacing_mut().item_spacing.x = spacing::SPACE_2;
            draw_top_bar_actions(ui, state, ctx, true, out);
            let left_w = (ui.available_width() - spacing::SPACE_3).max(160.0);
            ui.allocate_ui_with_layout(
                egui::vec2(left_w, 0.0),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    draw_top_bar_title_and_pills(ui, state, &title, pal, out);
                },
            );
        });
    } else {
        draw_top_bar_title_and_pills(ui, state, &title, pal, out);
        ui.add_space(spacing::SPACE_1);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = spacing::SPACE_2;
            ui.spacing_mut().item_spacing.y = spacing::SPACE_1;
            draw_top_bar_actions(ui, state, ctx, false, out);
        });
    }
}

fn draw_schema_warning_bar(ui: &mut egui::Ui, warning: &str, pal: Palette, out: &mut DrawOut<'_>) {
    out.drawn.schema_warning_bar = Some(warning.to_string());
    egui::Frame::new()
        .fill(pal.warning_wash)
        .stroke(egui::Stroke::new(1.0, pal.warning_border))
        .corner_radius(radius::CONTROL)
        .inner_margin(egui::Margin::symmetric(
            spacing::SPACE_3 as i8,
            spacing::SPACE_1 as i8,
        ))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if draw_action_button(ui, "Cancel", false, pal, out).clicked() {
                        out.actions
                            .push(JoinWorkbenchAction::CancelSchemaBreakingApply);
                    }
                    if draw_action_button(ui, "Confirm rewrite", true, pal, out).clicked() {
                        out.actions
                            .push(JoinWorkbenchAction::ConfirmSchemaBreakingApply);
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new(warning).small().color(pal.warning_ink));
                    });
                });
            });
        });
}

fn draw_three_columns(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    ctx: &WorkbenchCtx<'_>,
    body_height: f32,
    out: &mut DrawOut<'_>,
) {
    let gap = spacing::SPACE_4;
    let total_w = ui.available_width().max(240.0);
    let usable_w = (total_w - 2.0 * gap).max(180.0);
    let col1_w = (usable_w * 0.40).floor();
    let col2_w = (usable_w * 0.30).floor();
    let col3_w = (usable_w - col1_w - col2_w).max(60.0);

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;

        ui.allocate_ui_with_layout(
            egui::vec2(col1_w, body_height),
            egui::Layout::top_down(egui::Align::LEFT),
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("bf-join-profile-col1")
                    .min_scrolled_height(0.0)
                    .max_height(body_height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        draw_column_one(ui, state, ctx, out);
                    });
            },
        );

        ui.allocate_ui_with_layout(
            egui::vec2(col2_w, body_height),
            egui::Layout::top_down(egui::Align::LEFT),
            |ui| {
                draw_key_column(ui, state, CleanSide::Left, body_height, ctx.pal, out);
            },
        );

        ui.allocate_ui_with_layout(
            egui::vec2(col3_w, body_height),
            egui::Layout::top_down(egui::Align::LEFT),
            |ui| {
                draw_key_column(ui, state, CleanSide::Right, body_height, ctx.pal, out);
            },
        );
    });
}

fn draw_column_one(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    ctx: &WorkbenchCtx<'_>,
    out: &mut DrawOut<'_>,
) {
    let pal = ctx.pal;
    ui.spacing_mut().item_spacing.y = spacing::SPACE_1;

    // 1. Clickable 7-kind Venn diagram selector.
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = spacing::SPACE_1;
        ui.spacing_mut().item_spacing.y = spacing::SPACE_1;
        for kind in JoinKind::ALL {
            let selected = state.kind == kind;
            let (resp, clip) = draw_venn_button(ui, kind, selected, pal);
            if let Some(clip) = clip {
                out.drawn.venn_kinds.push((kind, clip));
                if resp.clicked() && state.kind != kind {
                    state.kind = kind;
                    state.bar_filter = None;
                    state.key_filter = None;
                    state.mapping_popover = None;
                    reconcile_active_tab(state);
                    out.actions.push(JoinWorkbenchAction::SetKind(kind));
                }
            }
        }
    });

    // 2. Editable equality clauses + expandable Advanced SQL condition (hidden on Cross).
    if state.kind.needs_keys() {
        draw_clause_editor(ui, state, ctx, out);
    }

    // 3. Summary of Join Results (stacked bars or Cartesian warning).
    if let Some(profile) = state.profile.clone() {
        if state.kind == JoinKind::Cross {
            let text = format!(
                "Cartesian product: {} \u{00d7} {} = {} output {}",
                format_int(profile.left_total_rows),
                format_int(profile.right_total_rows),
                format_int(profile.output_rows),
                plural(profile.output_rows, "row", "rows"),
            );
            out.drawn.fanout_warning = Some(text.clone());
            egui::Frame::new()
                .fill(pal.warning_wash)
                .stroke(egui::Stroke::new(1.0, pal.warning_border))
                .corner_radius(radius::CONTROL)
                .inner_margin(egui::Margin::symmetric(
                    spacing::SPACE_3 as i8,
                    spacing::SPACE_1 as i8,
                ))
                .show(ui, |ui| {
                    ui.label(egui::RichText::new(&text).small().color(pal.warning_ink));
                });
        } else {
            draw_summary_bars(ui, state, &profile, pal, out);
            if profile.has_fanout_warning(state.kind) {
                draw_fanout_warning_box(ui, state, &profile, pal, out);
            }
        }
    } else if let Some(err) = &state.error {
        out.drawn.profile_error = Some(err.clone());
        egui::Frame::new()
            .fill(pal.danger_wash)
            .stroke(egui::Stroke::new(1.0, pal.danger_border))
            .corner_radius(radius::CONTROL)
            .inner_margin(egui::Margin::symmetric(
                spacing::SPACE_3 as i8,
                spacing::SPACE_1 as i8,
            ))
            .show(ui, |ui| {
                ui.label(egui::RichText::new(err).small().color(pal.danger_ink));
            });
    }

    // 4. Quick Normalise chips + 1-click recovery prompt badge (hidden on Cross).
    if state.kind.needs_keys() {
        draw_quick_normalise(ui, state, pal, out);
    }
}

fn draw_venn_button(
    ui: &mut egui::Ui,
    kind: JoinKind,
    selected: bool,
    pal: Palette,
) -> (egui::Response, Option<egui::Rect>) {
    let size = egui::vec2(42.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let clip = clipped_rect(ui, rect);
    let Some(clip_rect) = clip else {
        return (resp, None);
    };

    let hovered = resp.hovered();

    let fill = if selected {
        pal.selected_bg
    } else if hovered {
        pal.surface_sunken
    } else {
        pal.surface_raised
    };
    let border = if selected {
        pal.border_focus
    } else if hovered {
        pal.border_default
    } else {
        pal.border_subtle
    };

    let painter = ui.painter().with_clip_rect(clip_rect);
    painter.rect_filled(rect, radius::CONTROL, fill);
    painter.rect_stroke(
        rect,
        radius::CONTROL,
        egui::Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );

    let diagram_rect = egui::Rect::from_min_max(
        egui::pos2(
            rect.left() + spacing::SPACE_1,
            rect.top() + spacing::SPACE_1,
        ),
        egui::pos2(rect.right() - spacing::SPACE_1, rect.top() + 16.0),
    );
    paint_venn_glyph(&painter, diagram_rect, kind, selected, fill, pal);

    let label_ink = if selected {
        pal.text_primary
    } else {
        pal.text_secondary
    };
    painter.text(
        egui::pos2(rect.center().x, rect.bottom() - spacing::SPACE_3),
        egui::Align2::CENTER_CENTER,
        kind.label(),
        egui::FontId::proportional(10.0),
        label_ink,
    );

    (resp.on_hover_text(kind.sql_keyword()), Some(clip_rect))
}

fn paint_venn_glyph(
    painter: &egui::Painter,
    rect: egui::Rect,
    kind: JoinKind,
    selected: bool,
    bg_fill: egui::Color32,
    pal: Palette,
) {
    let cy = rect.center().y;
    let cx = rect.center().x;
    let r = (rect.height() * 0.44).min(6.5);
    let active_stroke = egui::Stroke::new(
        1.2,
        if selected {
            pal.venn_stroke_active
        } else {
            pal.text_secondary
        },
    );
    let muted_stroke = egui::Stroke::new(1.0, pal.venn_stroke_muted);

    if kind == JoinKind::Cross {
        let gap = r * 1.35;
        let lc = egui::pos2(cx - gap, cy);
        let rc = egui::pos2(cx + gap, cy);
        let box_r = r * 0.85;
        let left_box = egui::Rect::from_center_size(lc, egui::vec2(box_r * 2.0, box_r * 2.0));
        let right_box = egui::Rect::from_center_size(rc, egui::vec2(box_r * 2.0, box_r * 2.0));
        painter.rect_filled(left_box, radius::CHIP, pal.venn_fill);
        painter.rect_filled(right_box, radius::CHIP, pal.venn_fill);
        painter.rect_stroke(
            left_box,
            radius::CHIP,
            active_stroke,
            egui::StrokeKind::Inside,
        );
        painter.rect_stroke(
            right_box,
            radius::CHIP,
            active_stroke,
            egui::StrokeKind::Inside,
        );
        let x_rad = r * 0.38;
        painter.line_segment(
            [
                egui::pos2(cx - x_rad, cy - x_rad),
                egui::pos2(cx + x_rad, cy + x_rad),
            ],
            active_stroke,
        );
        painter.line_segment(
            [
                egui::pos2(cx - x_rad, cy + x_rad),
                egui::pos2(cx + x_rad, cy - x_rad),
            ],
            active_stroke,
        );
        return;
    }

    let dx = r * 0.65;
    let lc = egui::pos2(cx - dx, cy);
    let rc = egui::pos2(cx + dx, cy);

    match kind {
        JoinKind::Left => {
            painter.circle_filled(lc, r, pal.venn_fill);
            painter.circle_stroke(lc, r, active_stroke);
            painter.circle_stroke(rc, r, muted_stroke);
        }
        JoinKind::Right => {
            painter.circle_filled(rc, r, pal.venn_fill);
            painter.circle_stroke(lc, r, muted_stroke);
            painter.circle_stroke(rc, r, active_stroke);
        }
        JoinKind::Full => {
            painter.circle_filled(lc, r, pal.venn_fill);
            painter.circle_filled(rc, r, pal.venn_fill);
            painter.circle_stroke(lc, r, active_stroke);
            painter.circle_stroke(rc, r, active_stroke);
        }
        JoinKind::Inner => {
            let lens = venn_lens_polygon(lc, rc, r);
            painter.add(egui::Shape::convex_polygon(
                lens,
                pal.venn_fill,
                egui::Stroke::NONE,
            ));
            painter.circle_stroke(lc, r, active_stroke);
            painter.circle_stroke(rc, r, active_stroke);
        }
        JoinKind::Semi => {
            painter.circle_filled(lc, r, pal.venn_fill_soft);
            let lens = venn_lens_polygon(lc, rc, r);
            painter.add(egui::Shape::convex_polygon(
                lens,
                pal.venn_fill,
                egui::Stroke::NONE,
            ));
            painter.circle_stroke(lc, r, active_stroke);
            painter.circle_stroke(rc, r, muted_stroke);
        }
        JoinKind::Anti => {
            // Paint the full left circle and punch out the convex intersection
            // lens with the button's background fill to form a crisp crescent.
            painter.circle_filled(lc, r, pal.venn_fill);
            let lens = venn_lens_polygon(lc, rc, r);
            painter.add(egui::Shape::convex_polygon(
                lens,
                bg_fill,
                egui::Stroke::NONE,
            ));
            painter.circle_stroke(lc, r, active_stroke);
            painter.circle_stroke(rc, r, muted_stroke);
        }
        JoinKind::Cross => {}
    }
}

/// Sample the intersection lens of two equal-radius circles centred at `lc` and `rc`.
fn venn_lens_polygon(lc: egui::Pos2, rc: egui::Pos2, r: f32) -> Vec<egui::Pos2> {
    let half_d = ((rc.x - lc.x) * 0.5).clamp(0.0, r * 0.99);
    let theta = (half_d / r).acos();
    let steps = 10usize;
    let mut pts = Vec::with_capacity((steps + 1) * 2);
    // Right arc of left circle: -theta .. +theta
    for i in 0..=steps {
        let t = -theta + (2.0 * theta) * (i as f32 / steps as f32);
        pts.push(egui::pos2(lc.x + r * t.cos(), lc.y + r * t.sin()));
    }
    // Left arc of right circle: (PI - theta) .. (PI + theta)
    for i in 0..=steps {
        let t = (PI - theta) + (2.0 * theta) * (i as f32 / steps as f32);
        pts.push(egui::pos2(rc.x + r * t.cos(), rc.y + r * t.sin()));
    }
    pts
}

fn draw_clause_editor(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    ctx: &WorkbenchCtx<'_>,
    out: &mut DrawOut<'_>,
) {
    let pal = ctx.pal;
    let mut updated = false;
    let mut add_clause = false;
    let mut toggle_advanced = false;
    let mut remove_idx: Option<usize> = None;
    let clause_count = state.clauses.len();

    let avail_w = ui.available_width().max(120.0);
    let extra_w = if clause_count > 1 { 40.0 } else { 20.0 };
    let combo_w = ((avail_w - extra_w) * 0.34).clamp(52.0, 76.0);
    let active_custom = state.is_custom_condition_active();
    if active_custom {
        state.show_advanced_condition = true;
    }
    let allow_advanced = !matches!(ctx.mode_ctx, JoinWorkbenchMode::ModelEdge { .. });
    if !allow_advanced {
        state.show_advanced_condition = false;
    }
    let show_advanced = allow_advanced && state.show_advanced_condition;

    for (idx, clause) in state.clauses.iter_mut().enumerate() {
        let is_last = idx + 1 == clause_count;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = spacing::SPACE_1;
            ui.spacing_mut().item_spacing.y = spacing::SPACE_1;
            let picker = egui::ComboBox::from_id_salt(("bf-join-clause-left", idx))
                .width(combo_w)
                .selected_text(&clause.left_column)
                .show_ui(ui, |ui| {
                    for col in ctx.left_cols {
                        if chrome::selectable_row(ui, clause.left_column == *col, col.as_str())
                            .clicked()
                        {
                            clause.left_column.clone_from(col);
                            updated = true;
                        }
                    }
                });
            if let Some(rect) = clipped_rect(ui, picker.response.rect) {
                let shown = clause.left_column.clone();
                out.drawn.key_pickers.push((CleanSide::Left, shown, rect));
            }
            ui.label(egui::RichText::new("=").small().color(pal.text_secondary));
            let picker = egui::ComboBox::from_id_salt(("bf-join-clause-right", idx))
                .width(combo_w)
                .selected_text(&clause.right_column)
                .show_ui(ui, |ui| {
                    for col in ctx.right_cols {
                        if chrome::selectable_row(ui, clause.right_column == *col, col.as_str())
                            .clicked()
                        {
                            clause.right_column.clone_from(col);
                            updated = true;
                        }
                    }
                });
            if let Some(rect) = clipped_rect(ui, picker.response.rect) {
                let shown = clause.right_column.clone();
                out.drawn.key_pickers.push((CleanSide::Right, shown, rect));
            }
            if clause_count > 1
                && ui
                    .add(egui::Button::new(egui::RichText::new("\u{00d7}").small()).small())
                    .on_hover_text("Remove join clause")
                    .clicked()
            {
                remove_idx = Some(idx);
            }
            if is_last {
                if ui
                    .add(egui::Button::new(egui::RichText::new("+ Add clause").small()).small())
                    .clicked()
                {
                    add_clause = true;
                }
                if allow_advanced {
                    let arrow = if show_advanced {
                        "\u{25be}"
                    } else {
                        "\u{25b8}"
                    };
                    let toggle_label = format!("{arrow} Advanced SQL condition");
                    if ui
                        .add(
                            egui::Button::new(egui::RichText::new(toggle_label).small().color(
                                if active_custom {
                                    pal.accent_ink
                                } else {
                                    pal.text_secondary
                                },
                            ))
                            .frame(false),
                        )
                        .clicked()
                    {
                        toggle_advanced = true;
                    }
                }
            }
        });
    }

    if toggle_advanced {
        state.show_advanced_condition = !state.show_advanced_condition;
        state.mapping_popover = None;
    }

    if let Some(idx) = remove_idx {
        state.clauses.remove(idx);
        updated = true;
    }

    if add_clause {
        let next_left = ctx
            .left_cols
            .iter()
            .find(|c| !state.clauses.iter().any(|cl| cl.left_column == **c))
            .or_else(|| ctx.left_cols.first())
            .cloned()
            .unwrap_or_default();
        let next_right = ctx
            .right_cols
            .iter()
            .find(|c| !state.clauses.iter().any(|cl| cl.right_column == **c))
            .or_else(|| ctx.right_cols.first())
            .cloned()
            .unwrap_or_default();
        state.clauses.push(JoinClause::new(next_left, next_right));
        updated = true;
    }

    if clause_count == 0 {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = spacing::SPACE_2;
            if ui
                .add(egui::Button::new(egui::RichText::new("+ Add clause").small()).small())
                .clicked()
            {
                let next_left = ctx.left_cols.first().cloned().unwrap_or_default();
                let next_right = ctx.right_cols.first().cloned().unwrap_or_default();
                state.clauses.push(JoinClause::new(next_left, next_right));
                updated = true;
            }
            if allow_advanced {
                let arrow = if state.show_advanced_condition {
                    "\u{25be}"
                } else {
                    "\u{25b8}"
                };
                let toggle_label = format!("{arrow} Advanced SQL condition");
                if ui
                    .add(
                        egui::Button::new(egui::RichText::new(toggle_label).small().color(
                            if active_custom {
                                pal.accent_ink
                            } else {
                                pal.text_secondary
                            },
                        ))
                        .frame(false),
                    )
                    .clicked()
                {
                    state.show_advanced_condition = !state.show_advanced_condition;
                    state.mapping_popover = None;
                }
            }
        });
    }

    if allow_advanced && state.show_advanced_condition {
        let mut buf = state.advanced_condition.clone().unwrap_or_default();
        let resp = ui.add(
            egui::TextEdit::singleline(&mut buf)
                .id(egui::Id::new(
                    crate::operation_ui::join_tables::CONDITION_FIELD,
                ))
                .desired_width(ui.available_width().max(120.0))
                .font(mono_font())
                .hint_text("e.g. a.ts BETWEEN b.start_ts AND b.end_ts"),
        );
        if resp.changed() {
            let next = if buf.trim().is_empty() {
                None
            } else {
                Some(buf)
            };
            state.advanced_condition.clone_from(&next);
            state.bar_filter = None;
            state.key_filter = None;
            state.mapping_popover = None;
            reconcile_active_tab(state);
            out.actions
                .push(JoinWorkbenchAction::SetAdvancedCondition(next));
        }
    }

    if updated {
        state.bar_filter = None;
        state.key_filter = None;
        state.mapping_popover = None;
        reconcile_active_tab(state);
        out.actions
            .push(JoinWorkbenchAction::SetClauses(state.clauses.clone()));
    }
}

fn draw_summary_bars(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    profile: &JoinProfile,
    pal: Palette,
    out: &mut DrawOut<'_>,
) {
    ui.label(
        egui::RichText::new("Summary of Join Results")
            .small()
            .strong()
            .color(pal.text_secondary),
    );

    let (left_inc, left_exc, left_inc_word, left_exc_word) = if state.kind == JoinKind::Anti {
        (
            profile.left_unmatched_rows,
            profile.left_matched_rows,
            "Included",
            "Excluded",
        )
    } else if tab_mode(state.kind, JoinGridTab::LeftUnmatched) == TabMode::SurvivingSlice {
        (
            profile.left_matched_rows,
            profile.left_unmatched_rows,
            "Matched",
            "Unmatched",
        )
    } else {
        (
            profile.left_matched_rows,
            profile.left_unmatched_rows,
            "Included",
            "Excluded",
        )
    };

    let (right_inc_word, right_exc_word) = if state.kind == JoinKind::Anti {
        ("Matched", "Excluded")
    } else if tab_mode(state.kind, JoinGridTab::RightUnmatched) == TabMode::SurvivingSlice {
        ("Matched", "Unmatched")
    } else {
        ("Included", "Excluded")
    };
    let (right_inc, right_exc) = (profile.right_matched_rows, profile.right_unmatched_rows);

    draw_one_stacked_bar(
        ui,
        state,
        &StackedBarSpec {
            table: &state.left_table.clone(),
            included: left_inc,
            excluded: left_exc,
            total: profile.left_total_rows,
            inc_word: left_inc_word,
            exc_word: left_exc_word,
            inc_slice: BarSlice::LeftIncluded,
            exc_slice: BarSlice::LeftExcluded,
        },
        pal,
        out,
    );
    draw_one_stacked_bar(
        ui,
        state,
        &StackedBarSpec {
            table: &state.right_table.clone(),
            included: right_inc,
            excluded: right_exc,
            total: profile.right_total_rows,
            inc_word: right_inc_word,
            exc_word: right_exc_word,
            inc_slice: BarSlice::RightIncluded,
            exc_slice: BarSlice::RightExcluded,
        },
        pal,
        out,
    );
}

struct StackedBarSpec<'a> {
    table: &'a str,
    included: u64,
    excluded: u64,
    total: u64,
    inc_word: &'static str,
    exc_word: &'static str,
    inc_slice: BarSlice,
    exc_slice: BarSlice,
}

fn draw_one_stacked_bar(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    spec: &StackedBarSpec<'_>,
    pal: Palette,
    out: &mut DrawOut<'_>,
) {
    let inc_pct = if spec.total == 0 {
        0.0
    } else {
        (spec.included as f64 / spec.total as f64) * 100.0
    };
    let exc_pct = if spec.total == 0 {
        0.0
    } else {
        (spec.excluded as f64 / spec.total as f64) * 100.0
    };
    let inc_pct_str = format_overlap_pct(inc_pct, spec.excluded == 0 && spec.total > 0);
    let exc_pct_str = format_overlap_pct(exc_pct, spec.included == 0 && spec.total > 0);

    let inc_label = format!(
        "{}: {} ({inc_pct_str})",
        spec.inc_word,
        format_int(spec.included)
    );
    let exc_label = format!(
        "{}: {} ({exc_pct_str})",
        spec.exc_word,
        format_int(spec.excluded)
    );

    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = spacing::SPACE_0;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = spacing::SPACE_2;
            ui.label(
                egui::RichText::new(spec.table)
                    .small()
                    .strong()
                    .color(pal.text_primary),
            );
            ui.label(
                egui::RichText::new(&inc_label)
                    .small()
                    .color(pal.text_secondary),
            );
            if spec.excluded > 0 {
                ui.label(
                    egui::RichText::new(&exc_label)
                        .small()
                        .color(pal.danger_ink),
                );
            }
        });

        let bar_w = ui.available_width().max(80.0);
        let bar_h = spacing::SPACE_3;
        let (bar_rect, _) = ui.allocate_exact_size(egui::vec2(bar_w, bar_h), egui::Sense::hover());

        let (inc_w, exc_w) = if spec.total == 0 {
            (0.0, 0.0)
        } else if spec.excluded == 0 {
            (bar_w, 0.0)
        } else if spec.included == 0 {
            (0.0, bar_w)
        } else {
            let min_sliver = spacing::SPACE_3.min(bar_w * 0.25);
            let raw_inc = bar_w * (spec.included as f32 / spec.total as f32);
            let clamped_inc = raw_inc.clamp(min_sliver, bar_w - min_sliver);
            (clamped_inc, bar_w - clamped_inc)
        };

        let inc_rect = egui::Rect::from_min_size(bar_rect.min, egui::vec2(inc_w, bar_h));
        let exc_rect = egui::Rect::from_min_size(
            egui::pos2(bar_rect.left() + inc_w, bar_rect.top()),
            egui::vec2(exc_w, bar_h),
        );

        if let Some(track_clip) = clipped_rect(ui, bar_rect) {
            ui.painter().with_clip_rect(track_clip).rect_filled(
                bar_rect,
                radius::CHIP,
                pal.surface_sunken,
            );
        }

        if inc_w > 0.0 {
            if let Some(inc_clip) = clipped_rect(ui, inc_rect) {
                let painter = ui.painter().with_clip_rect(inc_clip);
                painter.rect_filled(inc_rect, radius::NONE, pal.text_primary);
                if state.bar_filter == Some(spec.inc_slice) {
                    painter.rect_stroke(
                        inc_rect,
                        radius::NONE,
                        egui::Stroke::new(1.5, pal.border_focus),
                        egui::StrokeKind::Inside,
                    );
                }
                let resp = ui
                    .interact(
                        inc_clip,
                        ui.id().with(("bar", spec.inc_slice)),
                        egui::Sense::click(),
                    )
                    .on_hover_text(&inc_label);
                out.drawn
                    .summary_bars
                    .push((spec.inc_slice, inc_label, inc_clip));
                if resp.clicked() {
                    state.bar_filter = if state.bar_filter == Some(spec.inc_slice) {
                        None
                    } else {
                        Some(spec.inc_slice)
                    };
                    out.actions
                        .push(JoinWorkbenchAction::ToggleBarFilter(state.bar_filter));
                }
            }
        }

        if exc_w > 0.0 {
            if let Some(exc_clip) = clipped_rect(ui, exc_rect) {
                let painter = ui.painter().with_clip_rect(exc_clip);
                painter.rect_filled(exc_rect, radius::NONE, pal.danger_solid);
                if state.bar_filter == Some(spec.exc_slice) {
                    painter.rect_stroke(
                        exc_rect,
                        radius::NONE,
                        egui::Stroke::new(1.5, pal.border_focus),
                        egui::StrokeKind::Inside,
                    );
                }
                let resp = ui
                    .interact(
                        exc_clip,
                        ui.id().with(("bar", spec.exc_slice)),
                        egui::Sense::click(),
                    )
                    .on_hover_text(&exc_label);
                out.drawn
                    .summary_bars
                    .push((spec.exc_slice, exc_label, exc_clip));
                if resp.clicked() {
                    state.bar_filter = if state.bar_filter == Some(spec.exc_slice) {
                        None
                    } else {
                        Some(spec.exc_slice)
                    };
                    out.actions
                        .push(JoinWorkbenchAction::ToggleBarFilter(state.bar_filter));
                }
            }
        }
    });
}

fn draw_fanout_warning_box(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    profile: &JoinProfile,
    pal: Palette,
    out: &mut DrawOut<'_>,
) {
    let (in_rows, out_rows, dup_keys, dup_table, dup_col, extra) = fanout_details(state, profile);
    let dup_table_owned = dup_table.to_string();
    let has_dups = duplicate_keys_available(state, profile);
    let warning = if has_dups {
        format!(
            "Row multiplication: {} -> {} rows ({:.2}x) \u{00b7} +{} extra {} from {} duplicate {} in {dup_table}.{dup_col}",
            format_int(in_rows),
            format_int(out_rows),
            profile.matched_fanout_ratio,
            format_int(extra),
            plural(extra, "row", "rows"),
            format_int(dup_keys),
            plural(dup_keys, "key", "keys"),
        )
    } else {
        format!(
            "Row multiplication: {} -> {} rows ({:.2}x) \u{00b7} +{} extra {}",
            format_int(in_rows),
            format_int(out_rows),
            profile.matched_fanout_ratio,
            format_int(extra),
            plural(extra, "row", "rows"),
        )
    };
    out.drawn.fanout_warning = Some(warning.clone());

    egui::Frame::new()
        .fill(pal.danger_wash)
        .stroke(egui::Stroke::new(1.0, pal.danger_border))
        .corner_radius(radius::CONTROL)
        .inner_margin(egui::Margin::symmetric(
            spacing::SPACE_3 as i8,
            spacing::SPACE_2 as i8,
        ))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(&warning).small().color(pal.danger_ink));
            if has_dups {
                ui.add_space(spacing::SPACE_1);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = spacing::SPACE_2;
                    if draw_action_button(ui, "Inspect duplicates", false, pal, out).clicked() {
                        state.active_tab = JoinGridTab::DuplicateKeys;
                        out.actions
                            .push(JoinWorkbenchAction::SelectTab(JoinGridTab::DuplicateKeys));
                    }
                    let dedup_label = format!("Deduplicate {dup_table_owned}");
                    if draw_action_button(ui, &dedup_label, false, pal, out).clicked() {
                        out.actions
                            .push(JoinWorkbenchAction::DeduplicateTable(dup_table_owned));
                    }
                });
            }
        });
}

fn draw_quick_normalise(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    pal: Palette,
    out: &mut DrawOut<'_>,
) {
    let mut flags = state.cleaning.normalise;
    let mut changed = false;
    let mut recovery_clicked = false;
    let recovery_rows = if state.cleaning.normalise.is_empty() {
        state
            .profile
            .as_ref()
            .map(|p| p.normalise_recovery_rows)
            .filter(|&n| n > 0)
    } else {
        None
    };

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = spacing::SPACE_1;
        ui.spacing_mut().item_spacing.y = spacing::SPACE_1;
        ui.label(
            egui::RichText::new("Quick Normalise")
                .small()
                .strong()
                .color(pal.text_secondary),
        );
        let chips: [(&str, &mut bool); 4] = [
            ("Trim spaces", &mut flags.trim_spaces),
            ("Ignore case", &mut flags.ignore_case),
            ("Strip accents", &mut flags.strip_accents),
            ("Strip spaces", &mut flags.ignore_whitespace),
        ];
        for (label, flag) in chips {
            let active = *flag;
            let btn = egui::Button::new(egui::RichText::new(label).small().color(if active {
                pal.accent_ink
            } else {
                pal.text_secondary
            }))
            .small()
            .fill(if active {
                pal.accent_wash
            } else {
                pal.surface_sunken
            })
            .stroke(egui::Stroke::new(
                1.0,
                if active {
                    pal.border_focus
                } else {
                    pal.border_subtle
                },
            ));
            let resp = ui.add(btn);
            if let Some(clip) = clipped_rect(ui, resp.rect) {
                out.drawn.normalise_chips.push((label.to_string(), clip));
            }
            if resp.clicked() {
                *flag = !*flag;
                changed = true;
            }
        }

        if let Some(recovery) = recovery_rows {
            let label = format!(
                "Trim + Ignore case recovers {} {}",
                format_int(recovery),
                plural(recovery, "row", "rows"),
            );
            let resp = ui.add(
                egui::Button::new(egui::RichText::new(&label).small().color(pal.info_ink))
                    .small()
                    .fill(pal.info_wash)
                    .stroke(egui::Stroke::new(1.0, pal.info_border)),
            );
            if let Some(clip) = clipped_rect(ui, resp.rect) {
                out.drawn.normalise_recovery_badge = Some((label, clip));
            }
            if resp.clicked() {
                recovery_clicked = true;
            }
        }
    });

    if recovery_clicked {
        state.cleaning.normalise.trim_spaces = true;
        state.cleaning.normalise.ignore_case = true;
        out.actions
            .push(JoinWorkbenchAction::SetNormalise(state.cleaning.normalise));
    } else if changed {
        state.cleaning.normalise = flags;
        out.actions.push(JoinWorkbenchAction::SetNormalise(flags));
    }
}

fn draw_key_column(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    side: CleanSide,
    body_height: f32,
    pal: Palette,
    out: &mut DrawOut<'_>,
) {
    let (table_name, key_col_label, scroll_id) = match side {
        CleanSide::Left => {
            let cols = state
                .clauses
                .iter()
                .map(|c| c.left_column.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            (state.left_table.clone(), cols, "bf-join-profile-col2")
        }
        CleanSide::Right => {
            let cols = state
                .clauses
                .iter()
                .map(|c| c.right_column.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            (state.right_table.clone(), cols, "bf-join-profile-col3")
        }
    };

    let col_top = ui.cursor().top();
    let header = if key_col_label.is_empty() {
        table_name.clone()
    } else {
        format!("{table_name} ({key_col_label})")
    };
    ui.label(
        egui::RichText::new(header)
            .small()
            .strong()
            .color(pal.text_secondary),
    );
    ui.add_space(spacing::SPACE_1);

    let header_used = (ui.cursor().top() - col_top).max(0.0);
    let scroll_h = (body_height - header_used).max(20.0);
    egui::ScrollArea::vertical()
        .id_salt(scroll_id)
        .min_scrolled_height(0.0)
        .max_height(scroll_h)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if state.kind == JoinKind::Cross {
                record_column_note(side, CROSS_KEY_NOTE, out);
                ui.label(
                    egui::RichText::new(CROSS_KEY_NOTE)
                        .small()
                        .color(pal.text_muted),
                );
                return;
            }
            if state.is_custom_condition_active()
                || state
                    .profile
                    .as_ref()
                    .is_some_and(|p| p.is_custom_condition)
            {
                record_column_note(side, CUSTOM_CONDITION_KEY_NOTE, out);
                ui.label(
                    egui::RichText::new(CUSTOM_CONDITION_KEY_NOTE)
                        .small()
                        .color(pal.text_muted),
                );
                return;
            }

            let Some(profile) = state.profile.clone() else {
                let msg = if state.loading {
                    "Loading key distribution\u{2026}"
                } else {
                    "No join profile available."
                };
                ui.label(egui::RichText::new(msg).small().color(pal.text_muted));
                return;
            };

            let primary_col = match side {
                CleanSide::Left => state
                    .clauses
                    .first()
                    .map(|c| c.left_column.clone())
                    .unwrap_or_default(),
                CleanSide::Right => state
                    .clauses
                    .first()
                    .map(|c| c.right_column.clone())
                    .unwrap_or_default(),
            };
            let single_clause = state.clauses.len() == 1 && !primary_col.is_empty();

            let (unmatched, null_rows) = match side {
                CleanSide::Left => (&profile.left_unmatched, profile.left_null_key_rows),
                CleanSide::Right => (&profile.right_unmatched, profile.right_null_key_rows),
            };

            // Render active mapped keys not already present in the unmatched list.
            let active_mappings: Vec<JoinKeyMapping> = match side {
                CleanSide::Left => state.cleaning.left_mappings.clone(),
                CleanSide::Right => state.cleaning.right_mappings.clone(),
            };
            for mapping in &active_mappings {
                let in_unmatched = single_clause
                    && mapping.column.eq_ignore_ascii_case(&primary_col)
                    && unmatched.iter().any(|u| u.display_value == mapping.from);
                if !in_unmatched {
                    draw_mapped_key_row(ui, state, side, mapping, None, pal, out);
                }
            }

            // Render active excluded values.
            let active_excluded: Vec<(String, String)> = {
                let map = match side {
                    CleanSide::Left => &state.cleaning.left_exclude_values,
                    CleanSide::Right => &state.cleaning.right_exclude_values,
                };
                map.iter()
                    .flat_map(|(col, vals)| {
                        vals.iter()
                            .map(|v| (col.clone(), v.clone()))
                            .collect::<Vec<_>>()
                    })
                    .collect()
            };
            for (col, val) in &active_excluded {
                draw_excluded_key_row(ui, state, side, col, val, pal, out);
            }

            // Unmatched key rows (in Role::Danger soft wash, or Role::Info if mapped).
            for entry in unmatched {
                if single_clause
                    && active_excluded.iter().any(|(col, val)| {
                        col.eq_ignore_ascii_case(&primary_col) && val == &entry.display_value
                    })
                {
                    continue;
                }

                match side {
                    CleanSide::Left => out
                        .drawn
                        .left_unmatched_keys
                        .push(entry.display_value.clone()),
                    CleanSide::Right => out
                        .drawn
                        .right_unmatched_keys
                        .push(entry.display_value.clone()),
                }

                let existing_map = if single_clause {
                    active_mappings
                        .iter()
                        .find(|m| {
                            m.column.eq_ignore_ascii_case(&primary_col)
                                && m.from == entry.display_value
                        })
                        .cloned()
                } else {
                    None
                };
                if let Some(mapping) = existing_map {
                    draw_mapped_key_row(ui, state, side, &mapping, Some(entry.row_count), pal, out);
                } else {
                    draw_unmatched_key_row(
                        ui,
                        state,
                        &UnmatchedRowCtx {
                            side,
                            entry,
                            primary_col: &primary_col,
                            single_clause,
                            pal,
                        },
                        out,
                    );
                }
            }

            // Explicit NULL summary row with Exclude NULLs toggle.
            let exclude_nulls = match side {
                CleanSide::Left => state.cleaning.left_exclude_nulls,
                CleanSide::Right => state.cleaning.right_exclude_nulls,
            };
            if null_rows > 0 || exclude_nulls {
                draw_null_key_row(ui, state, side, null_rows, exclude_nulls, pal, out);
            }

            // Matched key sample.
            if !profile.matched_keys.is_empty() {
                ui.add_space(spacing::SPACE_2);
                ui.label(
                    egui::RichText::new("Matched keys")
                        .small()
                        .color(pal.text_muted),
                );
                for mk in &profile.matched_keys {
                    let count = match side {
                        CleanSide::Left => mk.left_rows,
                        CleanSide::Right => mk.right_rows,
                    };
                    let filter_candidate = KeyFilter {
                        side,
                        value: Some(mk.display_value.clone()),
                        key_values: mk.key_values.clone(),
                        matched: true,
                    };
                    let selected = state.key_filter.as_ref() == Some(&filter_candidate);
                    let row_fill = if selected {
                        pal.selected_bg
                    } else {
                        pal.surface_raised
                    };
                    let resp = egui::Frame::new()
                        .fill(row_fill)
                        .corner_radius(radius::NONE)
                        .inner_margin(egui::Margin::symmetric(
                            spacing::SPACE_2 as i8,
                            spacing::SPACE_1 as i8,
                        ))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(&mk.display_value)
                                        .small()
                                        .font(mono_font())
                                        .color(pal.text_primary),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new(format_int(count))
                                                .small()
                                                .color(pal.text_muted),
                                        );
                                    },
                                );
                            });
                        })
                        .response
                        .interact(egui::Sense::click());
                    if resp.clicked() {
                        state.key_filter = if selected {
                            None
                        } else {
                            Some(filter_candidate)
                        };
                        out.actions.push(JoinWorkbenchAction::ToggleKeyFilter(
                            state.key_filter.clone(),
                        ));
                    }
                }
            }
        });
}

fn record_column_note(side: CleanSide, note: &str, out: &mut DrawOut<'_>) {
    match side {
        CleanSide::Left => out.drawn.left_column_note = Some(note.to_string()),
        CleanSide::Right => out.drawn.right_column_note = Some(note.to_string()),
    }
}

struct UnmatchedRowCtx<'a> {
    side: CleanSide,
    entry: &'a UnmatchedKeyEntry,
    primary_col: &'a str,
    single_clause: bool,
    pal: Palette,
}

fn draw_unmatched_key_row(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    row: &UnmatchedRowCtx<'_>,
    out: &mut DrawOut<'_>,
) {
    let pal = row.pal;
    let filter_candidate = KeyFilter {
        side: row.side,
        value: Some(row.entry.display_value.clone()),
        key_values: row.entry.key_values.clone(),
        matched: false,
    };
    let selected = state.key_filter.as_ref() == Some(&filter_candidate);
    let border = if selected {
        pal.border_focus
    } else {
        pal.danger_border
    };

    egui::Frame::new()
        .fill(pal.danger_wash)
        .stroke(egui::Stroke::new(1.0, border))
        .corner_radius(radius::CHIP)
        .inner_margin(egui::Margin::symmetric(
            spacing::SPACE_2 as i8,
            spacing::SPACE_1 as i8,
        ))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = spacing::SPACE_2;
                let key_resp = ui
                    .add(
                        egui::Label::new(
                            egui::RichText::new(&row.entry.display_value)
                                .small()
                                .font(mono_font())
                                .color(pal.danger_ink),
                        )
                        .sense(egui::Sense::click()),
                    )
                    .on_hover_text("Click to filter Grid to this key value");
                if key_resp.clicked() {
                    state.key_filter = if selected {
                        None
                    } else {
                        Some(filter_candidate)
                    };
                    out.actions.push(JoinWorkbenchAction::ToggleKeyFilter(
                        state.key_filter.clone(),
                    ));
                }

                ui.label(
                    egui::RichText::new(format!(
                        "{} {}",
                        format_int(row.entry.row_count),
                        plural(row.entry.row_count, "row", "rows"),
                    ))
                    .small()
                    .color(pal.text_secondary),
                );

                if row.single_clause {
                    if row.side == CleanSide::Left {
                        if let Some(top) = row.entry.suggestions.iter().find(|s| s.one_click) {
                            let btn_label = format!("Map -> {}", top.target);
                            let resp = ui.add(
                                egui::Button::new(
                                    egui::RichText::new(&btn_label).small().color(pal.info_ink),
                                )
                                .small()
                                .fill(pal.info_wash)
                                .stroke(egui::Stroke::new(1.0, pal.info_border)),
                            );
                            if let Some(clip) = clipped_rect(ui, resp.rect) {
                                out.drawn.map_buttons.push((
                                    row.entry.display_value.clone(),
                                    top.target.clone(),
                                    clip,
                                ));
                            }
                            if resp.clicked() {
                                let mapping = JoinKeyMapping {
                                    column: row.primary_col.to_string(),
                                    from: row.entry.display_value.clone(),
                                    to: top.target.clone(),
                                };
                                upsert_mapping(&mut state.cleaning, row.side, mapping.clone());
                                out.actions.push(JoinWorkbenchAction::AddMapping {
                                    side: row.side,
                                    mapping,
                                });
                            }
                        }
                    }

                    // Near spellings wait in the popover, so a left row says so.
                    let edit_label = match row.side {
                        CleanSide::Left => "Choose",
                        CleanSide::Right => "Edit",
                    };
                    let edit_resp =
                        ui.add(egui::Button::new(egui::RichText::new(edit_label).small()).small());
                    if let Some(edit_clip) = clipped_rect(ui, edit_resp.rect) {
                        out.drawn.edit_buttons.push((
                            row.side,
                            row.entry.display_value.clone(),
                            edit_clip,
                        ));
                        if edit_resp.clicked() {
                            let is_same = state.mapping_popover.as_ref().is_some_and(|p| {
                                p.side == row.side && p.from_value == row.entry.display_value
                            });
                            if is_same {
                                state.mapping_popover = None;
                            } else {
                                state.mapping_popover = Some(MappingPopoverState {
                                    side: row.side,
                                    column: row.primary_col.to_string(),
                                    from_value: row.entry.display_value.clone(),
                                    custom_target: row
                                        .entry
                                        .suggestions
                                        .iter()
                                        .find(|s| s.one_click)
                                        .map(|s| s.target.clone())
                                        .unwrap_or_default(),
                                    anchor: edit_clip,
                                });
                            }
                        }
                    }
                }
            });
        });
    ui.add_space(spacing::SPACE_1);
}

fn draw_mapped_key_row(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    side: CleanSide,
    mapping: &JoinKeyMapping,
    row_count: Option<u64>,
    pal: Palette,
    out: &mut DrawOut<'_>,
) {
    egui::Frame::new()
        .fill(pal.info_wash)
        .stroke(egui::Stroke::new(1.0, pal.info_border))
        .corner_radius(radius::CHIP)
        .inner_margin(egui::Margin::symmetric(
            spacing::SPACE_2 as i8,
            spacing::SPACE_1 as i8,
        ))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = spacing::SPACE_2;
                ui.label(
                    egui::RichText::new(&mapping.from)
                        .small()
                        .font(mono_font())
                        .color(pal.info_ink),
                );
                let text = format!("Mapped -> {}", mapping.to);
                ui.label(egui::RichText::new(text).small().color(pal.info_ink));
                if let Some(n) = row_count {
                    ui.label(
                        egui::RichText::new(format!(
                            "({} {})",
                            format_int(n),
                            plural(n, "row", "rows")
                        ))
                        .small()
                        .color(pal.text_secondary),
                    );
                }
                if ui
                    .add(egui::Button::new(egui::RichText::new("Undo").small()).small())
                    .clicked()
                {
                    remove_mapping(&mut state.cleaning, side, &mapping.column, &mapping.from);
                    out.actions.push(JoinWorkbenchAction::RemoveMapping {
                        side,
                        column: mapping.column.clone(),
                        from: mapping.from.clone(),
                    });
                }
            });
        });
    ui.add_space(spacing::SPACE_1);
}

fn draw_excluded_key_row(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    side: CleanSide,
    column: &str,
    value: &str,
    pal: Palette,
    out: &mut DrawOut<'_>,
) {
    egui::Frame::new()
        .fill(pal.info_wash)
        .stroke(egui::Stroke::new(1.0, pal.info_border))
        .corner_radius(radius::CHIP)
        .inner_margin(egui::Margin::symmetric(
            spacing::SPACE_2 as i8,
            spacing::SPACE_1 as i8,
        ))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = spacing::SPACE_2;
                ui.label(
                    egui::RichText::new(value)
                        .small()
                        .font(mono_font())
                        .color(pal.text_secondary),
                );
                ui.label(egui::RichText::new("Excluded").small().color(pal.info_ink));
                if ui
                    .add(egui::Button::new(egui::RichText::new("Undo").small()).small())
                    .clicked()
                {
                    remove_excluded_value(&mut state.cleaning, side, column, value);
                    out.actions.push(JoinWorkbenchAction::RemoveExcludedValue {
                        side,
                        column: column.to_string(),
                        value: value.to_string(),
                    });
                }
            });
        });
    ui.add_space(spacing::SPACE_1);
}

fn draw_null_key_row(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    side: CleanSide,
    null_rows: u64,
    exclude_nulls: bool,
    pal: Palette,
    out: &mut DrawOut<'_>,
) {
    let filter_candidate = KeyFilter {
        side,
        value: None,
        key_values: Vec::new(),
        matched: false,
    };
    let selected = state.key_filter.as_ref() == Some(&filter_candidate);
    let (fill, border, ink) = if exclude_nulls {
        (pal.info_wash, pal.info_border, pal.info_ink)
    } else {
        (pal.danger_wash, pal.danger_border, pal.danger_ink)
    };
    let border = if selected { pal.border_focus } else { border };

    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, border))
        .corner_radius(radius::CHIP)
        .inner_margin(egui::Margin::symmetric(
            spacing::SPACE_2 as i8,
            spacing::SPACE_1 as i8,
        ))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = spacing::SPACE_2;
                let lbl = ui
                    .add(
                        egui::Label::new(
                            egui::RichText::new("NULL")
                                .small()
                                .font(mono_font())
                                .color(ink),
                        )
                        .sense(egui::Sense::click()),
                    )
                    .on_hover_text("Click to filter Grid to NULL join keys");
                if lbl.clicked() {
                    state.key_filter = if selected {
                        None
                    } else {
                        Some(filter_candidate)
                    };
                    out.actions.push(JoinWorkbenchAction::ToggleKeyFilter(
                        state.key_filter.clone(),
                    ));
                }
                ui.label(
                    egui::RichText::new(format!(
                        "{} {}",
                        format_int(null_rows),
                        plural(null_rows, "row", "rows"),
                    ))
                    .small()
                    .color(pal.text_secondary),
                );
                let mut checked = exclude_nulls;
                let toggle =
                    ui.checkbox(&mut checked, egui::RichText::new("Exclude NULLs").small());
                if let Some(clip) = clipped_rect(ui, toggle.rect) {
                    out.drawn.exclude_nulls_toggles.push((side, clip));
                }
                if toggle.changed() {
                    match side {
                        CleanSide::Left => state.cleaning.left_exclude_nulls = checked,
                        CleanSide::Right => state.cleaning.right_exclude_nulls = checked,
                    }
                    out.actions.push(JoinWorkbenchAction::SetExcludeNulls {
                        side,
                        exclude: checked,
                    });
                }
            });
        });
    ui.add_space(spacing::SPACE_1);
}

fn draw_mapping_popover(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    pal: Palette,
    out: &mut DrawOut<'_>,
) {
    let Some(mut pop) = state.mapping_popover.clone() else {
        return;
    };

    let suggestions = state
        .profile
        .as_ref()
        .and_then(|p| {
            let list = match pop.side {
                CleanSide::Left => &p.left_unmatched,
                CleanSide::Right => &p.right_unmatched,
            };
            list.iter().find(|e| e.display_value == pop.from_value)
        })
        .map(|e| e.suggestions.clone())
        .unwrap_or_default();

    let mut close = false;
    let resp = Popover::show(
        ui.ctx(),
        "bf-join-key-mapping-popover",
        pop.anchor,
        Anchor::Below,
        |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(
                    spacing::SPACE_3 as i8,
                    spacing::SPACE_3 as i8,
                ))
                .show(ui, |ui| {
                    ui.set_width(spacing::POPOVER_WIDTH);
                    ui.label(
                        egui::RichText::new(format!("Fix \"{}\"", pop.from_value))
                            .small()
                            .strong()
                            .color(pal.text_primary),
                    );
                    ui.add_space(spacing::SPACE_1);

                    if !suggestions.is_empty() {
                        ui.label(
                            egui::RichText::new("Suggestions")
                                .small()
                                .color(pal.text_muted),
                        );
                        for s in suggestions.iter().take(3) {
                            let label = format!("Map -> {} ({:.0}%)", s.target, s.score * 100.0);
                            let resp = ui
                                .add(egui::Button::new(egui::RichText::new(label).small()).small());
                            if let Some(clip) = clipped_rect(ui, resp.rect) {
                                out.drawn.popover_suggestions.push((s.target.clone(), clip));
                            }
                            if resp.clicked() {
                                let mapping = JoinKeyMapping {
                                    column: pop.column.clone(),
                                    from: pop.from_value.clone(),
                                    to: s.target.clone(),
                                };
                                upsert_mapping(&mut state.cleaning, pop.side, mapping.clone());
                                out.actions.push(JoinWorkbenchAction::AddMapping {
                                    side: pop.side,
                                    mapping,
                                });
                                close = true;
                            }
                        }
                        ui.add_space(spacing::SPACE_2);
                    }

                    ui.label(
                        egui::RichText::new("Custom target")
                            .small()
                            .color(pal.text_muted),
                    );
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = spacing::SPACE_1;
                        ui.add(
                            egui::TextEdit::singleline(&mut pop.custom_target)
                                .desired_width(150.0)
                                .font(mono_font())
                                .hint_text("Target value\u{2026}"),
                        );
                        let can_apply = !pop.custom_target.trim().is_empty();
                        if ui
                            .add_enabled(
                                can_apply,
                                egui::Button::new(egui::RichText::new("Apply").small()).small(),
                            )
                            .clicked()
                        {
                            let mapping = JoinKeyMapping {
                                column: pop.column.clone(),
                                from: pop.from_value.clone(),
                                to: pop.custom_target.trim().to_string(),
                            };
                            upsert_mapping(&mut state.cleaning, pop.side, mapping.clone());
                            out.actions.push(JoinWorkbenchAction::AddMapping {
                                side: pop.side,
                                mapping,
                            });
                            close = true;
                        }
                    });

                    ui.add_space(spacing::SPACE_2);
                    ui.separator();
                    ui.add_space(spacing::SPACE_1);

                    let exclude_resp = ui.add(
                        egui::Button::new(
                            egui::RichText::new("Exclude rows with this value")
                                .small()
                                .color(pal.danger_ink),
                        )
                        .small()
                        .fill(pal.danger_wash)
                        .stroke(egui::Stroke::new(1.0, pal.danger_border)),
                    );
                    if let Some(clip) = clipped_rect(ui, exclude_resp.rect) {
                        out.drawn.popover_exclude_button = Some(clip);
                    }
                    if exclude_resp.clicked() {
                        add_excluded_value(
                            &mut state.cleaning,
                            pop.side,
                            &pop.column,
                            &pop.from_value,
                        );
                        out.actions.push(JoinWorkbenchAction::ExcludeValue {
                            side: pop.side,
                            column: pop.column.clone(),
                            value: pop.from_value.clone(),
                        });
                        close = true;
                    }
                });
        },
    );

    if close || resp.dismissed {
        state.mapping_popover = None;
    } else {
        state.mapping_popover = Some(pop);
    }
}

fn draw_changes_bar(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    pal: Palette,
    out: &mut DrawOut<'_>,
) {
    let summary = format_changes_bar_summary(&state.cleaning);
    out.drawn.changes_bar_text = Some(summary.clone());

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = spacing::SPACE_3;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if draw_action_button(ui, "Undo all", false, pal, out).clicked() {
                state.cleaning = JoinCleaningSpec::default();
                out.actions.push(JoinWorkbenchAction::UndoAllCleaning);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(egui::RichText::new(&summary).small().color(pal.info_ink))
                        .truncate(),
                );
            });
        });
    });
}

fn format_changes_bar_summary(cleaning: &JoinCleaningSpec) -> String {
    let mut items = Vec::new();
    if cleaning.normalise.trim_spaces {
        items.push("Trim spaces".to_string());
    }
    if cleaning.normalise.ignore_case {
        items.push("Ignore case".to_string());
    }
    if cleaning.normalise.strip_accents {
        items.push("Strip accents".to_string());
    }
    if cleaning.normalise.ignore_whitespace {
        items.push("Strip spaces".to_string());
    }
    for m in cleaning
        .left_mappings
        .iter()
        .chain(cleaning.right_mappings.iter())
    {
        items.push(format!("\"{}\" -> \"{}\"", m.from, m.to));
    }
    for vals in cleaning
        .left_exclude_values
        .values()
        .chain(cleaning.right_exclude_values.values())
    {
        for v in vals {
            items.push(format!("Exclude \"{v}\""));
        }
    }
    if cleaning.left_exclude_nulls {
        items.push("Exclude left NULLs".to_string());
    }
    if cleaning.right_exclude_nulls {
        items.push("Exclude right NULLs".to_string());
    }
    format!(
        "Pre-join key fixes ({}): {}",
        cleaning.fix_count(),
        items.join(" \u{00b7} ")
    )
}

fn upsert_mapping(cleaning: &mut JoinCleaningSpec, side: CleanSide, mapping: JoinKeyMapping) {
    remove_excluded_value(cleaning, side, &mapping.column, &mapping.from);
    let list = match side {
        CleanSide::Left => &mut cleaning.left_mappings,
        CleanSide::Right => &mut cleaning.right_mappings,
    };
    if let Some(existing) = list
        .iter_mut()
        .find(|m| m.column.eq_ignore_ascii_case(&mapping.column) && m.from == mapping.from)
    {
        existing.to = mapping.to;
    } else {
        list.push(mapping);
    }
}

fn remove_mapping(cleaning: &mut JoinCleaningSpec, side: CleanSide, column: &str, from: &str) {
    let list = match side {
        CleanSide::Left => &mut cleaning.left_mappings,
        CleanSide::Right => &mut cleaning.right_mappings,
    };
    list.retain(|m| !(m.column.eq_ignore_ascii_case(column) && m.from == from));
}

fn add_excluded_value(cleaning: &mut JoinCleaningSpec, side: CleanSide, column: &str, value: &str) {
    remove_mapping(cleaning, side, column, value);
    let map: &mut BTreeMap<String, Vec<String>> = match side {
        CleanSide::Left => &mut cleaning.left_exclude_values,
        CleanSide::Right => &mut cleaning.right_exclude_values,
    };
    let existing_key = map.keys().find(|k| k.eq_ignore_ascii_case(column)).cloned();
    let key = existing_key.unwrap_or_else(|| column.to_string());
    let entry = map.entry(key).or_default();
    if !entry.iter().any(|v| v == value) {
        entry.push(value.to_string());
    }
}

fn remove_excluded_value(
    cleaning: &mut JoinCleaningSpec,
    side: CleanSide,
    column: &str,
    value: &str,
) {
    let map: &mut BTreeMap<String, Vec<String>> = match side {
        CleanSide::Left => &mut cleaning.left_exclude_values,
        CleanSide::Right => &mut cleaning.right_exclude_values,
    };
    let matched_keys: Vec<String> = map
        .keys()
        .filter(|k| k.eq_ignore_ascii_case(column))
        .cloned()
        .collect();
    for key in matched_keys {
        if let Some(vals) = map.get_mut(&key) {
            vals.retain(|v| v != value);
            if vals.is_empty() {
                map.remove(&key);
            }
        }
    }
}

/// Draw the Join Grid tab strip (`All | Matched (J) | Left Unmatched (L) | Right Unmatched (R)`
/// and optional duplicate-key diagnostic tab) plus any read-only sub-grid banner.
pub fn draw_join_grid_tabs(
    ui: &mut egui::Ui,
    state: &mut JoinWorkbenchState,
    theme: Mode,
) -> (Vec<JoinWorkbenchAction>, JoinGridTabsDrawn) {
    let pal = Palette::from_mode(theme);
    let mut actions = Vec::new();
    let mut drawn = JoinGridTabsDrawn::default();

    let mut visible_tabs: Vec<(JoinGridTab, String)> = Vec::new();
    let all_label = match &state.profile {
        Some(p) => format!("All output ({})", format_int(p.output_rows)),
        None => "All output".to_string(),
    };
    visible_tabs.push((JoinGridTab::All, all_label));

    if state.kind != JoinKind::Cross {
        if tab_mode(state.kind, JoinGridTab::Matched) != TabMode::Hidden {
            let label = match &state.profile {
                Some(p) => {
                    let n = if state.kind == JoinKind::Anti {
                        p.left_matched_rows
                    } else {
                        p.matched_output_rows
                    };
                    format!("Matched \u{00b7} J ({})", format_int(n))
                }
                None => "Matched \u{00b7} J".to_string(),
            };
            visible_tabs.push((JoinGridTab::Matched, label));
        }

        if tab_mode(state.kind, JoinGridTab::LeftUnmatched) != TabMode::Hidden {
            let label = match &state.profile {
                Some(p) => format!(
                    "Left Unmatched \u{00b7} L ({})",
                    format_int(p.left_unmatched_rows)
                ),
                None => "Left Unmatched \u{00b7} L".to_string(),
            };
            visible_tabs.push((JoinGridTab::LeftUnmatched, label));
        }

        if tab_mode(state.kind, JoinGridTab::RightUnmatched) != TabMode::Hidden {
            let label = match &state.profile {
                Some(p) => format!(
                    "Right Unmatched \u{00b7} R ({})",
                    format_int(p.right_unmatched_rows)
                ),
                None => "Right Unmatched \u{00b7} R".to_string(),
            };
            visible_tabs.push((JoinGridTab::RightUnmatched, label));
        }

        if let Some(p) = &state.profile {
            if duplicate_keys_available(state, p) {
                let (dup_count, side_word) = match state.kind {
                    JoinKind::Right => (p.left_duplicate_keys, "left"),
                    _ => (p.right_duplicate_keys, "right"),
                };
                visible_tabs.push((
                    JoinGridTab::DuplicateKeys,
                    format!("Duplicate {side_word} keys ({})", format_int(dup_count)),
                ));
            }
        }
    }

    if !visible_tabs.iter().any(|(t, _)| *t == state.active_tab) {
        state.active_tab = JoinGridTab::All;
    }
    let effective_tab = state.active_tab;

    let strip_resp = egui::Frame::new()
        .fill(pal.tab_bar_bg)
        .corner_radius(radius::NONE)
        .inner_margin(egui::Margin::symmetric(
            spacing::SPACE_4 as i8,
            spacing::SPACE_1 as i8,
        ))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = spacing::SPACE_4;
                ui.spacing_mut().item_spacing.y = spacing::SPACE_1;
                for (tab, label) in &visible_tabs {
                    let active = *tab == effective_tab;
                    let ink = if active {
                        pal.text_primary
                    } else {
                        pal.text_secondary
                    };
                    let resp = ui.add(
                        egui::Button::new(egui::RichText::new(label).small().color(ink))
                            .frame(false),
                    );
                    if let Some(clip) = clipped_rect(ui, resp.rect) {
                        if active {
                            let underline = egui::Rect::from_min_max(
                                egui::pos2(resp.rect.left(), resp.rect.bottom()),
                                egui::pos2(resp.rect.right(), resp.rect.bottom() + 2.0),
                            );
                            if let Some(line_clip) = clipped_rect(ui, underline) {
                                ui.painter().with_clip_rect(line_clip).rect_filled(
                                    underline,
                                    radius::NONE,
                                    pal.tab_active_bar,
                                );
                            }
                        }
                        drawn.tabs.push((*tab, label.clone(), clip));
                    }
                    if resp.clicked() && state.active_tab != *tab {
                        state.active_tab = *tab;
                        actions.push(JoinWorkbenchAction::SelectTab(*tab));
                    }
                }
            });
        });

    let mut total_rect = strip_resp.response.rect;

    if state.effective_tab_mode(effective_tab) == TabMode::ReadOnlySubGrid {
        drawn.read_only_subgrid = true;
        let source_table = match effective_tab {
            JoinGridTab::Matched | JoinGridTab::LeftUnmatched => state.left_table.clone(),
            JoinGridTab::RightUnmatched => state.right_table.clone(),
            JoinGridTab::DuplicateKeys => match state.kind {
                JoinKind::Right => state.left_table.clone(),
                _ => state.right_table.clone(),
            },
            JoinGridTab::All => state.left_table.clone(),
        };

        let banner_text = match effective_tab {
            JoinGridTab::DuplicateKeys => format!(
                "Read-only diagnostic view: duplicate join keys in {source_table} multiply joined rows."
            ),
            _ if tab_mode(state.kind, effective_tab) != TabMode::ReadOnlySubGrid => format!(
                "Read-only diagnostic view: exact {source_table} rows for this join slice."
            ),
            _ => format!(
                "Read-only diagnostic view: these rows from {source_table} are excluded by {}.",
                state.kind.sql_keyword()
            ),
        };
        drawn.readonly_banner_text = Some(banner_text.clone());

        let banner_resp = egui::Frame::new()
            .fill(pal.info_wash)
            .stroke(egui::Stroke::new(1.0, pal.info_border))
            .corner_radius(radius::NONE)
            .inner_margin(egui::Margin::symmetric(
                spacing::SPACE_4 as i8,
                spacing::SPACE_1 as i8,
            ))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = spacing::SPACE_3;
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let open_label = format!("Open {source_table} in Grid");
                        let open_resp = ui.add(
                            egui::Button::new(egui::RichText::new(&open_label).small()).small(),
                        );
                        if let Some(clip) = clipped_rect(ui, open_resp.rect) {
                            drawn.banner_buttons.push((open_label, clip));
                        }
                        if open_resp.clicked() {
                            actions
                                .push(JoinWorkbenchAction::OpenSourceTable(source_table.clone()));
                        }

                        if effective_tab == JoinGridTab::DuplicateKeys {
                            let dedup_label = format!("Deduplicate {source_table}");
                            let dedup_resp = ui.add(
                                egui::Button::new(egui::RichText::new(&dedup_label).small())
                                    .small(),
                            );
                            if let Some(clip) = clipped_rect(ui, dedup_resp.rect) {
                                drawn.banner_buttons.push((dedup_label, clip));
                            }
                            if dedup_resp.clicked() {
                                actions.push(JoinWorkbenchAction::DeduplicateTable(
                                    source_table.clone(),
                                ));
                            }
                        }

                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&banner_text)
                                        .small()
                                        .color(pal.info_ink),
                                )
                                .truncate(),
                            );
                        });
                    });
                });
            });
        total_rect = total_rect.union(banner_resp.response.rect);
    }

    drawn.rect = total_rect;
    (actions, drawn)
}

#[cfg(test)]
mod tests {
    use brightfield_engine::join_profile::{
        DuplicateKeyEntry, KeySuggestion, MatchedKeyEntry, ObservedCardinality, ProfileScope,
        UnmatchedKeyEntry,
    };

    use super::*;

    fn run_frame<R>(
        ctx: &egui::Context,
        size: egui::Vec2,
        mut draw: impl FnMut(&mut egui::Ui) -> R,
    ) -> R {
        run_frame_with_events(ctx, size, Vec::new(), |ui| draw(ui))
    }

    fn run_frame_with_events<R>(
        ctx: &egui::Context,
        size: egui::Vec2,
        events: Vec<egui::Event>,
        mut draw: impl FnMut(&mut egui::Ui) -> R,
    ) -> R {
        let mut out = None;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                out = Some(draw(ui));
            });
        });
        out.expect("frame ran")
    }

    fn click_events(pos: egui::Pos2) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    fn clean_profile() -> JoinProfile {
        JoinProfile {
            kind: JoinKind::Left,
            scope: ProfileScope::VerifiedFullData,
            cardinality: ObservedCardinality::ManyToOne,
            left_total_rows: 1_000,
            left_matched_rows: 1_000,
            left_unmatched_rows: 0,
            left_null_key_rows: 0,
            right_total_rows: 50,
            right_matched_rows: 50,
            right_unmatched_rows: 0,
            right_null_key_rows: 0,
            matched_output_rows: 1_000,
            output_rows: 1_000,
            left_extra_rows: 0,
            right_extra_rows: 0,
            matched_fanout_ratio: 1.0,
            left_duplicate_keys: 0,
            right_duplicate_keys: 0,
            left_unmatched_distinct: 0,
            right_unmatched_distinct: 0,
            left_unmatched: Vec::new(),
            right_unmatched: Vec::new(),
            matched_keys: vec![MatchedKeyEntry {
                display_value: "US".into(),
                key_values: vec!["US".into()],
                left_rows: 500,
                right_rows: 1,
                output_rows: 500,
            }],
            top_duplicate_keys: Vec::new(),
            normalise_recovery_rows: 0,
            is_custom_condition: false,
        }
    }

    fn unmatched_profile() -> JoinProfile {
        JoinProfile {
            kind: JoinKind::Left,
            scope: ProfileScope::VerifiedFullData,
            cardinality: ObservedCardinality::ManyToOne,
            left_total_rows: 33_200,
            left_matched_rows: 31_052,
            left_unmatched_rows: 2_148,
            left_null_key_rows: 120,
            right_total_rows: 202,
            right_matched_rows: 190,
            right_unmatched_rows: 12,
            right_null_key_rows: 0,
            matched_output_rows: 31_052,
            output_rows: 33_200,
            left_extra_rows: 0,
            right_extra_rows: 0,
            matched_fanout_ratio: 1.0,
            left_duplicate_keys: 0,
            right_duplicate_keys: 0,
            left_unmatched_distinct: 8,
            right_unmatched_distinct: 12,
            left_unmatched: vec![
                UnmatchedKeyEntry {
                    display_value: "U.S.A.".into(),
                    key_values: vec!["U.S.A.".into()],
                    row_count: 1_200,
                    suggestions: vec![
                        KeySuggestion {
                            target: "United States".into(),
                            score: 0.91,
                            one_click: true,
                        },
                        KeySuggestion {
                            target: "USA".into(),
                            score: 0.85,
                            one_click: false,
                        },
                    ],
                },
                UnmatchedKeyEntry {
                    display_value: "UK".into(),
                    key_values: vec!["UK".into()],
                    row_count: 828,
                    suggestions: vec![KeySuggestion {
                        target: "United Kingdom".into(),
                        score: 0.82,
                        one_click: false,
                    }],
                },
            ],
            right_unmatched: vec![UnmatchedKeyEntry {
                display_value: "Antarctica".into(),
                key_values: vec!["Antarctica".into()],
                row_count: 1,
                suggestions: Vec::new(),
            }],
            matched_keys: vec![MatchedKeyEntry {
                display_value: "United States".into(),
                key_values: vec!["United States".into()],
                left_rows: 12_000,
                right_rows: 1,
                output_rows: 12_000,
            }],
            top_duplicate_keys: Vec::new(),
            normalise_recovery_rows: 412,
            is_custom_condition: false,
        }
    }

    fn fanout_profile() -> JoinProfile {
        JoinProfile {
            kind: JoinKind::Left,
            scope: ProfileScope::VerifiedFullData,
            cardinality: ObservedCardinality::ManyToMany,
            left_total_rows: 33_200,
            left_matched_rows: 33_200,
            left_unmatched_rows: 0,
            left_null_key_rows: 0,
            right_total_rows: 220,
            right_matched_rows: 220,
            right_unmatched_rows: 0,
            right_null_key_rows: 0,
            matched_output_rows: 39_180,
            output_rows: 39_180,
            left_extra_rows: 5_980,
            right_extra_rows: 0,
            matched_fanout_ratio: 1.18,
            left_duplicate_keys: 33_000,
            right_duplicate_keys: 14,
            left_unmatched_distinct: 0,
            right_unmatched_distinct: 0,
            left_unmatched: Vec::new(),
            right_unmatched: Vec::new(),
            matched_keys: Vec::new(),
            top_duplicate_keys: vec![DuplicateKeyEntry {
                display_value: "US".into(),
                key_values: vec!["US".into()],
                multiplicity: 3,
                other_side_rows: 2_990,
                extra_rows: 5_980,
            }],
            normalise_recovery_rows: 0,
            is_custom_condition: false,
        }
    }

    #[test]
    fn a_profile_error_replaces_the_previous_profile() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);
        let mut state = JoinWorkbenchState::new(
            "airports",
            "runways",
            JoinKind::Left,
            vec![JoinClause::new("id", "airport_ident")],
        );
        state.expanded = false;
        state.profile = Some(clean_profile());
        state.show_profile_error("Cannot join these columns: reason".to_string());
        let (_, drawn) = run_frame(&ctx, egui::vec2(1200.0, 200.0), |ui| {
            draw_collapsed_strip(ui, &mut state, Mode::Light)
        });
        let text = drawn.collapsed_strip_text.expect("strip text");
        assert!(
            text.contains("Cannot join these columns: reason") && !text.contains("matched"),
            "{text}"
        );
    }

    #[test]
    fn collapsed_strip_wording_for_clean_unmatched_and_fanout() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);

        // (a) Clean 100% matched N:1 (1.00x)
        let mut clean = JoinWorkbenchState::new(
            "orders",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "code")],
        );
        clean.expanded = false;
        clean.profile = Some(clean_profile());
        let (_, drawn_clean) = run_frame(&ctx, egui::vec2(1200.0, 200.0), |ui| {
            draw_collapsed_strip(ui, &mut clean, Mode::Light)
        });
        let clean_text = drawn_clean
            .collapsed_strip_text
            .as_deref()
            .expect("clean collapsed strip text");
        assert!(
            clean_text.contains("100% matched") && clean_text.contains("N:1 (1.00x)"),
            "unexpected clean strip text: {clean_text}"
        );
        assert!(
            drawn_clean
                .action_buttons
                .iter()
                .any(|(label, _)| label == "Expand Join Profile"),
            "missing Expand Join Profile button: {:?}",
            drawn_clean.action_buttons
        );

        // (b) Unmatched warning
        let mut unmatched = JoinWorkbenchState::new(
            "orders",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "code")],
        );
        unmatched.expanded = false;
        unmatched.profile = Some(unmatched_profile());
        let (_, drawn_unmatched) = run_frame(&ctx, egui::vec2(1200.0, 200.0), |ui| {
            draw_collapsed_strip(ui, &mut unmatched, Mode::Light)
        });
        let unmatched_text = drawn_unmatched
            .collapsed_strip_text
            .as_deref()
            .expect("unmatched collapsed strip text");
        assert!(
            unmatched_text.contains("8 unmatched values (2,148 rows)"),
            "unexpected unmatched strip text: {unmatched_text}"
        );
        assert!(
            drawn_unmatched
                .action_buttons
                .iter()
                .any(|(label, _)| label == "Show unmatched (2,148)"),
            "missing Show unmatched button: {:?}",
            drawn_unmatched.action_buttons
        );
        assert!(
            drawn_unmatched
                .action_buttons
                .iter()
                .any(|(label, _)| label == "Expand Join Profile"),
            "missing Expand Join Profile button: {:?}",
            drawn_unmatched.action_buttons
        );

        // (c) Fan-out danger
        let mut fanout = JoinWorkbenchState::new(
            "orders",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "code")],
        );
        fanout.expanded = false;
        fanout.profile = Some(fanout_profile());
        let (_, drawn_fanout) = run_frame(&ctx, egui::vec2(1200.0, 200.0), |ui| {
            draw_collapsed_strip(ui, &mut fanout, Mode::Light)
        });
        let fanout_text = drawn_fanout
            .collapsed_strip_text
            .as_deref()
            .expect("fanout collapsed strip text");
        assert!(
            fanout_text.starts_with("Row multiplication:")
                && fanout_text.contains("+5,980 extra rows"),
            "unexpected fanout strip text: {fanout_text}"
        );
        assert!(
            drawn_fanout
                .action_buttons
                .iter()
                .any(|(label, _)| label == "Inspect duplicates"),
            "missing Inspect duplicates button: {:?}",
            drawn_fanout.action_buttons
        );
        assert!(
            drawn_fanout
                .action_buttons
                .iter()
                .any(|(label, _)| label == "Expand Join Profile"),
            "missing Expand Join Profile button: {:?}",
            drawn_fanout.action_buttons
        );
    }

    /// The Changes bar is added below the columns, so it must not take their
    /// room: a chip that slid out of view could not be clicked again.
    #[test]
    fn the_changes_bar_appearing_leaves_the_columns_where_they_were() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);
        let mut state = JoinWorkbenchState::new(
            "orders",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "code")],
        );
        state.profile = Some(unmatched_profile());
        let cols = vec!["country".to_string(), "code".to_string()];
        let mode_ctx = JoinWorkbenchMode::GridDraft;
        let draw = |state: &mut JoinWorkbenchState| {
            run_frame(&ctx, egui::vec2(1280.0, 600.0), |ui| {
                draw_workbench(ui, state, &mode_ctx, &cols, &cols, Mode::Light)
            })
            .1
        };

        let before = draw(&mut state);
        state.cleaning.normalise.trim_spaces = true;
        let after = draw(&mut state);

        assert!(after.changes_bar_text.is_some(), "the Changes bar drew");
        assert_eq!(after.normalise_chips, before.normalise_chips);
        assert_eq!(after.summary_bars.len(), before.summary_bars.len());
    }

    /// A host on a short pane hands over less room than the panel asks for.
    #[test]
    fn a_short_host_keeps_the_whole_changes_bar_in_view() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);
        let mut state = JoinWorkbenchState::new(
            "orders",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "code")],
        );
        state.profile = Some(unmatched_profile());
        state.cleaning.normalise.trim_spaces = true;
        let cols = vec!["country".to_string(), "code".to_string()];
        let mode_ctx = JoinWorkbenchMode::GridDraft;

        let mut draw = |pane_height: f32| {
            let (_, drawn) = run_frame(&ctx, egui::vec2(1280.0, pane_height), |ui| {
                draw_workbench(ui, &mut state, &mode_ctx, &cols, &cols, Mode::Light)
            });
            let undo = drawn
                .action_buttons
                .iter()
                .find(|(label, _)| label == "Undo all")
                .expect("Undo all drew")
                .1;
            (drawn.rect, undo)
        };
        let (_, tall_undo) = draw(600.0);
        let (panel, undo) = draw(200.0);

        // A recorded button rect is clipped to the pane, so compare heights.
        assert!(
            panel.max.y <= 200.0,
            "the panel runs past the pane: {panel:?}"
        );
        assert!(
            (undo.height() - tall_undo.height()).abs() < 0.5,
            "Undo all is cut off: {undo:?} against {tall_undo:?}"
        );
    }

    #[test]
    fn expanded_workbench_renders_three_columns_venn_bars_normalise_and_changes_bar() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);

        let mut state = JoinWorkbenchState::new(
            "orders",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "code")],
        );
        state.profile = Some(unmatched_profile());
        let left_cols = vec!["country".to_string(), "amount".to_string()];
        let right_cols = vec!["code".to_string(), "name".to_string()];
        let mode_ctx = JoinWorkbenchMode::GridDraft;

        let (_, drawn) = run_frame(&ctx, egui::vec2(1280.0, 400.0), |ui| {
            draw_workbench(
                ui,
                &mut state,
                &mode_ctx,
                &left_cols,
                &right_cols,
                Mode::Light,
            )
        });

        // All 7 Venn join kinds rendered
        assert_eq!(drawn.venn_kinds.len(), 7, "expected 7 Venn kinds");
        for kind in JoinKind::ALL {
            assert!(
                drawn.venn_kinds.iter().any(|(k, _)| *k == kind),
                "missing Venn kind {kind:?}"
            );
        }

        // Included / Excluded bars rendered
        assert!(
            drawn
                .summary_bars
                .iter()
                .any(|(slice, _, _)| *slice == BarSlice::LeftIncluded)
                && drawn
                    .summary_bars
                    .iter()
                    .any(|(slice, _, _)| *slice == BarSlice::LeftExcluded)
                && drawn
                    .summary_bars
                    .iter()
                    .any(|(slice, _, _)| *slice == BarSlice::RightIncluded)
                && drawn
                    .summary_bars
                    .iter()
                    .any(|(slice, _, _)| *slice == BarSlice::RightExcluded),
            "expected left and right Included/Excluded bars: {:?}",
            drawn.summary_bars
        );

        // Quick Normalise chips + 1-click recovery badge
        assert_eq!(drawn.normalise_chips.len(), 4, "expected 4 normalise chips");
        let (badge, _) = drawn
            .normalise_recovery_badge
            .as_ref()
            .expect("expected normalise recovery badge");
        assert!(
            badge.contains("412"),
            "recovery badge should name recovered rows: {badge}"
        );

        // Left & right unmatched key lists + 1-click Map button
        assert!(
            drawn.left_unmatched_keys.contains(&"U.S.A.".to_string()),
            "missing U.S.A. in left unmatched keys: {:?}",
            drawn.left_unmatched_keys
        );
        assert!(
            drawn
                .right_unmatched_keys
                .contains(&"Antarctica".to_string()),
            "missing Antarctica in right unmatched keys: {:?}",
            drawn.right_unmatched_keys
        );
        assert!(
            drawn
                .map_buttons
                .iter()
                .any(|(from, to, _)| from == "U.S.A." && to == "United States"),
            "missing 1-click Map button: {:?}",
            drawn.map_buttons
        );
        assert!(
            !drawn.map_buttons.iter().any(|(from, _, _)| from == "UK"),
            "a near spelling must not be offered in one click: {:?}",
            drawn.map_buttons
        );
        assert!(
            drawn.changes_bar_text.is_none(),
            "changes bar should be absent before any fixes"
        );

        // Click the 1-click Map -> United States button and verify AddMapping + Pre-join key fixes (1)
        let map_rect = drawn
            .map_buttons
            .iter()
            .find(|(from, to, _)| from == "U.S.A." && to == "United States")
            .expect("map button rect")
            .2;
        let (actions, drawn_after) = run_frame_with_events(
            &ctx,
            egui::vec2(1280.0, 400.0),
            click_events(map_rect.center()),
            |ui| {
                draw_workbench(
                    ui,
                    &mut state,
                    &mode_ctx,
                    &left_cols,
                    &right_cols,
                    Mode::Light,
                )
            },
        );
        assert!(
            actions.contains(&JoinWorkbenchAction::AddMapping {
                side: CleanSide::Left,
                mapping: JoinKeyMapping {
                    column: "country".into(),
                    from: "U.S.A.".into(),
                    to: "United States".into(),
                },
            }),
            "clicking Map button should emit AddMapping: {actions:?}"
        );
        let bar = drawn_after
            .changes_bar_text
            .as_deref()
            .expect("expected Pre-join key fixes changes bar");
        assert!(
            bar.starts_with("Pre-join key fixes (1):"),
            "unexpected changes bar copy: {bar}"
        );
    }

    #[test]
    fn custom_condition_shows_equality_note_in_columns_two_and_three() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);

        let mut state = JoinWorkbenchState::new("events", "windows", JoinKind::Inner, Vec::new());
        state.advanced_condition =
            Some("events.ts BETWEEN windows.start_ts AND windows.end_ts".into());
        let mut prof = clean_profile();
        prof.kind = JoinKind::Inner;
        prof.is_custom_condition = true;
        state.profile = Some(prof);

        let left_cols = vec!["ts".to_string()];
        let right_cols = vec!["start_ts".to_string(), "end_ts".to_string()];
        let mode_ctx = JoinWorkbenchMode::GridDraft;

        let (_, drawn) = run_frame(&ctx, egui::vec2(1280.0, 400.0), |ui| {
            draw_workbench(
                ui,
                &mut state,
                &mode_ctx,
                &left_cols,
                &right_cols,
                Mode::Light,
            )
        });

        assert_eq!(
            drawn.left_column_note.as_deref(),
            Some(CUSTOM_CONDITION_KEY_NOTE)
        );
        assert_eq!(
            drawn.right_column_note.as_deref(),
            Some(CUSTOM_CONDITION_KEY_NOTE)
        );
    }

    #[test]
    fn grid_tabs_omit_jlr_on_cross_and_show_readonly_banner_on_dropped_subgrid() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);

        // Cross join renders only All output
        let mut cross = JoinWorkbenchState::new("a", "b", JoinKind::Cross, Vec::new());
        let mut cross_prof = clean_profile();
        cross_prof.kind = JoinKind::Cross;
        cross_prof.cardinality = ObservedCardinality::Cross;
        cross_prof.output_rows = 50_000;
        cross.profile = Some(cross_prof);

        let (_, drawn_cross) = run_frame(&ctx, egui::vec2(1000.0, 120.0), |ui| {
            draw_join_grid_tabs(ui, &mut cross, Mode::Light)
        });
        assert_eq!(
            drawn_cross.tabs.len(),
            1,
            "cross should render only All output"
        );
        assert_eq!(drawn_cross.tabs[0].0, JoinGridTab::All);
        assert!(
            drawn_cross.tabs[0].1.starts_with("All output"),
            "unexpected cross tab label: {}",
            drawn_cross.tabs[0].1
        );
        assert!(!drawn_cross.read_only_subgrid);

        // Right Unmatched · R on a LEFT JOIN is ReadOnlySubGrid with Open <table> in Grid
        let mut left_state = JoinWorkbenchState::new(
            "orders",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "code")],
        );
        left_state.profile = Some(unmatched_profile());
        left_state.active_tab = JoinGridTab::RightUnmatched;

        let (_, drawn_left) = run_frame(&ctx, egui::vec2(1000.0, 120.0), |ui| {
            draw_join_grid_tabs(ui, &mut left_state, Mode::Light)
        });
        assert!(
            drawn_left.read_only_subgrid,
            "RightUnmatched on LEFT JOIN should be read_only_subgrid"
        );
        assert!(
            drawn_left
                .banner_buttons
                .iter()
                .any(|(label, _)| label == "Open countries in Grid"),
            "missing Open countries in Grid button: {:?}",
            drawn_left.banner_buttons
        );
    }

    #[test]
    fn prefix_hidden_on_semi_and_anti_and_mode_actions_match_context() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Dark);

        let left_cols = vec!["id".to_string()];
        let right_cols = vec!["id".to_string()];

        for (kind, expect_prefix) in [
            (JoinKind::Left, true),
            (JoinKind::Semi, false),
            (JoinKind::Anti, false),
        ] {
            let mut state = JoinWorkbenchState::new(
                "orders",
                "customers",
                kind,
                vec![JoinClause::new("id", "id")],
            );
            state.profile = Some(clean_profile());
            let mode = JoinWorkbenchMode::ModelEdge {
                relationship: "orders_customers".into(),
                is_proposal: true,
                materialised_step: None,
                schema_warning: None,
            };
            let (_, drawn) = run_frame(&ctx, egui::vec2(1280.0, 400.0), |ui| {
                draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Dark)
            });
            assert_eq!(
                drawn.prefix_shown, expect_prefix,
                "prefix visibility mismatch for {kind:?}"
            );
            assert!(
                drawn
                    .action_buttons
                    .iter()
                    .any(|(l, _)| l == "Materialise as Protocol step ->"),
                "expected Materialise button in ModelEdge mode: {:?}",
                drawn.action_buttons
            );
            assert!(
                drawn.action_buttons.iter().any(|(l, _)| l == "Keep"),
                "expected Keep button for proposal in ModelEdge mode"
            );
        }

        // GridCommitted mode with schema_warning shows Confirm rewrite / Cancel bar.
        let mut committed = JoinWorkbenchState::new(
            "orders",
            "customers",
            JoinKind::Left,
            vec![JoinClause::new("id", "id")],
        );
        committed.profile = Some(clean_profile());
        let mode = JoinWorkbenchMode::GridCommitted {
            step_name: "orders_with_customers".into(),
            dirty: true,
            schema_warning: Some("Affects downstream chart sales_by_region".into()),
        };
        let (_, drawn) = run_frame(&ctx, egui::vec2(1280.0, 400.0), |ui| {
            draw_workbench(
                ui,
                &mut committed,
                &mode,
                &left_cols,
                &right_cols,
                Mode::Dark,
            )
        });
        assert_eq!(
            drawn.schema_warning_bar.as_deref(),
            Some("Affects downstream chart sales_by_region")
        );
        assert!(drawn
            .action_buttons
            .iter()
            .any(|(l, _)| l == "Confirm rewrite"));
        assert!(drawn
            .action_buttons
            .iter()
            .any(|(l, _)| l == "Apply changes"));
    }

    #[test]
    fn duplicate_keys_tab_shows_deduplicate_action_and_side_specific_label() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);

        let mut state = JoinWorkbenchState::new(
            "orders",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "code")],
        );
        state.profile = Some(fanout_profile());
        state.active_tab = JoinGridTab::DuplicateKeys;

        let (_, drawn) = run_frame(&ctx, egui::vec2(1200.0, 120.0), |ui| {
            draw_join_grid_tabs(ui, &mut state, Mode::Light)
        });
        assert!(drawn.read_only_subgrid);
        assert!(
            drawn
                .tabs
                .iter()
                .any(|(t, l, _)| *t == JoinGridTab::DuplicateKeys
                    && l == "Duplicate right keys (14)"),
            "expected Duplicate right keys tab: {:?}",
            drawn.tabs
        );
        assert!(
            drawn
                .banner_buttons
                .iter()
                .any(|(l, _)| l == "Deduplicate countries"),
            "expected Deduplicate countries button: {:?}",
            drawn.banner_buttons
        );
        assert!(
            drawn
                .banner_buttons
                .iter()
                .any(|(l, _)| l == "Open countries in Grid"),
            "expected Open countries in Grid button: {:?}",
            drawn.banner_buttons
        );
    }

    #[test]
    fn incomplete_summary_bar_caps_percentage_below_hundred_and_formats_commas() {
        assert_eq!(format_int(0), "0");
        assert_eq!(format_int(999), "999");
        assert_eq!(format_int(2_148), "2,148");
        assert_eq!(format_int(1_234_567), "1,234,567");

        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);

        let mut state = JoinWorkbenchState::new(
            "orders",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "code")],
        );
        let mut prof = clean_profile();
        prof.left_total_rows = 100_000;
        prof.left_matched_rows = 99_999;
        prof.left_unmatched_rows = 1;
        prof.left_unmatched_distinct = 1;
        state.profile = Some(prof);

        let left_cols = vec!["country".to_string()];
        let right_cols = vec!["code".to_string()];
        let (_, drawn) = run_frame(&ctx, egui::vec2(1280.0, 400.0), |ui| {
            draw_workbench(
                ui,
                &mut state,
                &JoinWorkbenchMode::GridDraft,
                &left_cols,
                &right_cols,
                Mode::Light,
            )
        });
        let left_inc_label = drawn
            .summary_bars
            .iter()
            .find(|(s, _, _)| *s == BarSlice::LeftIncluded)
            .map(|(_, l, _)| l.as_str())
            .expect("LeftIncluded bar");
        assert!(
            left_inc_label.contains("99.9%") && !left_inc_label.contains("100%"),
            "incomplete match bar must cap at 99.9%, got: {left_inc_label}"
        );
    }

    #[test]
    fn interactive_clicks_emit_venn_bar_normalise_and_undo_all_actions() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);

        let mut state = JoinWorkbenchState::new(
            "orders",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "code")],
        );
        state.height = MAX_WORKBENCH_HEIGHT;
        state.profile = Some(unmatched_profile());
        let left_cols = vec!["country".to_string()];
        let right_cols = vec!["code".to_string()];
        let mode = JoinWorkbenchMode::GridDraft;

        // First frame to record control rects.
        let (_, drawn) = run_frame(&ctx, egui::vec2(1280.0, 500.0), |ui| {
            draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light)
        });

        // Click the Inner Venn diagram button.
        let inner_rect = drawn
            .venn_kinds
            .iter()
            .find(|(k, _)| *k == JoinKind::Inner)
            .expect("Inner Venn rect")
            .1;
        let (actions, drawn) = run_frame_with_events(
            &ctx,
            egui::vec2(1280.0, 500.0),
            click_events(inner_rect.center()),
            |ui| draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light),
        );
        assert!(
            actions.contains(&JoinWorkbenchAction::SetKind(JoinKind::Inner)),
            "clicking Inner Venn should emit SetKind(Inner): {actions:?}"
        );
        assert_eq!(state.kind, JoinKind::Inner);

        // Click the 1-click normalise recovery badge.
        let (_, badge_rect) = drawn
            .normalise_recovery_badge
            .as_ref()
            .expect("normalise recovery badge");
        let (actions, drawn) = run_frame_with_events(
            &ctx,
            egui::vec2(1280.0, 500.0),
            click_events(badge_rect.center()),
            |ui| draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light),
        );
        assert!(
            actions.contains(&JoinWorkbenchAction::SetNormalise(JoinNormaliseFlags {
                trim_spaces: true,
                ignore_case: true,
                strip_accents: false,
                ignore_whitespace: false,
            })),
            "clicking recovery badge should enable Trim + Ignore case: {actions:?}"
        );
        assert!(
            drawn
                .changes_bar_text
                .as_deref()
                .is_some_and(|t| t.starts_with("Pre-join key fixes (2):")),
            "expected Pre-join key fixes (2) after recovery badge: {:?}",
            drawn.changes_bar_text
        );

        // Click Undo all on the Changes bar.
        let undo_rect = drawn
            .action_buttons
            .iter()
            .find(|(l, _)| l == "Undo all")
            .expect("Undo all button rect")
            .1;
        let (actions, _) = run_frame_with_events(
            &ctx,
            egui::vec2(1280.0, 500.0),
            click_events(undo_rect.center()),
            |ui| draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light),
        );
        assert!(
            actions.contains(&JoinWorkbenchAction::UndoAllCleaning),
            "clicking Undo all should emit UndoAllCleaning: {actions:?}"
        );
        assert!(state.cleaning.is_empty());
        let (_, drawn) = run_frame(&ctx, egui::vec2(1280.0, 500.0), |ui| {
            draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light)
        });
        assert!(drawn.changes_bar_text.is_none());

        // Click a summary bar segment to toggle bar_filter.
        let left_exc_rect = drawn
            .summary_bars
            .iter()
            .find(|(s, _, _)| *s == BarSlice::LeftExcluded)
            .expect("LeftExcluded bar rect")
            .2;
        let (actions, _) = run_frame_with_events(
            &ctx,
            egui::vec2(1280.0, 500.0),
            click_events(left_exc_rect.center()),
            |ui| draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light),
        );
        assert!(
            actions.contains(&JoinWorkbenchAction::ToggleBarFilter(Some(
                BarSlice::LeftExcluded
            ))),
            "clicking LeftExcluded bar should toggle bar_filter: {actions:?}"
        );
        assert_eq!(state.bar_filter, Some(BarSlice::LeftExcluded));
    }

    #[test]
    fn custom_condition_fanout_with_zero_duplicates_omits_duplicate_actions() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);

        let mut state = JoinWorkbenchState::new("events", "windows", JoinKind::Inner, Vec::new());
        state.height = MAX_WORKBENCH_HEIGHT;
        state.advanced_condition =
            Some("events.ts BETWEEN windows.start_ts AND windows.end_ts".into());
        let mut prof = clean_profile();
        prof.kind = JoinKind::Inner;
        prof.is_custom_condition = true;
        prof.cardinality = ObservedCardinality::ManyToMany;
        prof.left_total_rows = 3;
        prof.left_matched_rows = 3;
        prof.right_total_rows = 2;
        prof.right_matched_rows = 2;
        prof.matched_output_rows = 5;
        prof.output_rows = 5;
        prof.left_extra_rows = 2;
        prof.matched_fanout_ratio = 5.0 / 3.0;
        prof.right_duplicate_keys = 0;
        prof.left_duplicate_keys = 0;
        state.profile = Some(prof);

        // Collapsed strip omits "0 duplicate" and Inspect duplicates
        let (_, strip) = run_frame(&ctx, egui::vec2(1200.0, 200.0), |ui| {
            draw_collapsed_strip(ui, &mut state, Mode::Light)
        });
        let strip_text = strip
            .collapsed_strip_text
            .as_deref()
            .expect("collapsed strip text");
        assert_eq!(
            strip_text,
            "Row multiplication: 3 -> 5 rows (1.67x) \u{00b7} +2 extra rows"
        );
        assert!(
            !strip
                .action_buttons
                .iter()
                .any(|(l, _)| l == "Inspect duplicates"),
            "Inspect duplicates must be omitted when dup_count == 0: {:?}",
            strip.action_buttons
        );

        // Expanded workbench omits "0 duplicate", Inspect duplicates, and Deduplicate
        let left_cols = vec!["ts".to_string()];
        let right_cols = vec!["start_ts".to_string(), "end_ts".to_string()];
        let (_, wb) = run_frame(&ctx, egui::vec2(1280.0, 500.0), |ui| {
            draw_workbench(
                ui,
                &mut state,
                &JoinWorkbenchMode::GridDraft,
                &left_cols,
                &right_cols,
                Mode::Light,
            )
        });
        let warn = wb.fanout_warning.as_deref().expect("fanout warning text");
        assert_eq!(
            warn,
            "Row multiplication: 3 -> 5 rows (1.67x) \u{00b7} +2 extra rows"
        );
        assert!(!wb
            .action_buttons
            .iter()
            .any(|(l, _)| l == "Inspect duplicates" || l.starts_with("Deduplicate ")));

        // Join grid tabs omit DuplicateKeys and reconcile active_tab back to All
        state.active_tab = JoinGridTab::DuplicateKeys;
        let (_, tabs) = run_frame(&ctx, egui::vec2(1000.0, 120.0), |ui| {
            draw_join_grid_tabs(ui, &mut state, Mode::Light)
        });
        assert!(!tabs
            .tabs
            .iter()
            .any(|(t, _, _)| *t == JoinGridTab::DuplicateKeys));
        assert_eq!(state.active_tab, JoinGridTab::All);
    }

    #[test]
    fn summary_bar_labels_reflect_surviving_vs_dropped_rows_across_join_kinds() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);
        let left_cols = vec!["country".to_string()];
        let right_cols = vec!["code".to_string()];

        let cases = [
            (
                JoinKind::Left,
                "Matched:",
                "Unmatched:",
                "Included:",
                "Excluded:",
            ),
            (
                JoinKind::Inner,
                "Included:",
                "Excluded:",
                "Included:",
                "Excluded:",
            ),
            (
                JoinKind::Right,
                "Included:",
                "Excluded:",
                "Matched:",
                "Unmatched:",
            ),
            (
                JoinKind::Full,
                "Matched:",
                "Unmatched:",
                "Matched:",
                "Unmatched:",
            ),
            (
                JoinKind::Anti,
                "Included:",
                "Excluded:",
                "Matched:",
                "Excluded:",
            ),
        ];

        for (kind, l_inc, l_exc, r_inc, r_exc) in cases {
            let mut state = JoinWorkbenchState::new(
                "orders",
                "countries",
                kind,
                vec![JoinClause::new("country", "code")],
            );
            state.height = MAX_WORKBENCH_HEIGHT;
            let mut prof = unmatched_profile();
            prof.kind = kind;
            state.profile = Some(prof);

            let (_, drawn) = run_frame(&ctx, egui::vec2(1280.0, 500.0), |ui| {
                draw_workbench(
                    ui,
                    &mut state,
                    &JoinWorkbenchMode::GridDraft,
                    &left_cols,
                    &right_cols,
                    Mode::Light,
                )
            });

            let label_for = |slice: BarSlice| -> String {
                drawn
                    .summary_bars
                    .iter()
                    .find(|(s, _, _)| *s == slice)
                    .map(|(_, l, _)| l.clone())
                    .unwrap_or_else(|| panic!("missing bar {slice:?} for {kind:?}"))
            };

            assert!(
                label_for(BarSlice::LeftIncluded).starts_with(l_inc),
                "{kind:?} LeftIncluded got {}",
                label_for(BarSlice::LeftIncluded)
            );
            assert!(
                label_for(BarSlice::LeftExcluded).starts_with(l_exc),
                "{kind:?} LeftExcluded got {}",
                label_for(BarSlice::LeftExcluded)
            );
            assert!(
                label_for(BarSlice::RightIncluded).starts_with(r_inc),
                "{kind:?} RightIncluded got {}",
                label_for(BarSlice::RightIncluded)
            );
            assert!(
                label_for(BarSlice::RightExcluded).starts_with(r_exc),
                "{kind:?} RightExcluded got {}",
                label_for(BarSlice::RightExcluded)
            );
        }
    }

    #[test]
    fn edit_popover_exclude_deduplicates_unmatched_row_and_exclude_nulls_emits_action() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);

        let mut state = JoinWorkbenchState::new(
            "orders",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "code")],
        );
        state.height = MAX_WORKBENCH_HEIGHT;
        state.profile = Some(unmatched_profile());
        let left_cols = vec!["country".to_string()];
        let right_cols = vec!["code".to_string()];
        let mode = JoinWorkbenchMode::GridDraft;

        // Frame 1: locate Edit button for "U.S.A."
        let (_, drawn) = run_frame(&ctx, egui::vec2(1280.0, 500.0), |ui| {
            draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light)
        });
        let edit_rect = drawn
            .edit_buttons
            .iter()
            .find(|(s, v, _)| *s == CleanSide::Left && v == "U.S.A.")
            .expect("Edit button for U.S.A.")
            .2;

        // Frame 2: click Edit to open the popover, then let Popover settle its measured size.
        let _ = run_frame_with_events(
            &ctx,
            egui::vec2(1280.0, 500.0),
            click_events(edit_rect.center()),
            |ui| draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light),
        );
        assert!(state.mapping_popover.is_some(), "popover should open");
        let (_, drawn) = run_frame(&ctx, egui::vec2(1280.0, 500.0), |ui| {
            draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light)
        });
        let exclude_btn = drawn
            .popover_exclude_button
            .expect("popover Exclude rows button");

        // Frame 3: click "Exclude rows with this value" inside popover
        let (actions, _) = run_frame_with_events(
            &ctx,
            egui::vec2(1280.0, 500.0),
            click_events(exclude_btn.center()),
            |ui| draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light),
        );
        assert!(
            actions.contains(&JoinWorkbenchAction::ExcludeValue {
                side: CleanSide::Left,
                column: "country".into(),
                value: "U.S.A.".into(),
            }),
            "expected ExcludeValue action: {actions:?}"
        );
        assert!(state.mapping_popover.is_none(), "popover should close");

        // Frame 4: "U.S.A." must not be duplicated in unmatched rows before async profile refresh
        let (_, drawn_after) = run_frame(&ctx, egui::vec2(1280.0, 500.0), |ui| {
            draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light)
        });
        assert!(
            !drawn_after
                .left_unmatched_keys
                .contains(&"U.S.A.".to_string()),
            "excluded key must not render again as unmatched: {:?}",
            drawn_after.left_unmatched_keys
        );
        assert!(
            drawn_after
                .changes_bar_text
                .as_deref()
                .is_some_and(|t| t.contains("Exclude \"U.S.A.\"")),
            "expected Exclude entry in changes bar: {:?}",
            drawn_after.changes_bar_text
        );

        // Frame 5: click Exclude NULLs toggle on the left column
        let null_toggle = drawn_after
            .exclude_nulls_toggles
            .iter()
            .find(|(s, _)| *s == CleanSide::Left)
            .expect("Left Exclude NULLs toggle")
            .1;
        let (actions, _) = run_frame_with_events(
            &ctx,
            egui::vec2(1280.0, 500.0),
            click_events(null_toggle.center()),
            |ui| draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light),
        );
        assert!(
            actions.contains(&JoinWorkbenchAction::SetExcludeNulls {
                side: CleanSide::Left,
                exclude: true,
            }),
            "expected SetExcludeNulls action: {actions:?}"
        );
        assert!(state.cleaning.left_exclude_nulls);
    }

    #[test]
    fn narrow_viewport_stays_bounded_within_its_height_without_top_bar_overlap() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);

        let left_cols = vec!["country".to_string(), "region".to_string()];
        let right_cols = vec!["code".to_string(), "name".to_string()];

        // Narrow 720 pt viewport with ModelEdge buttons + active fixes
        let mut state = JoinWorkbenchState::new(
            "orders",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "code")],
        );
        state.height = DEFAULT_WORKBENCH_HEIGHT;
        state.profile = Some(unmatched_profile());
        state.cleaning.normalise.trim_spaces = true;

        let mode = JoinWorkbenchMode::ModelEdge {
            relationship: "orders_countries".into(),
            is_proposal: true,
            materialised_step: None,
            schema_warning: None,
        };
        let (_, drawn) = run_frame(&ctx, egui::vec2(720.0, 500.0), |ui| {
            draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light)
        });
        assert!(
            drawn.rect.height() <= state.expanded_height(f32::INFINITY) + 6.0,
            "narrow workbench height {} exceeded its height {}",
            drawn.rect.height(),
            state.expanded_height(f32::INFINITY)
        );

        // No two action buttons may overlap each other, and every recorded rect
        // must be positive and contained within the workbench rect.
        for (i, (la, ra)) in drawn.action_buttons.iter().enumerate() {
            assert!(ra.is_positive(), "non-positive button rect for {la}");
            for (lb, rb) in &drawn.action_buttons[i + 1..] {
                assert!(
                    !ra.intersects(*rb),
                    "top-bar action buttons overlapped: {la} ({ra:?}) vs {lb} ({rb:?})"
                );
            }
        }
        for (_, r) in &drawn.venn_kinds {
            assert!(r.is_positive() && drawn.rect.contains_rect(r.shrink(0.5)));
        }
        for (_, _, r) in &drawn.summary_bars {
            assert!(r.is_positive() && drawn.rect.contains_rect(r.shrink(0.5)));
        }

        // Narrow 720 pt viewport with GridCommitted + schema_warning bar stays bounded too
        let committed_mode = JoinWorkbenchMode::GridCommitted {
            step_name: "orders_countries".into(),
            dirty: true,
            schema_warning: Some("Affects downstream chart sales_by_region".into()),
        };
        let (_, drawn_warn) = run_frame(&ctx, egui::vec2(720.0, 500.0), |ui| {
            draw_workbench(
                ui,
                &mut state,
                &committed_mode,
                &left_cols,
                &right_cols,
                Mode::Light,
            )
        });
        assert!(
            drawn_warn.rect.height() <= state.expanded_height(f32::INFINITY) + 6.0,
            "narrow workbench with schema warning height {} exceeded its height {}",
            drawn_warn.rect.height(),
            state.expanded_height(f32::INFINITY)
        );
    }

    #[test]
    fn mapping_popover_dismisses_and_filters_reset_on_kind_or_collapse() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);

        let mut state = JoinWorkbenchState::new(
            "orders",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "code")],
        );
        state.height = MAX_WORKBENCH_HEIGHT;
        state.profile = Some(unmatched_profile());
        state.active_tab = JoinGridTab::DuplicateKeys;
        state.bar_filter = Some(BarSlice::LeftExcluded);
        state.key_filter = Some(KeyFilter {
            side: CleanSide::Left,
            value: Some("U.S.A.".into()),
            key_values: vec!["U.S.A.".into()],
            matched: false,
        });

        let left_cols = vec!["country".to_string()];
        let right_cols = vec!["code".to_string()];
        let mode = JoinWorkbenchMode::GridDraft;

        // Open Edit popover on U.S.A.
        let (_, drawn) = run_frame(&ctx, egui::vec2(1280.0, 500.0), |ui| {
            draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light)
        });
        let edit_rect = drawn
            .edit_buttons
            .iter()
            .find(|(s, v, _)| *s == CleanSide::Left && v == "U.S.A.")
            .expect("Edit button")
            .2;
        let (_, drawn) = run_frame_with_events(
            &ctx,
            egui::vec2(1280.0, 500.0),
            click_events(edit_rect.center()),
            |ui| draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light),
        );
        assert!(state.mapping_popover.is_some());

        // Switch kind to Semi: popover closes, active_tab/bar_filter/key_filter reset
        let semi_rect = drawn
            .venn_kinds
            .iter()
            .find(|(k, _)| *k == JoinKind::Semi)
            .expect("Semi Venn rect")
            .1;
        let _ = run_frame_with_events(
            &ctx,
            egui::vec2(1280.0, 500.0),
            click_events(semi_rect.center()),
            |ui| draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light),
        );
        assert_eq!(state.kind, JoinKind::Semi);
        assert_eq!(state.active_tab, JoinGridTab::All);
        assert!(state.bar_filter.is_none());
        assert!(state.key_filter.is_none());
        assert!(state.mapping_popover.is_none());

        // Re-open Edit popover and click Collapse -> popover must close
        let (_, drawn) = run_frame(&ctx, egui::vec2(1280.0, 500.0), |ui| {
            draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light)
        });
        let edit_rect = drawn
            .edit_buttons
            .iter()
            .find(|(s, v, _)| *s == CleanSide::Left && v == "U.S.A.")
            .expect("Edit button")
            .2;
        let (_, drawn) = run_frame_with_events(
            &ctx,
            egui::vec2(1280.0, 500.0),
            click_events(edit_rect.center()),
            |ui| draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light),
        );
        assert!(state.mapping_popover.is_some());
        let collapse_rect = drawn
            .action_buttons
            .iter()
            .find(|(l, _)| l == "Collapse")
            .expect("Collapse button")
            .1;
        let _ = run_frame_with_events(
            &ctx,
            egui::vec2(1280.0, 500.0),
            click_events(collapse_rect.center()),
            |ui| draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light),
        );
        assert!(!state.expanded);
        assert!(state.mapping_popover.is_none());
    }

    #[test]
    fn bottom_docked_model_edge_resize_grows_on_upward_drag() {
        let ctx = egui::Context::default();
        let mut state = JoinWorkbenchState::new(
            "orders",
            "countries",
            JoinKind::Left,
            vec![JoinClause {
                left_column: "country".into(),
                right_column: "code".into(),
            }],
        );
        state.height = DEFAULT_WORKBENCH_HEIGHT;
        let mode = JoinWorkbenchMode::ModelEdge {
            relationship: "orders_countries".into(),
            is_proposal: false,
            materialised_step: None,
            schema_warning: None,
        };
        let left_cols = vec!["country".to_string()];
        let right_cols = vec!["code".to_string()];
        let (_, drawn) = run_frame_with_events(&ctx, egui::vec2(1280.0, 500.0), Vec::new(), |ui| {
            draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light)
        });
        let top_handle = egui::pos2(drawn.rect.center().x, drawn.rect.top() + 2.0);
        let drag_events = vec![
            egui::Event::PointerMoved(top_handle),
            egui::Event::PointerButton {
                pos: top_handle,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        let _ = run_frame_with_events(&ctx, egui::vec2(1280.0, 500.0), drag_events, |ui| {
            draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light)
        });
        let dragged_up = egui::pos2(top_handle.x, top_handle.y - 40.0);
        let _ = run_frame_with_events(
            &ctx,
            egui::vec2(1280.0, 500.0),
            vec![egui::Event::PointerMoved(dragged_up)],
            |ui| draw_workbench(ui, &mut state, &mode, &left_cols, &right_cols, Mode::Light),
        );
        assert!(
            state.height > DEFAULT_WORKBENCH_HEIGHT,
            "dragging top divider upward on ModelEdge workbench must grow height: {}",
            state.height
        );
    }

    #[test]
    fn using_layout_grid_tabs_draw_readonly_banner_and_open_source_button() {
        let ctx = egui::Context::default();
        let mut state = JoinWorkbenchState::new(
            "orders",
            "codes",
            JoinKind::Left,
            vec![JoinClause::new("code", "code")],
        );
        state.active_tab = JoinGridTab::Matched;
        let (_, drawn) = run_frame_with_events(&ctx, egui::vec2(1280.0, 200.0), Vec::new(), |ui| {
            draw_join_grid_tabs(ui, &mut state, Mode::Light)
        });
        assert!(
            drawn.read_only_subgrid,
            "USING-layout Matched tab must mark read_only_subgrid"
        );
        assert!(
            drawn
                .readonly_banner_text
                .as_deref()
                .is_some_and(|t| t.contains("exact orders rows")),
            "expected USING-layout exact banner, got {:?}",
            drawn.readonly_banner_text
        );
        assert!(
            drawn
                .banner_buttons
                .iter()
                .any(|(label, _)| label == "Open orders in Grid"),
            "expected Open orders in Grid button, got {:?}",
            drawn.banner_buttons
        );
    }

    #[test]
    fn model_edge_mode_hides_advanced_sql_condition_toggle() {
        let ctx = egui::Context::default();
        let mut state = JoinWorkbenchState::new(
            "events",
            "sessions",
            JoinKind::Left,
            vec![JoinClause::new("user_id", "user_id")],
        );
        state.show_advanced_condition = true;
        let model_mode = JoinWorkbenchMode::ModelEdge {
            relationship: "events_sessions".into(),
            is_proposal: false,
            materialised_step: None,
            schema_warning: None,
        };
        let left_cols = vec!["user_id".to_string(), "ts".to_string()];
        let right_cols = vec!["user_id".to_string(), "start_ts".to_string()];
        let _ = run_frame_with_events(&ctx, egui::vec2(1280.0, 320.0), Vec::new(), |ui| {
            draw_workbench(
                ui,
                &mut state,
                &model_mode,
                &left_cols,
                &right_cols,
                Mode::Light,
            )
        });
        assert!(
            !state.show_advanced_condition,
            "ModelEdge mode must suppress the unsaved Advanced SQL condition input"
        );
    }
}
