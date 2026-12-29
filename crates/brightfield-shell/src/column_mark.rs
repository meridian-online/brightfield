//! Shared column mark: one classification, one colour pair, one FineType glyph,
//! and one painter wherever Brightfield names a column (grid, Column Explorer,
//! chart shelf, SQL surfaces, and filter line).
//!
//! Colours come from `meridian_design::semantic(dark).column_shading` (via
//! [`ColumnKind`] and `ColumnShading::kind`) or neutral `text.*` / `surfaces.*`
//! tokens for untyped, nested, and binary columns. This module carries no raw
//! colour literals.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use arrow::datatypes::DataType;
use brightfield_engine::semantic::{SchemaCatalogue, SemanticType};
use brightfield_engine::{lex_sql, ColumnProfile, SqlToken, SqlTokenKind};
use brightfield_workbench::chrome;
use meridian_design::colour::Rgba;
use meridian_design::semantic::ColumnKind;
use meridian_design::{radius, semantic, spacing};

use crate::column_header::ColumnBandFacts;
use crate::dashboard::coordinate_pair;
use crate::design::Mode;
use crate::one_step::ColumnFacts;
use crate::text_ink;
use crate::type_glyph::{self, Glyph};

/// Blend weight of a non-Words kind's bar colour over `surfaces.raised` when
/// painting categorical card bars that carry overlaid text labels, chosen so
/// both `text.primary` and `text.secondary` clear 4.5:1 WCAG AA contrast in
/// Light mode (`category_label_bar_fills_clear_aa_contrast_in_both_modes`).
const CATEGORY_LABEL_BAR_ALPHA_LIGHT: f32 = 0.14;

/// Dark-mode blend weight for [`category_label_bar_fill`].
const CATEGORY_LABEL_BAR_ALPHA_DARK: f32 = 0.18;

/// Blend weight for the non-leading remainder bar beside a dominant category's
/// bar when the column is not `ColumnKind::Words`.
const TOP_SHARE_REMAINDER_ALPHA_LIGHT: f32 = 0.28;

/// Dark-mode blend weight for [`top_share_remainder_fill`].
const TOP_SHARE_REMAINDER_ALPHA_DARK: f32 = 0.32;

/// Horizontal padding inside a [`MarkShape::Chip`] pill.
const CHIP_PAD_X: f32 = spacing::SPACE_2;

/// Vertical inset inside a [`MarkShape::Chip`] pill.
const CHIP_PAD_Y: f32 = 1.0;

/// Gap between glyph and name inside [`MarkShape::Inline`].
const INLINE_GLYPH_GAP: f32 = spacing::SPACE_3;

/// Gap between glyph and name inside [`MarkShape::Chip`].
const CHIP_GLYPH_GAP: f32 = spacing::SPACE_2;

// ---------------------------------------------------------------------------
// Single kind classification rule.
// ---------------------------------------------------------------------------

/// Classify a column into one of the four colour kinds (`Number`, `Words`,
/// `DateTime`, `Place`), or `None` for neutral (nested, binary, or unknown).
///
/// Precedence order:
/// 1. Usable FineType `label`:
///    - `datetime.*` -> `DateTime`
///    - `geography.address.*`, `geography.coordinate.*` (except `geohash`),
///      `geography.format.*`, `geography.index.*`, `geography.location.*`, and
///      `geography.transportation.{iata_code,icao_code,unlocode}` -> `Place`
///    - any other label falls through.
/// 2. `coordinate == true` (paired latitude/longitude) -> `Place`.
/// 3. DuckDB `storage` type -> `Number`, `DateTime`, `Words`, or `None`.
#[must_use]
pub fn kind_for(
    label: Option<&str>,
    storage: Option<&str>,
    coordinate: bool,
) -> Option<ColumnKind> {
    if let Some(label) = label {
        if let Some(kind) = kind_for_label(label) {
            return Some(kind);
        }
    }
    if coordinate {
        return Some(ColumnKind::Place);
    }
    kind_for_storage(storage)
}

/// Colour kind implied by a usable FineType label alone, or `None` when the
/// label implies no colour kind so coordinate status and storage decide.
#[must_use]
pub fn kind_for_label(label: &str) -> Option<ColumnKind> {
    if label.starts_with("datetime.") {
        return Some(ColumnKind::DateTime);
    }
    if let Some(rest) = label.strip_prefix("geography.") {
        if rest == "coordinate.geohash" {
            return None;
        }
        if rest.starts_with("address.")
            || rest.starts_with("coordinate.")
            || rest.starts_with("format.")
            || rest.starts_with("index.")
            || rest.starts_with("location.")
            || matches!(
                rest,
                "transportation.iata_code" | "transportation.icao_code" | "transportation.unlocode"
            )
        {
            return Some(ColumnKind::Place);
        }
    }
    None
}

/// Extract the usable FineType label from a [`SemanticType`], returning `None`
/// for `Unusable`, `Unlabelled`, `NotAsked`, and `Unanswered`.
#[must_use]
pub fn usable_label(semantic: &SemanticType) -> Option<&str> {
    match semantic {
        SemanticType::Labelled { label, .. } => Some(label.as_str()),
        _ => None,
    }
}

/// Classify a DuckDB-spelled storage type name (`BIGINT`, `DOUBLE`, `VARCHAR`,
/// `DATE`, `TIMESTAMP WITH TIME ZONE`, `DECIMAL(10,2)`, `UUID`, `ENUM`, ...).
/// Returns `None` when `storage` is `None`, empty, array/nested, binary, or
/// unknown.
#[must_use]
pub fn kind_for_storage(storage: Option<&str>) -> Option<ColumnKind> {
    let raw = storage?.trim();
    if raw.is_empty() || raw.ends_with(']') {
        return None;
    }
    let upper = raw.to_ascii_uppercase();
    let base = upper.split('(').next().unwrap_or(&upper).trim();
    match base {
        "TINYINT" | "SMALLINT" | "INTEGER" | "INT" | "INT1" | "INT2" | "INT4" | "INT8"
        | "INT16" | "INT32" | "INT64" | "INT128" | "BIGINT" | "HUGEINT" | "UTINYINT"
        | "USMALLINT" | "UINTEGER" | "UBIGINT" | "UHUGEINT" | "UINT8" | "UINT16" | "UINT32"
        | "UINT64" | "UINT128" | "SIGNED" | "SHORT" | "LONG" | "FLOAT" | "FLOAT4" | "FLOAT8"
        | "REAL" | "DOUBLE" | "DOUBLE PRECISION" | "DECIMAL" | "NUMERIC" | "DEC" => {
            Some(ColumnKind::Number)
        }
        "DATE"
        | "TIME"
        | "TIME WITH TIME ZONE"
        | "TIMETZ"
        | "TIMESTAMP"
        | "TIMESTAMP WITH TIME ZONE"
        | "TIMESTAMPTZ"
        | "TIMESTAMP_S"
        | "TIMESTAMP_MS"
        | "TIMESTAMP_NS"
        | "INTERVAL" => Some(ColumnKind::DateTime),
        "VARCHAR" | "TEXT" | "STRING" | "CHAR" | "BPCHAR" | "NVARCHAR" | "NCHAR" | "UUID"
        | "ENUM" | "BOOLEAN" | "BOOL" => Some(ColumnKind::Words),
        _ => None,
    }
}

/// Classify an Arrow [`DataType`] into the same storage-level colour kind.
#[must_use]
pub fn kind_for_data_type(dt: &DataType) -> Option<ColumnKind> {
    match dt {
        DataType::Int8
        | DataType::Int16
        | DataType::Int32
        | DataType::Int64
        | DataType::UInt8
        | DataType::UInt16
        | DataType::UInt32
        | DataType::UInt64
        | DataType::Float16
        | DataType::Float32
        | DataType::Float64
        | DataType::Decimal32(..)
        | DataType::Decimal64(..)
        | DataType::Decimal128(..)
        | DataType::Decimal256(..) => Some(ColumnKind::Number),
        DataType::Date32
        | DataType::Date64
        | DataType::Time32(_)
        | DataType::Time64(_)
        | DataType::Timestamp(_, _)
        | DataType::Interval(_)
        | DataType::Duration(_) => Some(ColumnKind::DateTime),
        DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View | DataType::Boolean => {
            Some(ColumnKind::Words)
        }
        DataType::Dictionary(_, value) => kind_for_data_type(value),
        _ => None,
    }
}

/// Classify a column from its [`ColumnFacts`].
#[must_use]
pub fn kind_for_facts(facts: &ColumnFacts) -> Option<ColumnKind> {
    kind_for(
        facts.label.as_deref(),
        Some(facts.storage.as_str()),
        facts.coordinate,
    )
}

/// Classify a column from its [`ColumnProfile`] and coordinate-pair flag.
#[must_use]
pub fn kind_for_profile(profile: &ColumnProfile, coordinate: bool) -> Option<ColumnKind> {
    kind_for(
        usable_label(&profile.semantic),
        Some(profile.type_name.as_str()),
        coordinate,
    )
}

/// Classify a column from its profile, preferring `facts` when available (since
/// filtered or typed-statement profiles carry no FineType labels of their own).
#[must_use]
pub fn kind_for_column(
    profile: &ColumnProfile,
    facts: Option<&ColumnFacts>,
    coordinate: bool,
) -> Option<ColumnKind> {
    let label = facts
        .and_then(|f| f.label.as_deref())
        .or_else(|| usable_label(&profile.semantic));
    let is_coord = coordinate || facts.is_some_and(|f| f.coordinate);
    kind_for(label, Some(profile.type_name.as_str()), is_coord)
}

// ---------------------------------------------------------------------------
// Resolved semantic colour tokens for Option<ColumnKind>.
// ---------------------------------------------------------------------------

/// One column's resolved design-system inks for a theme mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnInks {
    /// Column name and data cell foreground ink.
    pub text: Rgba,
    /// Glyph, distribution bars, and header top accent rule ink.
    pub bar: Rgba,
    /// Subtle vertical/header/chip wash (`None` for neutral columns).
    pub wash: Option<Rgba>,
}

impl ColumnInks {
    /// Resolve [`ColumnInks`] for `kind` in `mode` from
    /// `meridian_design::semantic`.
    #[must_use]
    pub const fn of(kind: Option<ColumnKind>, mode: Mode) -> Self {
        let sem = semantic(mode.is_dark());
        match kind {
            Some(kind) => {
                let k = sem.column_shading.kind(kind);
                Self {
                    text: k.text,
                    bar: k.bar,
                    wash: Some(k.wash),
                }
            }
            None => Self {
                text: sem.text.primary,
                bar: sem.text.secondary,
                wash: None,
            },
        }
    }

    /// Stroke and narrow-bar ink for 1 to 3 px histogram bars and step-histogram
    /// outlines. Mirrors `column_shading.numeric_bar_stroke` (a notch deeper
    /// than the fill in Light mode where needed so narrow bars clear 3:1 on both
    /// `surfaces.raised` and `rows.hover_background`).
    #[must_use]
    pub fn bar_stroke(kind: Option<ColumnKind>, mode: Mode) -> Rgba {
        let dark = mode.is_dark();
        let sem = semantic(dark);
        match kind {
            Some(ColumnKind::Number) => sem.column_shading.numeric_bar_stroke,
            Some(ColumnKind::DateTime) => sem.column_shading.temporal_accent,
            Some(ColumnKind::Words) => {
                if dark {
                    sem.column_shading.text_accent
                } else {
                    sem.column_shading
                        .text_accent
                        .flattened_over(0.75, sem.column_shading.text_ink)
                }
            }
            Some(ColumnKind::Place) => {
                if dark {
                    sem.column_shading.place_accent
                } else {
                    sem.column_shading
                        .place_accent
                        .flattened_over(0.75, sem.column_shading.place_ink)
                }
            }
            None => sem.text.secondary,
        }
    }
}

/// Pale fill for categorical frequency bars that carry overlaid text labels
/// (`text.primary` and `text.secondary` stay >= 4.5:1 over it in both modes).
#[must_use]
pub fn category_label_bar_fill(kind: Option<ColumnKind>, mode: Mode) -> Rgba {
    let dark = mode.is_dark();
    let sem = semantic(dark);
    match kind {
        Some(ColumnKind::Words) | None => sem.column_shading.categorical_bar_fill,
        Some(other) => {
            let alpha = if dark {
                CATEGORY_LABEL_BAR_ALPHA_DARK
            } else {
                CATEGORY_LABEL_BAR_ALPHA_LIGHT
            };
            sem.column_shading
                .kind(other)
                .bar
                .flattened_over(alpha, sem.surfaces.raised)
        }
    }
}

/// Quieter remainder bar beside a dominant top value's bar in a compact
/// stacked proportion visual (grid header or Column Explorer row).
#[must_use]
pub fn top_share_remainder_fill(kind: Option<ColumnKind>, mode: Mode) -> Rgba {
    let dark = mode.is_dark();
    let sem = semantic(dark);
    match kind {
        Some(ColumnKind::Words) | None => sem.column_shading.categorical_bar_fill,
        Some(other) => {
            let alpha = if dark {
                TOP_SHARE_REMAINDER_ALPHA_DARK
            } else {
                TOP_SHARE_REMAINDER_ALPHA_LIGHT
            };
            sem.column_shading
                .kind(other)
                .bar
                .flattened_over(alpha, sem.surfaces.raised)
        }
    }
}

// ---------------------------------------------------------------------------
// The shared ColumnMark component and painter.
// ---------------------------------------------------------------------------

/// Visual shape for [`ColumnMark::paint`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkShape {
    /// Glyph and name inline with no surrounding fill (grid header, Column
    /// Explorer rows and card headers, shelf column picker rows, SQL
    /// completion rows).
    Inline,
    /// Soft kind-washed pill (`radius::CHIP`) carrying the glyph and name
    /// (shelf band cells, SQL referenced-columns strip, resting filter line,
    /// Column Explorer filter bar).
    Chip,
}

/// Layout and style parameters for [`ColumnMark::paint`].
#[derive(Clone, Debug)]
pub struct MarkPaint {
    /// Font for the column label.
    pub font: egui::FontId,
    /// Square side length of the FineType glyph, in logical points.
    pub icon_size: f32,
    /// Visual shape (`Inline` or `Chip`).
    pub shape: MarkShape,
    /// Light or dark mode.
    pub mode: Mode,
    /// Optional text ink override (for dimmed/preview states while keeping
    /// the kind's glyph colour).
    pub text_override: Option<egui::Color32>,
}

impl MarkPaint {
    /// Standard paint parameters with the kind's own text colour.
    #[must_use]
    pub const fn new(font: egui::FontId, icon_size: f32, shape: MarkShape, mode: Mode) -> Self {
        Self {
            font,
            icon_size,
            shape,
            mode,
            text_override: None,
        }
    }
}

/// What [`ColumnMark::paint`] drew, in window coordinates, so every surface
/// records identical structured output for tests and hit-testing.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnMarkDrawn {
    /// The column's table name.
    pub column: String,
    /// The resolved colour kind (`None` for neutral).
    pub kind: Option<ColumnKind>,
    /// The Tabler icon name painted for the glyph.
    pub glyph: &'static str,
    /// The concrete colour painted for the glyph (`inks.bar`).
    pub glyph_colour: egui::Color32,
    /// The concrete colour painted for the label (`inks.text`, or override).
    pub text_colour: egui::Color32,
    /// The pill background fill painted for [`MarkShape::Chip`], if any.
    pub fill_colour: Option<egui::Color32>,
    /// Bounding rectangle of the whole painted mark.
    pub rect: egui::Rect,
    /// Bounding rectangle of the glyph, if room allowed painting it.
    pub glyph_rect: Option<egui::Rect>,
    /// Bounding rectangle of the painted label text.
    pub name_rect: egui::Rect,
}

/// Resolved identity and visual vocabulary of one column: its table name,
/// display label, colour kind, and FineType glyph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnMark {
    /// The column's table name as SQL spells it.
    pub column: String,
    /// The display text drawn beside the glyph (e.g. `revenue · £` or `column`).
    pub label: String,
    /// The resolved colour kind (`None` for neutral/nested/binary/unknown).
    pub kind: Option<ColumnKind>,
    /// The FineType / storage Tabler glyph.
    pub glyph: Glyph,
}

impl ColumnMark {
    /// Build a [`ColumnMark`] from [`ColumnFacts`], displaying `label`.
    #[must_use]
    pub fn from_facts_with_label(facts: &ColumnFacts, label: String) -> Self {
        Self {
            column: facts.column.clone(),
            label,
            kind: kind_for_facts(facts),
            glyph: type_glyph::glyph_for_resolved(
                facts.label.as_deref(),
                facts.icon.as_deref(),
                &facts.storage,
                facts.coordinate,
            ),
        }
    }

    /// Build a [`ColumnMark`] from [`ColumnFacts`], displaying the column's
    /// header name (name plus unit when formatted).
    #[must_use]
    pub fn from_facts(facts: &ColumnFacts) -> Self {
        Self::from_facts_with_label(facts, facts.header_name())
    }

    /// Build a [`ColumnMark`] from [`ColumnFacts`], displaying the bare table
    /// column name without any unit suffix (for shelf, SQL, and filter line).
    #[must_use]
    pub fn from_facts_bare(facts: &ColumnFacts) -> Self {
        Self::from_facts_with_label(facts, facts.column.clone())
    }

    /// Build a [`ColumnMark`] from a [`ColumnProfile`], optional
    /// [`ColumnFacts`], optional [`SchemaCatalogue`], and coordinate flag.
    #[must_use]
    pub fn from_profile(
        profile: &ColumnProfile,
        facts: Option<&ColumnFacts>,
        catalogue: Option<&SchemaCatalogue>,
        coordinate: bool,
        label: String,
    ) -> Self {
        let is_coord = coordinate || facts.is_some_and(|f| f.coordinate);
        let semantic_label = facts
            .and_then(|f| f.label.as_deref())
            .or_else(|| usable_label(&profile.semantic));
        let icon = facts
            .and_then(|f| f.icon.as_deref())
            .or_else(|| catalogue?.icon(semantic_label?));
        Self {
            column: profile.name.clone(),
            label,
            kind: kind_for(semantic_label, Some(profile.type_name.as_str()), is_coord),
            glyph: type_glyph::glyph_for_resolved(
                semantic_label,
                icon,
                &profile.type_name,
                is_coord,
            ),
        }
    }

    /// Build a storage-only fallback [`ColumnMark`] when neither profile nor
    /// facts are available (for example a synthetic schema or test fixture).
    #[must_use]
    pub fn from_storage(column: impl Into<String>, storage: &str) -> Self {
        let column = column.into();
        Self {
            label: column.clone(),
            column,
            kind: kind_for_storage(Some(storage)),
            glyph: type_glyph::glyph_for_resolved(None, None, storage, false),
        }
    }

    /// Return a copy with a different display label (keeping column, kind, and
    /// glyph unchanged).
    #[must_use]
    pub fn with_label(&self, label: impl Into<String>) -> Self {
        Self {
            column: self.column.clone(),
            label: label.into(),
            kind: self.kind,
            glyph: self.glyph,
        }
    }

    /// Resolved semantic inks for this column in `mode`.
    #[must_use]
    pub const fn inks(&self, mode: Mode) -> ColumnInks {
        ColumnInks::of(self.kind, mode)
    }

    /// Unclipped natural width of this mark painted with `font`, `icon_size`,
    /// and `shape`.
    #[must_use]
    pub fn natural_width(
        &self,
        painter: &egui::Painter,
        font: &egui::FontId,
        icon_size: f32,
        shape: MarkShape,
    ) -> f32 {
        let text_w = painter
            .layout_no_wrap(self.label.clone(), font.clone(), egui::Color32::PLACEHOLDER)
            .size()
            .x;
        let gap = match shape {
            MarkShape::Inline => INLINE_GLYPH_GAP,
            MarkShape::Chip => CHIP_GLYPH_GAP,
        };
        let pad = match shape {
            MarkShape::Inline => 0.0,
            MarkShape::Chip => 2.0 * CHIP_PAD_X,
        };
        pad + icon_size + gap + text_w
    }

    /// Minimum legible width for a [`MarkShape::Chip`] mark: horizontal
    /// padding, an un-squished icon of `icon_size`, the glyph-to-label gap,
    /// and an ellipsis in `font`.
    #[must_use]
    pub fn min_chip_width(painter: &egui::Painter, font: &egui::FontId, icon_size: f32) -> f32 {
        let ellipsis_w = painter
            .layout_no_wrap(
                "\u{2026}".to_owned(),
                font.clone(),
                egui::Color32::PLACEHOLDER,
            )
            .size()
            .x;
        2.0f32.mul_add(CHIP_PAD_X, icon_size + CHIP_GLYPH_GAP + ellipsis_w)
    }

    /// Paint this column mark inside `slot` (vertically centred, left-aligned,
    /// eliding the label if wider than `slot`) and return what was drawn.
    pub fn paint(
        &self,
        painter: &egui::Painter,
        slot: egui::Rect,
        params: &MarkPaint,
    ) -> ColumnMarkDrawn {
        let inks = self.inks(params.mode);
        let sem = semantic(params.mode.is_dark());
        let glyph_colour = chrome::colour(inks.bar);
        let text_colour = params
            .text_override
            .unwrap_or_else(|| chrome::colour(inks.text));
        let (pad_x, gap, fill_colour) = match params.shape {
            MarkShape::Inline => (0.0, INLINE_GLYPH_GAP, None),
            MarkShape::Chip => (
                CHIP_PAD_X,
                CHIP_GLYPH_GAP,
                Some(chrome::colour(inks.wash.unwrap_or(sem.surfaces.sunken))),
            ),
        };

        if slot.width() <= 0.0 || slot.height() <= 0.0 {
            let empty = egui::Rect::from_min_size(slot.left_top(), egui::Vec2::ZERO);
            return ColumnMarkDrawn {
                column: self.column.clone(),
                kind: self.kind,
                glyph: self.glyph.name(),
                glyph_colour,
                text_colour,
                fill_colour,
                rect: empty,
                glyph_rect: None,
                name_rect: empty,
            };
        }

        let avail_w = slot.width();
        let inner_w = (avail_w - 2.0 * pad_x).max(0.0);
        let icon_side = params.icon_size.min(inner_w).min(slot.height());
        let text_room = if icon_side > 0.0 {
            (inner_w - icon_side - gap).max(0.0)
        } else {
            inner_w
        };
        let fitted = (text_room > 0.0 && !self.label.is_empty()).then(|| {
            let galley = text_ink::fit(
                painter,
                &self.label,
                params.font.clone(),
                text_room,
                text_colour,
            );
            let size = galley.size();
            (galley, size)
        });
        // Skip painting a label whose minimum elided form still overflows
        // `text_room`, so neither `name_rect` nor any painted glyph leaves `slot`.
        let label_galley = fitted.filter(|(_, size)| size.x > 0.0 && size.x <= text_room + 0.5);
        let text_size = label_galley
            .as_ref()
            .map_or(egui::Vec2::ZERO, |(_, size)| *size);
        let content_w = match (icon_side > 0.0, label_galley.is_some()) {
            (true, true) => icon_side + gap + text_size.x,
            (true, false) => icon_side,
            (false, true) => text_size.x,
            (false, false) => 0.0,
        };
        let total_w = if content_w > 0.0 {
            (2.0f32.mul_add(pad_x, content_w)).min(avail_w)
        } else {
            0.0
        };
        let content_h = text_size.y.max(icon_side);
        let total_h = if content_h > 0.0 {
            match params.shape {
                MarkShape::Inline => content_h.min(slot.height()),
                MarkShape::Chip => (content_h + 2.0 * CHIP_PAD_Y).min(slot.height()),
            }
        } else {
            0.0
        };
        let rect = egui::Rect::from_min_size(
            egui::pos2(slot.left(), slot.center().y - total_h / 2.0),
            egui::vec2(total_w, total_h),
        );

        if let Some(fill) = fill_colour {
            if rect.is_positive() {
                painter.rect_filled(rect, radius::CHIP, fill);
            }
        }

        let mut x = rect.left() + pad_x;
        let glyph_rect = if icon_side > 0.0 {
            let g_rect = egui::Rect::from_min_size(
                egui::pos2(x, rect.center().y - icon_side / 2.0),
                egui::vec2(icon_side, icon_side),
            );
            self.glyph.paint(painter, g_rect, glyph_colour);
            x = g_rect.right() + gap;
            Some(g_rect)
        } else {
            None
        };
        let name_rect = if let Some((galley, size)) = label_galley {
            let name_pos = egui::pos2(x, rect.center().y - size.y / 2.0);
            painter.galley(name_pos, galley, text_colour);
            egui::Rect::from_min_size(name_pos, size)
        } else {
            egui::Rect::from_min_size(
                egui::pos2(x.min(rect.right()), rect.center().y),
                egui::Vec2::ZERO,
            )
        };

        ColumnMarkDrawn {
            column: self.column.clone(),
            kind: self.kind,
            glyph: self.glyph.name(),
            glyph_colour,
            text_colour,
            fill_colour,
            rect,
            glyph_rect,
            name_rect,
        }
    }
}

// ---------------------------------------------------------------------------
// Deterministic case-insensitive lookup index across surfaces.
// ---------------------------------------------------------------------------

/// Case-insensitive lookup map of [`ColumnMark`]s, keyed by ASCII-lowercased
/// column name (and optionally per-table for multi-table SQL surfaces) in
/// deterministic [`BTreeMap`]s.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColumnMarkIndex {
    entries: BTreeMap<String, ColumnMark>,
    by_table: BTreeMap<String, BTreeMap<String, ColumnMark>>,
}

impl ColumnMarkIndex {
    /// An empty index.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            by_table: BTreeMap::new(),
        }
    }

    /// Whether the index holds no columns.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.by_table.is_empty()
    }

    /// Insert a mark into the unqualified index (replacing any earlier entry
    /// with the same ASCII-lowercased column name).
    pub fn insert(&mut self, mark: ColumnMark) {
        self.entries.insert(mark.column.to_ascii_lowercase(), mark);
    }

    /// Insert a mark scoped to `table` (ASCII-case-insensitive) for qualified
    /// SQL references (`table.column`, `alias.column`) and scoped completions.
    pub fn insert_for_table(&mut self, table: &str, mark: ColumnMark) {
        self.by_table
            .entry(table.to_ascii_lowercase())
            .or_default()
            .insert(mark.column.to_ascii_lowercase(), mark);
    }

    /// Look up `column` inside a specific `table` (both ASCII-case-insensitive).
    #[must_use]
    pub fn get_qualified(&self, table: &str, column: &str) -> Option<&ColumnMark> {
        self.by_table
            .get(&table.to_ascii_lowercase())?
            .get(&column.to_ascii_lowercase())
    }

    /// Whether `table` (ASCII-case-insensitive) has a relation entry in this
    /// index.
    #[must_use]
    pub fn has_table(&self, table: &str) -> bool {
        self.by_table.contains_key(&table.to_ascii_lowercase())
    }

    /// Resolve the [`ColumnMark`] for a SQL completion row (`label`), preferring
    /// an explicit `qualifier_table` (e.g. `a.` or an alias resolved to `a`),
    /// then matching against `storage_detail` (the completion item's DuckDB
    /// storage type) so same-named columns across joined tables keep their own
    /// relation's mark.
    #[must_use]
    pub fn resolve_completion(
        &self,
        label: &str,
        qualifier_table: Option<&str>,
        storage_detail: Option<&str>,
    ) -> Option<ColumnMark> {
        let ident = unquote_sql_ident(label);
        if let Some(table) = qualifier_table {
            if let Some(mark) = self.get_qualified(table, &ident) {
                return Some(mark.clone());
            }
            if self.has_table(table) {
                return storage_detail.map(|ty| ColumnMark::from_storage(&ident, ty));
            }
        }
        let detail_kind = storage_detail.and_then(|ty| kind_for_storage(Some(ty)));
        if let Some(mark) = self.get(&ident) {
            let compatible = detail_kind.is_none()
                || mark.kind == detail_kind
                || matches!(
                    (mark.kind, detail_kind),
                    (
                        Some(ColumnKind::Place | ColumnKind::DateTime),
                        Some(ColumnKind::Words | ColumnKind::Number)
                    )
                );
            if compatible {
                return Some(mark.clone());
            }
        }
        if let Some(ty) = storage_detail {
            let mut matched: Option<&ColumnMark> = None;
            let mut ambiguous = false;
            for cols in self.by_table.values() {
                if let Some(mark) = cols.get(&ident.to_ascii_lowercase()) {
                    let same_storage =
                        mark.kind == detail_kind || kind_for_storage(Some(ty)) == mark.kind;
                    if same_storage {
                        match matched {
                            None => matched = Some(mark),
                            Some(prev)
                                if prev.kind == mark.kind
                                    && prev.glyph.name() == mark.glyph.name() => {}
                            Some(_) => ambiguous = true,
                        }
                    }
                }
            }
            if !ambiguous {
                if let Some(mark) = matched {
                    return Some(mark.clone());
                }
            }
            return Some(ColumnMark::from_storage(&ident, ty));
        }
        None
    }

    /// Build an index from a slice of [`ColumnFacts`] (using bare column names).
    #[must_use]
    pub fn from_facts(facts: &[ColumnFacts]) -> Self {
        let mut index = Self::new();
        for fact in facts {
            index.insert(ColumnMark::from_facts_bare(fact));
        }
        index
    }

    /// Build an index from [`ColumnBandFacts`] (using bare column names).
    #[must_use]
    pub fn from_band_facts(facts: &ColumnBandFacts) -> Self {
        let mut index = Self::new();
        for fact in facts.columns() {
            index.insert(ColumnMark::from_facts_bare(fact));
        }
        index
    }

    /// Build an index from profiles, optional [`ColumnBandFacts`], and optional
    /// [`SchemaCatalogue`]. Computes `coordinate_pair` over `profiles` so
    /// unlabelled latitude/longitude pairs resolve to `Place` even when
    /// `facts` is absent.
    #[must_use]
    pub fn from_profiles(
        profiles: &[ColumnProfile],
        facts: Option<&ColumnBandFacts>,
        catalogue: Option<&SchemaCatalogue>,
    ) -> Self {
        let pair = coordinate_pair(profiles);
        let mut index = Self::new();
        for (i, profile) in profiles.iter().enumerate() {
            let fact = facts.and_then(|f| f.get(&profile.name));
            let coord = pair.is_some_and(|(lon, lat, _)| lon == i || lat == i);
            index.insert(ColumnMark::from_profile(
                profile,
                fact,
                catalogue,
                coord,
                profile.name.clone(),
            ));
        }
        // Preserve any facts columns absent from `profiles`.
        if let Some(facts) = facts {
            for fact in facts.columns() {
                if index.get(&fact.column).is_none() {
                    index.insert(ColumnMark::from_facts_bare(fact));
                }
            }
        }
        index
    }

    /// Build an index from a derived/joined table's `profiles` (such as a
    /// choropleth's `<held>_countries` join), applying semantic metadata from
    /// `facts` to columns present in `profiles` whose storage kind matches,
    /// without injecting held-table columns absent from `profiles` or altering
    /// join-added columns.
    #[must_use]
    pub fn from_profiles_matching_facts(
        profiles: &[ColumnProfile],
        facts: &ColumnBandFacts,
        catalogue: Option<&SchemaCatalogue>,
    ) -> Self {
        let pair = coordinate_pair(profiles);
        let mut index = Self::new();
        for (i, profile) in profiles.iter().enumerate() {
            let profile_storage_kind = kind_for_storage(Some(&profile.type_name));
            let fact = facts
                .get(&profile.name)
                .filter(|f| kind_for_storage(Some(&f.storage)) == profile_storage_kind);
            let coord = pair.is_some_and(|(lon, lat, _)| lon == i || lat == i);
            index.insert(ColumnMark::from_profile(
                profile,
                fact,
                catalogue,
                coord,
                profile.name.clone(),
            ));
        }
        index
    }

    /// Look up `column` ASCII-case-insensitively.
    #[must_use]
    pub fn get(&self, column: &str) -> Option<&ColumnMark> {
        self.entries.get(&column.to_ascii_lowercase())
    }

    /// Unquote a SQL identifier token (`"col""name"` -> `col"name`, bare
    /// identifier unchanged) and look up its [`ColumnMark`].
    #[must_use]
    pub fn get_sql_ident(&self, raw_token: &str) -> Option<&ColumnMark> {
        let ident = unquote_sql_ident(raw_token);
        self.get(&ident)
    }

    /// Every token span in `sql` (given pre-lexed `tokens`) that resolves to a
    /// known column in this index, in source order.
    ///
    /// Ignores string literals, comments, identifiers introducing table names
    /// or aliases (while preserving expression `FROM` such as
    /// `EXTRACT(year FROM recorded_on)` and `a IS DISTINCT FROM b`), reserved
    /// clause/operator keywords (unless double-quoted), typed literals,
    /// `::` cast type names, and identifiers immediately followed by `(`
    /// (function calls). Qualified references (`a.id`, `alias.id`) resolve
    /// against their relation when per-table marks are present.
    #[must_use]
    pub fn sql_column_tokens<'a>(
        &'a self,
        sql: &str,
        tokens: &[SqlToken],
    ) -> Vec<(Range<usize>, &'a ColumnMark)> {
        if self.is_empty() || tokens.is_empty() {
            return Vec::new();
        }
        let non_comments: Vec<(&SqlToken, &str)> = tokens
            .iter()
            .filter_map(|t| match t.kind {
                SqlTokenKind::LineComment | SqlTokenKind::BlockComment => None,
                _ => sql.get(t.span.clone()).map(|text| (t, text)),
            })
            .collect();
        if non_comments.is_empty() {
            return Vec::new();
        }
        let scan = scan_sql_relations(&non_comments);
        let mut out = Vec::new();
        let mut prev_keyword: Option<String> = None;
        let mut prev_was_cast = false;
        let mut pending_qualifier: Option<String> = None;

        for (idx, (tok, raw)) in non_comments.iter().enumerate() {
            let next = non_comments.get(idx + 1).copied();
            if tok.kind == SqlTokenKind::Punct && *raw == "." {
                prev_keyword = None;
                prev_was_cast = false;
                continue;
            }
            match tok.kind {
                SqlTokenKind::Keyword => {
                    let was_cast = prev_was_cast;
                    prev_was_cast = false;
                    let qualifier = pending_qualifier.take();
                    let upper = raw.to_ascii_uppercase();
                    if upper == "FROM" && scan.expr_from_positions.contains(&idx) {
                        prev_keyword = None;
                        continue;
                    }
                    let is_qualifier =
                        next.is_some_and(|(t, text)| t.kind == SqlTokenKind::Punct && text == ".");
                    if is_qualifier
                        && !is_reserved_sql_keyword(&upper)
                        && !scan.relation_or_alias_positions.contains(&idx)
                    {
                        pending_qualifier = Some(raw.to_ascii_lowercase());
                        prev_keyword = None;
                        continue;
                    }
                    let skip_context = was_cast
                        || scan.relation_or_alias_positions.contains(&idx)
                        || (qualifier.is_none()
                            && prev_keyword
                                .as_deref()
                                .is_some_and(is_non_column_preceding_keyword));
                    let is_call = next.is_some_and(|(_, text)| text == "(");
                    let is_typed_literal = next.is_some_and(|(t, _)| {
                        matches!(t.kind, SqlTokenKind::String | SqlTokenKind::DollarString)
                    });
                    if !skip_context
                        && !is_call
                        && !is_typed_literal
                        && !is_reserved_sql_keyword(&upper)
                    {
                        if let Some(mark) =
                            self.resolve_sql_column(raw, qualifier.as_deref(), &scan)
                        {
                            out.push((tok.span.clone(), mark));
                            prev_keyword = None;
                            continue;
                        }
                    }
                    prev_keyword = Some(upper);
                }
                SqlTokenKind::Identifier | SqlTokenKind::QuotedIdentifier => {
                    let was_cast = prev_was_cast;
                    prev_was_cast = false;
                    let qualifier = pending_qualifier.take();
                    let is_qualifier =
                        next.is_some_and(|(t, text)| t.kind == SqlTokenKind::Punct && text == ".");
                    let skip_context = scan.relation_or_alias_positions.contains(&idx)
                        || (qualifier.is_none()
                            && prev_keyword
                                .as_deref()
                                .is_some_and(is_non_column_preceding_keyword))
                        || (tok.kind == SqlTokenKind::Identifier && was_cast);
                    prev_keyword = None;
                    if is_qualifier && !skip_context {
                        pending_qualifier = Some(unquote_sql_ident(raw).to_ascii_lowercase());
                        continue;
                    }
                    let is_call = tok.kind == SqlTokenKind::Identifier
                        && next.is_some_and(|(_, text)| text == "(");
                    let is_typed_literal = tok.kind == SqlTokenKind::Identifier
                        && next.is_some_and(|(t, _)| {
                            matches!(t.kind, SqlTokenKind::String | SqlTokenKind::DollarString)
                        });
                    if skip_context || is_call || is_typed_literal {
                        continue;
                    }
                    let ident = unquote_sql_ident(raw);
                    if let Some(mark) = self.resolve_sql_column(&ident, qualifier.as_deref(), &scan)
                    {
                        out.push((tok.span.clone(), mark));
                    }
                }
                SqlTokenKind::Operator => {
                    prev_keyword = None;
                    prev_was_cast = *raw == "::";
                    pending_qualifier = None;
                }
                _ => {
                    prev_keyword = None;
                    prev_was_cast = false;
                    pending_qualifier = None;
                }
            }
        }
        out
    }

    fn resolve_sql_column<'a>(
        &'a self,
        ident: &str,
        qualifier: Option<&str>,
        scan: &SqlRelationScan,
    ) -> Option<&'a ColumnMark> {
        if let Some(qual) = qualifier {
            let target = scan.aliases.get(qual).map_or(qual, String::as_str);
            if let Some(cols) = self.by_table.get(target) {
                return cols.get(&ident.to_ascii_lowercase());
            }
            if !self.by_table.is_empty() {
                // Unknown qualifier in a multi-table schema: only fall back to
                // `entries` if no known table is aliased here and `entries` has
                // an unambiguous entry.
                return self.get(ident);
            }
            return self.get(ident);
        }
        if !self.by_table.is_empty() && !scan.tables.is_empty() {
            let key = ident.to_ascii_lowercase();
            let mut matched: Option<&ColumnMark> = None;
            let mut any_known_table = false;
            for table in &scan.tables {
                let Some(cols) = self.by_table.get(table) else {
                    continue;
                };
                any_known_table = true;
                if let Some(mark) = cols.get(&key) {
                    match matched {
                        None => matched = Some(mark),
                        Some(prev)
                            if prev.kind == mark.kind && prev.glyph.name() == mark.glyph.name() => {
                        }
                        Some(_) => return None,
                    }
                }
            }
            if let Some(mark) = matched {
                return Some(mark);
            }
            if any_known_table {
                // Allow computed/preview-only entries not belonging to any
                // other relation, without leaking columns from tables outside
                // `scan.tables`.
                let belongs_to_other_table =
                    self.by_table.values().any(|cols| cols.contains_key(&key));
                return (!belongs_to_other_table).then(|| self.get(ident)).flatten();
            }
        }
        self.get(ident)
    }

    /// Distinct known columns referenced as column identifiers in `sql`, in
    /// order of first appearance, ignoring string literals, comments, and
    /// table/alias definitions.
    #[must_use]
    pub fn referenced_in_sql(&self, sql: &str) -> Vec<&ColumnMark> {
        if self.is_empty() || sql.trim().is_empty() {
            return Vec::new();
        }
        let tokens = lex_sql(sql);
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for (_, mark) in self.sql_column_tokens(sql, &tokens) {
            let kind_key: u8 = match mark.kind {
                None => 0,
                Some(ColumnKind::Number) => 1,
                Some(ColumnKind::Words) => 2,
                Some(ColumnKind::DateTime) => 3,
                Some(ColumnKind::Place) => 4,
            };
            if seen.insert((
                mark.column.to_ascii_lowercase(),
                kind_key,
                mark.glyph.name(),
            )) {
                out.push(mark);
            }
        }
        out
    }
}

/// Table references, aliases, and expression-`FROM` positions extracted from
/// non-comment SQL tokens.
#[derive(Debug, Default)]
pub(crate) struct SqlRelationScan {
    /// Lowercased table names introduced by `FROM` / `JOIN` (excluding CTEs).
    pub(crate) tables: Vec<String>,
    /// Lowercased alias -> lowercased target table name.
    pub(crate) aliases: BTreeMap<String, String>,
    /// Indices in the non-comment token slice where `FROM` is expression syntax
    /// (`EXTRACT(year FROM col)`, `TRIM(... FROM col)`, `a IS DISTINCT FROM b`).
    pub(crate) expr_from_positions: BTreeSet<usize>,
    /// Indices in the non-comment token slice that name a table or its alias.
    pub(crate) relation_or_alias_positions: BTreeSet<usize>,
}

/// Extract referenced table names (lowercased, excluding CTEs) from `sql`.
#[must_use]
pub(crate) fn sql_referenced_tables(sql: &str) -> Vec<String> {
    let tokens = lex_sql(sql);
    let non_comments: Vec<(&SqlToken, &str)> = tokens
        .iter()
        .filter_map(|t| match t.kind {
            SqlTokenKind::LineComment | SqlTokenKind::BlockComment => None,
            _ => sql.get(t.span.clone()).map(|text| (t, text)),
        })
        .collect();
    scan_sql_relations(&non_comments).tables
}

/// Keywords that can stand immediately before `(` without making that `(` a
/// function call (matching `protocol_panels::NOT_CALLS`).
fn is_not_call_before_paren(upper: &str) -> bool {
    matches!(
        upper,
        "ALL"
            | "AND"
            | "ANY"
            | "AS"
            | "BETWEEN"
            | "BY"
            | "CASE"
            | "DISTINCT"
            | "ELSE"
            | "EXCEPT"
            | "EXISTS"
            | "FILTER"
            | "FROM"
            | "GROUP"
            | "HAVING"
            | "ILIKE"
            | "IN"
            | "INTERSECT"
            | "INTO"
            | "IS"
            | "JOIN"
            | "LIKE"
            | "NOT"
            | "ON"
            | "OR"
            | "ORDER"
            | "OVER"
            | "PARTITION"
            | "QUALIFY"
            | "RETURNING"
            | "SELECT"
            | "SET"
            | "SIMILAR"
            | "SOME"
            | "TABLE"
            | "THEN"
            | "TO"
            | "UNION"
            | "USING"
            | "VALUES"
            | "WHEN"
            | "WHERE"
            | "WINDOW"
            | "WITH"
    )
}

fn is_relation_name_token(tok: &SqlToken, raw: &str) -> bool {
    match tok.kind {
        SqlTokenKind::Identifier | SqlTokenKind::QuotedIdentifier => true,
        SqlTokenKind::Keyword => !is_reserved_sql_keyword(&raw.to_ascii_uppercase()),
        _ => false,
    }
}

fn is_from_clause_terminator(upper: &str) -> bool {
    matches!(
        upper,
        "WHERE"
            | "GROUP"
            | "HAVING"
            | "ORDER"
            | "LIMIT"
            | "OFFSET"
            | "QUALIFY"
            | "WINDOW"
            | "UNION"
            | "INTERSECT"
            | "EXCEPT"
            | "SELECT"
            | "SET"
            | "VALUES"
            | "RETURNING"
            | "FETCH"
            | "ON"
            | "USING"
    )
}

fn scan_sql_relations(non_comments: &[(&SqlToken, &str)]) -> SqlRelationScan {
    let mut scan = SqlRelationScan::default();
    let mut paren_is_call: Vec<bool> = Vec::new();
    let mut from_depths: Vec<usize> = Vec::new();
    let mut defined_ctes: BTreeSet<String> = BTreeSet::new();

    for (idx, (tok, raw)) in non_comments.iter().enumerate() {
        let before = idx
            .checked_sub(1)
            .and_then(|b| non_comments.get(b).copied());
        let next = non_comments.get(idx + 1).copied();

        if tok.kind == SqlTokenKind::Punct {
            if *raw == "(" {
                let starts_query = next.is_some_and(|(nt, nr)| {
                    nt.kind == SqlTokenKind::Keyword
                        && matches!(
                            nr.to_ascii_uppercase().as_str(),
                            "SELECT" | "WITH" | "FROM" | "VALUES"
                        )
                });
                let prev_is_call_name = before.is_some_and(|(bt, br)| match bt.kind {
                    SqlTokenKind::Identifier | SqlTokenKind::QuotedIdentifier => true,
                    SqlTokenKind::Keyword => !is_not_call_before_paren(&br.to_ascii_uppercase()),
                    _ => false,
                });
                paren_is_call.push(!starts_query && prev_is_call_name);
                continue;
            }
            if *raw == ")" {
                let closing_depth = paren_is_call.len();
                if from_depths.last() == Some(&closing_depth) {
                    from_depths.pop();
                }
                paren_is_call.pop();
                continue;
            }
            if *raw == ";" {
                from_depths.clear();
                continue;
            }
            if *raw == "," && from_depths.last() == Some(&paren_is_call.len()) {
                record_relation_at(non_comments, idx + 1, &defined_ctes, &mut scan);
                continue;
            }
            continue;
        }

        if tok.kind != SqlTokenKind::Keyword {
            continue;
        }
        let upper = raw.to_ascii_uppercase();

        // `WITH name AS (` or `, name AS (` defines a CTE.
        if upper == "AS"
            && next.is_some_and(|(nt, nr)| nt.kind == SqlTokenKind::Punct && nr == "(")
            && idx >= 2
        {
            let (prev_tok, prev_raw) = non_comments[idx - 1];
            let (prev2_tok, prev2_raw) = non_comments[idx - 2];
            let starts_cte = (prev2_tok.kind == SqlTokenKind::Keyword
                && matches!(
                    prev2_raw.to_ascii_uppercase().as_str(),
                    "WITH" | "RECURSIVE"
                ))
                || (prev2_tok.kind == SqlTokenKind::Punct && prev2_raw == ",");
            if starts_cte && is_relation_name_token(prev_tok, prev_raw) {
                defined_ctes.insert(unquote_sql_ident(prev_raw).to_ascii_lowercase());
                scan.relation_or_alias_positions.insert(idx - 1);
            }
            continue;
        }

        if upper == "FROM" {
            let inside_call = paren_is_call.last() == Some(&true);
            let after_distinct = before.is_some_and(|(bt, br)| {
                bt.kind == SqlTokenKind::Keyword && br.eq_ignore_ascii_case("DISTINCT")
            });
            if inside_call || after_distinct {
                scan.expr_from_positions.insert(idx);
                continue;
            }
            let depth = paren_is_call.len();
            if from_depths.last() != Some(&depth) {
                from_depths.push(depth);
            }
            record_relation_at(non_comments, idx + 1, &defined_ctes, &mut scan);
            continue;
        }

        if upper == "JOIN" {
            record_relation_at(non_comments, idx + 1, &defined_ctes, &mut scan);
            continue;
        }

        if is_from_clause_terminator(&upper) && from_depths.last() == Some(&paren_is_call.len()) {
            from_depths.pop();
        }
    }

    scan.tables.retain(|t| !defined_ctes.contains(t));
    scan.aliases
        .retain(|_, target| !defined_ctes.contains(target));
    scan
}

fn record_relation_at(
    non_comments: &[(&SqlToken, &str)],
    start: usize,
    defined_ctes: &BTreeSet<String>,
    scan: &mut SqlRelationScan,
) {
    let Some((first_tok, first_raw)) = non_comments.get(start).copied() else {
        return;
    };
    if !is_relation_name_token(first_tok, first_raw) {
        return;
    }
    // Skip table-valued function calls like `FROM read_csv(...)`.
    if non_comments
        .get(start + 1)
        .is_some_and(|(nt, nr)| nt.kind == SqlTokenKind::Punct && *nr == "(")
    {
        return;
    }
    // Handle optional schema qualification `schema.table`.
    let mut table_idx = start;
    if non_comments
        .get(start + 1)
        .is_some_and(|(nt, nr)| nt.kind == SqlTokenKind::Punct && *nr == ".")
        && non_comments
            .get(start + 2)
            .is_some_and(|(nt, nr)| is_relation_name_token(nt, nr))
    {
        scan.relation_or_alias_positions.insert(start);
        table_idx = start + 2;
    }
    let (_, table_raw) = non_comments[table_idx];
    let table_lower = unquote_sql_ident(table_raw).to_ascii_lowercase();
    scan.relation_or_alias_positions.insert(table_idx);
    if !defined_ctes.contains(&table_lower) && !scan.tables.contains(&table_lower) {
        scan.tables.push(table_lower.clone());
    }

    // Optional `[AS] alias` immediately following the table name.
    let mut alias_idx = table_idx + 1;
    let explicit_as = non_comments
        .get(alias_idx)
        .is_some_and(|(nt, nr)| nt.kind == SqlTokenKind::Keyword && nr.eq_ignore_ascii_case("AS"));
    if explicit_as {
        alias_idx += 1;
    }
    if let Some((at, ar)) = non_comments.get(alias_idx).copied() {
        let valid_alias = is_relation_name_token(at, ar)
            && !non_comments
                .get(alias_idx + 1)
                .is_some_and(|(nt, nr)| nt.kind == SqlTokenKind::Punct && *nr == "(");
        if valid_alias {
            scan.relation_or_alias_positions.insert(alias_idx);
            let alias_lower = unquote_sql_ident(ar).to_ascii_lowercase();
            if !defined_ctes.contains(&table_lower) {
                scan.aliases.insert(alias_lower, table_lower);
            }
        }
    }
}

/// Reserved SQL clause/operator keywords excluded from bare unquoted column
/// matching (double-quoted names still match as `QuotedIdentifier`).
fn is_reserved_sql_keyword(upper: &str) -> bool {
    matches!(
        upper,
        "ALL"
            | "ALTER"
            | "ANALYZE"
            | "AND"
            | "ANTI"
            | "AS"
            | "ASC"
            | "ASOF"
            | "ATTACH"
            | "BETWEEN"
            | "BY"
            | "CASE"
            | "CAST"
            | "CREATE"
            | "CROSS"
            | "DELETE"
            | "DESC"
            | "DESCRIBE"
            | "DETACH"
            | "DISTINCT"
            | "DROP"
            | "ELSE"
            | "END"
            | "EXCEPT"
            | "EXCLUDE"
            | "EXISTS"
            | "FALSE"
            | "FETCH"
            | "FOR"
            | "FROM"
            | "FULL"
            | "GROUP"
            | "HAVING"
            | "ILIKE"
            | "IN"
            | "INNER"
            | "INSERT"
            | "INTERSECT"
            | "INTO"
            | "IS"
            | "JOIN"
            | "LATERAL"
            | "LEFT"
            | "LIKE"
            | "LIMIT"
            | "NATURAL"
            | "NOT"
            | "NULL"
            | "OFFSET"
            | "ON"
            | "OR"
            | "ORDER"
            | "OUTER"
            | "OVER"
            | "PARTITION"
            | "PIVOT"
            | "QUALIFY"
            | "RECURSIVE"
            | "RETURNING"
            | "RIGHT"
            | "SELECT"
            | "SEMI"
            | "SET"
            | "SIMILAR"
            | "SOME"
            | "TABLE"
            | "THEN"
            | "TO"
            | "TRUE"
            | "UNION"
            | "UNPIVOT"
            | "UPDATE"
            | "USING"
            | "VALUES"
            | "WHEN"
            | "WHERE"
            | "WINDOW"
            | "WITH"
    )
}

/// Whether a SQL keyword immediately preceding an identifier introduces a
/// table name or alias rather than a column reference.
#[must_use]
pub(crate) fn is_non_column_preceding_keyword(upper_keyword: &str) -> bool {
    matches!(upper_keyword, "FROM" | "JOIN" | "INTO" | "TABLE" | "AS")
}

/// Unquote a double-quoted SQL identifier token (handling doubled `""`), or
/// return a bare identifier as-is.
#[must_use]
pub(crate) fn unquote_sql_ident(raw: &str) -> String {
    if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
        raw[1..raw.len() - 1].replace("\"\"", "\"")
    } else {
        raw.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use brightfield_engine::semantic::ValueCheck;
    use brightfield_protocol::silver::FinetypeTransforms;
    use meridian_design::validate::contrast;
    use meridian_egui::icons;

    use super::*;

    fn labelled(label: &str) -> SemanticType {
        SemanticType::Labelled {
            label: label.to_owned(),
            confidence: 0.99,
            check: ValueCheck::NoConstraint,
        }
    }

    #[test]
    fn datetime_labels_resolve_to_datetime_regardless_of_storage() {
        assert_eq!(
            kind_for(Some("datetime.date.iso"), Some("VARCHAR"), false),
            Some(ColumnKind::DateTime)
        );
        assert_eq!(
            kind_for(Some("datetime.component.year"), Some("BIGINT"), false),
            Some(ColumnKind::DateTime)
        );
    }

    #[test]
    fn geography_place_rules_include_allowed_groups_and_exclude_geohash_and_non_places() {
        let places = [
            "geography.address.full_address",
            "geography.address.postal_code",
            "geography.coordinate.latitude",
            "geography.coordinate.longitude",
            "geography.coordinate.dms",
            "geography.coordinate.plus_code",
            "geography.format.geometry",
            "geography.format.wkt",
            "geography.index.h3",
            "geography.location.city",
            "geography.location.country",
            "geography.location.country_code",
            "geography.location.region",
            "geography.transportation.iata_code",
            "geography.transportation.icao_code",
            "geography.transportation.unlocode",
        ];
        for label in places {
            assert_eq!(
                kind_for(Some(label), Some("VARCHAR"), false),
                Some(ColumnKind::Place),
                "{label} must resolve to Place"
            );
        }

        // Excluded geography labels fall back to storage.
        let excluded = [
            "geography.coordinate.geohash",
            "geography.contact.calling_code",
            "geography.transportation.hs_code",
            "geography.transportation.iso6346",
        ];
        for label in excluded {
            assert_eq!(
                kind_for(Some(label), Some("VARCHAR"), false),
                Some(ColumnKind::Words),
                "{label} must fall through to storage (Words for VARCHAR)"
            );
            assert_eq!(
                kind_for(Some(label), Some("BIGINT"), false),
                Some(ColumnKind::Number),
                "{label} must fall through to storage (Number for BIGINT)"
            );
        }
    }

    #[test]
    fn vendored_geography_labels_are_exhaustively_accounted_for() {
        let transforms = FinetypeTransforms::vendored();
        let mut place_count = 0usize;
        let mut excluded_count = 0usize;
        for label in transforms.labels() {
            if !label.starts_with("geography.") {
                continue;
            }
            match kind_for_label(label) {
                Some(ColumnKind::Place) => place_count += 1,
                None => {
                    assert!(
                        matches!(
                            label,
                            "geography.coordinate.geohash"
                                | "geography.contact.calling_code"
                                | "geography.transportation.hs_code"
                                | "geography.transportation.iso6346"
                        ),
                        "unexpected non-place geography label: {label}"
                    );
                    excluded_count += 1;
                }
                other => panic!("unexpected kind {other:?} for {label}"),
            }
        }
        assert!(
            place_count >= 18,
            "expected place labels, got {place_count}"
        );
        assert_eq!(excluded_count, 4);
    }

    #[test]
    fn coordinate_pair_resolves_to_place_even_without_usable_label() {
        assert_eq!(
            kind_for(None, Some("DOUBLE"), true),
            Some(ColumnKind::Place)
        );
        assert_eq!(
            kind_for(
                Some("representation.numeric.decimal_number"),
                Some("DOUBLE"),
                true
            ),
            Some(ColumnKind::Place)
        );
    }

    #[test]
    fn unusable_label_falls_back_to_storage_unless_coordinate_pair() {
        let unusable = SemanticType::Unusable {
            label: "geography.location.city".to_owned(),
            confidence: 0.96,
            checked: 20,
            failed: 5,
            first_failure: Some("invalid".to_owned()),
        };
        assert_eq!(usable_label(&unusable), None);
        assert_eq!(
            kind_for(usable_label(&unusable), Some("VARCHAR"), false),
            Some(ColumnKind::Words)
        );
        assert_eq!(
            kind_for(usable_label(&unusable), Some("DOUBLE"), true),
            Some(ColumnKind::Place)
        );
    }

    #[test]
    fn storage_fallback_covers_numbers_words_dates_and_neutral_types() {
        for s in ["BIGINT", "INTEGER", "DOUBLE", "DECIMAL(18,4)", "FLOAT"] {
            assert_eq!(kind_for_storage(Some(s)), Some(ColumnKind::Number), "{s}");
        }
        for s in ["VARCHAR", "TEXT", "UUID", "ENUM", "BOOLEAN", "BOOL"] {
            assert_eq!(kind_for_storage(Some(s)), Some(ColumnKind::Words), "{s}");
        }
        for s in [
            "DATE",
            "TIME",
            "TIMESTAMP",
            "TIMESTAMP WITH TIME ZONE",
            "INTERVAL",
        ] {
            assert_eq!(kind_for_storage(Some(s)), Some(ColumnKind::DateTime), "{s}");
        }
        for s in [
            "BLOB",
            "BYTEA",
            "LIST",
            "STRUCT(a INT)",
            "VARCHAR[]",
            "INT[3]",
        ] {
            assert_eq!(kind_for_storage(Some(s)), None, "{s}");
        }
        assert_eq!(kind_for_storage(None), None);
    }

    fn stub_profile(name: &str, type_name: &str) -> ColumnProfile {
        ColumnProfile {
            name: name.to_owned(),
            type_name: type_name.to_owned(),
            non_null: 10,
            nulls: 0,
            distinct: 10,
            distinct_approximate: false,
            min: None,
            max: None,
            semantic: SemanticType::Unlabelled,
            moments: None,
            temporal: None,
            top: None,
            top_values: Vec::new(),
            example: None,
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        }
    }

    #[test]
    fn index_from_profiles_recognises_unlabelled_coordinate_pair() {
        let lat = stub_profile("latitude", "DOUBLE");
        let lon = stub_profile("longitude", "DOUBLE");
        let mag = stub_profile("mag", "DOUBLE");
        let mut city = stub_profile("city", "VARCHAR");
        city.semantic = labelled("geography.location.city");

        let index = ColumnMarkIndex::from_profiles(&[lat, lon, mag, city], None, None);
        let lat_mark = index.get("latitude").expect("latitude mark");
        let lon_mark = index.get("longitude").expect("longitude mark");
        let mag_mark = index.get("mag").expect("mag mark");
        let city_mark = index.get("city").expect("city mark");

        assert_eq!(lat_mark.kind, Some(ColumnKind::Place));
        assert_eq!(lat_mark.glyph, Glyph::Icon(icons::CURRENT_LOCATION));
        assert_eq!(lon_mark.kind, Some(ColumnKind::Place));
        assert_eq!(lon_mark.glyph, Glyph::Icon(icons::CURRENT_LOCATION));
        assert_eq!(mag_mark.kind, Some(ColumnKind::Number));
        assert_eq!(mag_mark.glyph, Glyph::Icon(icons::HASH));
        assert_eq!(city_mark.kind, Some(ColumnKind::Place));
        assert_eq!(city_mark.glyph, Glyph::Icon(icons::MAP_PIN));
    }

    #[test]
    fn referenced_in_sql_extracts_distinct_columns_and_skips_tables_and_literals() {
        let mut index = ColumnMarkIndex::new();
        index.insert(ColumnMark::from_storage("mag", "DOUBLE"));
        index.insert(ColumnMark::from_storage("place", "VARCHAR"));
        index.insert(ColumnMark::from_storage("time", "TIMESTAMP"));
        index.insert(ColumnMark::from_storage("earthquakes", "VARCHAR"));

        let sql = "SELECT time, \"place\", mag FROM earthquakes WHERE mag >= 6.0 AND place != 'time' ORDER BY time DESC";
        let refs: Vec<&str> = index
            .referenced_in_sql(sql)
            .into_iter()
            .map(|m| m.column.as_str())
            .collect();
        assert_eq!(refs, vec!["time", "place", "mag"]);
    }

    #[test]
    fn sql_column_tokens_skip_typed_literals_and_double_colon_casts() {
        let mut index = ColumnMarkIndex::new();
        index.insert(ColumnMark::from_storage("created_at", "TIMESTAMP"));
        index.insert(ColumnMark::from_storage("time", "TIME"));
        index.insert(ColumnMark::from_storage("date", "DATE"));
        index.insert(ColumnMark::from_storage("timestamp", "TIMESTAMP"));
        index.insert(ColumnMark::from_storage("timestamptz", "TIMESTAMPTZ"));

        let typed_lit = r#""created_at" >= TIME '08:00:00' AND "created_at" <= TIMESTAMP '2024-01-01 00:00:00' AND "created_at" != TIMESTAMPTZ '2024-01-01 00:00:00+00' AND "created_at" > DATE '2024-01-01'"#;
        let lit_refs: Vec<&str> = index
            .referenced_in_sql(typed_lit)
            .into_iter()
            .map(|m| m.column.as_str())
            .collect();
        assert_eq!(lit_refs, vec!["created_at"]);

        let cast_sql = "SELECT created_at::time, created_at::date, created_at::timestamptz FROM events WHERE time >= TIME '08:00:00'";
        let tokens = lex_sql(cast_sql);
        let spans: Vec<&str> = index
            .sql_column_tokens(cast_sql, &tokens)
            .into_iter()
            .map(|(span, _)| &cast_sql[span])
            .collect();
        assert_eq!(
            spans,
            vec!["created_at", "created_at", "created_at", "time"]
        );
    }

    #[test]
    fn paint_stays_within_normal_narrow_and_zero_sized_slots() {
        let ctx = egui::Context::default();
        let mark = ColumnMark::from_storage("median_house_value", "DOUBLE");
        for shape in [MarkShape::Inline, MarkShape::Chip] {
            let params = MarkPaint::new(egui::FontId::proportional(12.0), 12.0, shape, Mode::Light);
            for (w, h) in [
                (200.0, 20.0),
                (48.0, 20.0),
                (18.0, 20.0),
                (4.0, 20.0),
                (0.0, 20.0),
                (40.0, 0.0),
            ] {
                let slot = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(w, h));
                let mut drawn = None;
                let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                    drawn = Some(mark.paint(ui.painter(), slot, &params));
                });
                let drawn = drawn.expect("painted");
                assert!(
                    drawn.rect.right() <= slot.right() + 0.5,
                    "{shape:?} ({w}x{h}): rect {:?} overflows slot {:?}",
                    drawn.rect,
                    slot
                );
                assert!(
                    drawn.name_rect.right() <= slot.right() + 0.5,
                    "{shape:?} ({w}x{h}): name_rect {:?} overflows slot {:?}",
                    drawn.name_rect,
                    slot
                );
                if w <= 0.0 || h <= 0.0 {
                    assert!(drawn.glyph_rect.is_none());
                    assert_eq!(drawn.name_rect.width(), 0.0);
                }
            }
        }
    }

    #[test]
    fn category_label_bar_fills_clear_aa_contrast_in_both_modes() {
        for mode in [Mode::Light, Mode::Dark] {
            let sem = semantic(mode.is_dark());
            for kind in [
                None,
                Some(ColumnKind::Number),
                Some(ColumnKind::Words),
                Some(ColumnKind::DateTime),
                Some(ColumnKind::Place),
            ] {
                let bg = category_label_bar_fill(kind, mode);
                let primary_cr = contrast(sem.text.primary, bg);
                let secondary_cr = contrast(sem.text.secondary, bg);
                assert!(
                    primary_cr >= 4.5,
                    "{mode:?} {kind:?}: primary text contrast {primary_cr:.2} < 4.5"
                );
                assert!(
                    secondary_cr >= 4.5,
                    "{mode:?} {kind:?}: secondary text contrast {secondary_cr:.2} < 4.5"
                );
            }
        }
    }

    #[test]
    fn sql_column_tokens_keeps_expression_from_and_skips_table_from() {
        let mut index = ColumnMarkIndex::new();
        index.insert(ColumnMark::from_storage("recorded_on", "DATE"));
        index.insert(ColumnMark::from_storage("a", "BIGINT"));
        index.insert(ColumnMark::from_storage("b", "VARCHAR"));
        index.insert(ColumnMark::from_storage("events", "VARCHAR"));
        index.insert(ColumnMark::from_storage("note", "VARCHAR"));

        let sql = "SELECT EXTRACT(year FROM recorded_on), TRIM(BOTH ' ' FROM note) \
                   FROM (SELECT recorded_on FROM events) sub \
                   WHERE a IS DISTINCT FROM b AND a IS NOT DISTINCT FROM recorded_on";
        let tokens = lex_sql(sql);
        let hits: Vec<(&str, Option<ColumnKind>)> = index
            .sql_column_tokens(sql, &tokens)
            .into_iter()
            .map(|(span, mark)| (&sql[span], mark.kind))
            .collect();
        assert_eq!(
            hits,
            vec![
                ("recorded_on", Some(ColumnKind::DateTime)),
                ("note", Some(ColumnKind::Words)),
                ("recorded_on", Some(ColumnKind::DateTime)),
                ("a", Some(ColumnKind::Number)),
                ("b", Some(ColumnKind::Words)),
                ("a", Some(ColumnKind::Number)),
                ("recorded_on", Some(ColumnKind::DateTime)),
            ],
            "expression FROM (EXTRACT, TRIM, DISTINCT FROM) keeps columns while subquery/table FROM excludes events"
        );
    }

    #[test]
    fn sql_column_tokens_resolves_qualified_and_aliased_columns_per_table() {
        let mut index = ColumnMarkIndex::new();
        index.insert_for_table("a", ColumnMark::from_storage("id", "BIGINT"));
        index.insert_for_table("b", ColumnMark::from_storage("id", "VARCHAR"));

        let sql = "SELECT a.id AS left_id, b.id AS right_id FROM a JOIN b ON a.id = b.id";
        let tokens = lex_sql(sql);
        let hits: Vec<(&str, Option<ColumnKind>, &'static str)> = index
            .sql_column_tokens(sql, &tokens)
            .into_iter()
            .map(|(span, mark)| (&sql[span], mark.kind, mark.glyph.name()))
            .collect();
        assert_eq!(
            hits,
            vec![
                ("id", Some(ColumnKind::Number), "hash"),
                ("id", Some(ColumnKind::Words), "letter-case"),
                ("id", Some(ColumnKind::Number), "hash"),
                ("id", Some(ColumnKind::Words), "letter-case"),
            ]
        );

        let aliased =
            "SELECT l.id AS left_id, r.id AS right_id FROM a AS l JOIN b r ON l.id = r.id";
        let aliased_tokens = lex_sql(aliased);
        let aliased_hits: Vec<Option<ColumnKind>> = index
            .sql_column_tokens(aliased, &aliased_tokens)
            .into_iter()
            .map(|(_, mark)| mark.kind)
            .collect();
        assert_eq!(
            aliased_hits,
            vec![
                Some(ColumnKind::Number),
                Some(ColumnKind::Words),
                Some(ColumnKind::Number),
                Some(ColumnKind::Words),
            ]
        );
    }
}
