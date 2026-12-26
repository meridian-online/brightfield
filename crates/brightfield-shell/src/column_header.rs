//! The grid pane's **column header band**: what a table's header row draws
//! when the pane knows what its columns are made of.
//!
//! The plain header — the column's name in muted ink, one dense row tall — is
//! [`crate::data_grid`]'s and stays. This module is the band that replaces it
//! where the pane has the column's profile to draw: per column the finetype
//! glyph and the name over a tint of the storage type, a validity band with
//! its count, the type, a picture of the distribution, the range, and the
//! distinct count — the type named by its catalogue title at the compact
//! density, and by the finetype leaf and the storage type, with the fuller run
//! of statistics, at the taller of the two.
//!
//! # Two densities, one style function
//!
//! [`column_header_frame`] is the whole of the band's ink and geometry,
//! resolved from the token set for a [`GridDensity`] and a [`Mode`]. Every
//! colour the band paints comes off it, which
//! `the_shell_spells_no_colour_or_box_model_as_a_raw_literal` is what holds;
//! every row it stacks is summed into the band's extent, which
//! `the_band_extents_are_the_sums_of_the_rows_each_density_stacks` is what
//! holds. So "is this band on the token set?" is answered by reading one
//! function.
//!
//! Which density a pane draws at follows how much room the grid has beside the
//! other surfaces rather than what is in it: [`GridDensity::Compact`] under the
//! hero in the canvas's pane group and on the Grid canvas while the right rail
//! is open, and [`GridDensity::Full`] where the grid IS the canvas's view of
//! the node with the right rail collapsed.
//!
//! # The extents are summed, never stated
//!
//! [`ColumnHeaderFrame::extent`] adds the rows the density stacks, so a row
//! that changes height moves the band with it instead of leaving the widget a
//! height its rows do not fill — which
//! `the_rows_stack_to_the_extent_the_frame_claims` measures off the drawing
//! rather than off the sum. The frames the contract was drawn from carry the two
//! totals as constants at 1440 by 900: **57 and 127**. This file reproduces
//! the full density's by addition and no longer reproduces the compact one —
//! it stacks to 83, because the compact band gained its own distinct-count row
//! and its own type row after those frames were drawn. See
//! [`GridDensity::Compact`].

use meridian_design::colour::Rgba;
use meridian_design::{control, semantic, spacing, typography, viz};

use brightfield_engine::{Bars, ColumnMoments};
use brightfield_workbench::chrome;

use crate::column_explorer::is_known_sentinel;
use crate::column_mark::{
    top_share_remainder_fill, ColumnInks, ColumnMark, ColumnMarkDrawn, MarkPaint, MarkShape,
};
use crate::design::Mode;
use crate::grid_shading::{resolve_column_wash, resolve_header_bar, ColumnRoleWash};
use crate::one_step::ColumnFacts;
use crate::text_ink;
use meridian_design::semantic::ColumnKind;

// ---------------------------------------------------------------------------
// The two densities.
// ---------------------------------------------------------------------------

/// How much of a column's profile the header band has room to state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridDensity {
    /// Beneath the hero, in a pane that is a quarter of the canvas: the glyph
    /// and the name, the validity band, the type's catalogue title on a row of
    /// its own, a rug, the range, and — its own row, below the range — the
    /// distinct count. Not a bar distribution: the rug
    /// stays the glance-level hint that a distribution exists, and what this
    /// density gains beyond it is the summaries a number can carry at this
    /// width, the distinct count first.
    Compact,
    /// The grid as the canvas's whole view of the node: the above, plus the
    /// finetype leaf and the storage type, a bar distribution in place of the
    /// rug, and the statistics.
    Full,
}

impl GridDensity {
    /// Whether this density states the leaf, the storage type and the
    /// statistics.
    #[must_use]
    pub const fn is_full(self) -> bool {
        matches!(self, Self::Full)
    }
}

// ---------------------------------------------------------------------------
// The rows the band stacks.
// ---------------------------------------------------------------------------

/// The band's own vertical inset, above the first row and below the last.
///
/// Public because [`ColumnBandDrawn::stacked`] is measured from the top of the
/// content box while [`ColumnHeaderFrame::extent`] states the whole cell, and
/// a test comparing the two has to subtract this. Naming it is what keeps that
/// test from carrying the number as a literal.
pub const INSET_Y: f32 = spacing::SPACE_2;

/// The band's horizontal inset either side of a cell's content.
const INSET_X: f32 = spacing::SPACE_4;

/// The row carrying the glyph and the column's name.
/// The clear space kept between the two ends of a row that carries a label at
/// each end: the statistics rows and the leaf-and-storage row. The range row
/// keeps the wider [`RANGE_ROW_GAP`].
///
/// **The smallest step of the scale, and deliberately not a comfortable one.**
/// This gap is what the leading label is elided to make room for, so every
/// point of it is paid for in characters somebody wanted to read. Measured at
/// one step wider, [`spacing::SPACE_3`] — which is what the rail keeps between
/// a name and a type — the housing table's `median 26.00 sd 15.34` became
/// `median 26… sd 15.34` and the point map's `-122.45` became `-122.…`, in
/// cells that were tight and not colliding. A range row exists to state two
/// bounds, and eliding one of them to two characters defeats the row to buy a
/// preference.
///
/// The floor is not taste. It is [`text_ink::MIN_OVERLAP`], asserted below:
/// under that, two labels this file placed could be reported as a collision by
/// the check in the module that placed them, because epaint rounds each glyph
/// quad out to the pixel grid and a mesh box stands wider than the line box
/// these rects are measured from.
const RANGE_GAP: f32 = spacing::SPACE_1;

// A gap under `MIN_OVERLAP` would let `row_ends` draw a pair that
// `text_ink::collisions` reports — the drawing and the check disagreeing about
// one frame. Asserted here rather than in a test because it is decidable
// without running anything.
const _: () = assert!(RANGE_GAP >= text_ink::MIN_OVERLAP);

/// The clear space kept between a column's minimum and its maximum.
///
/// Wider than [`RANGE_GAP`] because the two ends of this row are the same kind
/// of thing in the same face. Two points apart, a longitude's `-124.35` and
/// `-114.31` read as one string, `-124.35-114.31`, and a pair of dates or
/// thousands-separated numbers ran together the same way. Eight points is a
/// little over one character of the detail face, so a space always shows
/// between them. The column claims the width to keep both bounds whole at this
/// gap ([`band_content_width`]), so the wider gap costs no characters up to
/// [`RANGE_CLAIM_MAX`].
const RANGE_ROW_GAP: f32 = spacing::SPACE_4;

const _: () = assert!(RANGE_ROW_GAP >= text_ink::MIN_OVERLAP);

/// The most content width a column claims for its range row, in logical
/// points. Two fifteen-character bounds at the detail face fit inside it; a
/// wider pair, such as a nineteen-digit identifier's, keeps its upper bound
/// whole and elides the lower one, still [`RANGE_ROW_GAP`] apart, rather than
/// widening the column past what the rest of its header needs.
const RANGE_CLAIM_MAX: f32 = 192.0;

const NAME_ROW: f32 = 16.0;

/// The row carrying the validity band and its count.
const VALIDITY_ROW: f32 = 12.0;

/// How tall the validity band itself is inside its row — a rule of colour
/// rather than a bar chart, so it reads as one line at any cell width.
const VALIDITY_BAND: f32 = 3.0;

/// The row carrying the type: the finetype leaf and the storage type at the
/// full density, the leaf's catalogue title at the compact one.
///
/// The compact density gives the title a row of its own rather than the room
/// left beside the name: a dashboard's grid pane draws its columns near their
/// floor, where a title that had to fit beside the name gave way in nearly
/// every column and left the icon naming the type alone. A taller band is the
/// price of naming the type in every column.
const TYPES_ROW: f32 = 13.0;

/// The row the rug is drawn in, at the compact density.
const RUG_ROW: f32 = 12.0;

/// How tall the rug is inside that row.
const RUG_HEIGHT: f32 = 8.0;

/// The row the bar distribution is drawn in, at the full density. It fills its
/// row, with the rule under it drawn on the row's own bottom edge.
const DISTRIBUTION_ROW: f32 = 28.0;

/// The row carrying the minimum and the maximum, at each density.
///
/// The full density's is the frame's own 11. The compact density's is 9: the
/// frame paints the compact range with no increment at all, so the rows the
/// original contract ratified sum to 48 against its constant of 57, and the
/// nine points that constant implies are this row. See the pull request for
/// the fork. That 57 was the compact total before this file's distinct row
/// existed; [`DISTINCT_ROW`] is what moved it to 70, and the compact
/// density's own [`TYPES_ROW`] to 83.
const RANGE_ROW_FULL: f32 = 11.0;
const RANGE_ROW_COMPACT: f32 = 9.0;

/// One caption row — *mean* and *nulls*, *median* and *sd*, *n distinct* — at
/// the full density.
const CAPTION_ROW: f32 = 13.0;

/// The row carrying the distinct count, at the compact density's own row
/// below the range. Sized the same as [`CAPTION_ROW`] because it is the same
/// face at the same padding, drawn solo rather than paired the way the full
/// density's rows are — the width a compact column has at its floor is not
/// wide enough to set two captions side by side without them colliding.
const DISTINCT_ROW: f32 = 13.0;

/// How many of them the full density stacks.
const CAPTION_ROWS: usize = 3;

/// The narrowest a column may be drawn at each density, in logical points. A
/// column is its natural width or this, whichever is wider.
const FLOOR_COMPACT: f32 = 96.0;
const FLOOR_FULL: f32 = 128.0;

/// The alpha the valid segment of the validity band takes over the header
/// fill, out of 255 — the mark colour at 60%.
const VALID_ALPHA: u8 = 0x99;

/// The floor a rug column's alpha is clamped up to, so a bucket holding one
/// row still shows.
const RUG_ALPHA_FLOOR: f32 = 0.12;

// ---------------------------------------------------------------------------
// The style function.
// ---------------------------------------------------------------------------

/// The height of the top accent or active role bar painted along the top edge
/// of each header band cell (3 pt, matching the design guideline). Fits inside
/// [`INSET_Y`] (4 pt) so it does not change the band's summed extent.
const HEADER_BAR_HEIGHT: f32 = 3.0;

/// Minimum share (1 in 20 = 5%) for a categorical column's leading value to
/// render as a top-value proportion bar rather than a cardinality bar,
/// matching the Column Explorer rail.
const TOP_SHARE_FROM: u64 = 20;

/// Every ink and every extent the band draws with, for one density in one
/// mode.
///
/// Built once per table draw and handed to every cell, so two columns of one
/// band cannot resolve a token differently.
#[derive(Clone, Debug)]
pub struct ColumnHeaderFrame {
    /// Which density this frame is for.
    pub density: GridDensity,
    /// Light or dark mode this frame was resolved for.
    pub mode: Mode,
    /// The band's own fill, under the storage tint.
    pub fill: egui::Color32,
    /// The hairline between one cell and the next.
    pub separator: egui::Color32,
    /// The rule under the whole band.
    pub rule: egui::Color32,
    /// The column's name.
    pub name: egui::Color32,
    /// The finetype glyph before it.
    pub glyph: egui::Color32,
    /// The finetype leaf, at the full density.
    pub leaf: egui::Color32,
    /// The storage type beside it.
    pub storage: egui::Color32,
    /// The minimum and the maximum.
    pub range: egui::Color32,
    /// The statistics rows.
    pub caption: egui::Color32,
    /// The count at the trailing end of the validity band.
    pub count: egui::Color32,
    /// The valid share of the validity band.
    pub valid: egui::Color32,
    /// The invalid share. Declared here and drawn at whatever width a
    /// per-column invalid count gives it, which on a file whose type source
    /// reports none is zero.
    pub invalid: egui::Color32,
    /// The missing share.
    pub missing: egui::Color32,
    /// A distribution bar.
    pub bar: egui::Color32,
    /// One tint per storage type, over [`ColumnHeaderFrame::fill`].
    pub tints: [egui::Color32; 8],
    /// The mark colour as a token, which the rug takes at a per-column alpha —
    /// see [`ColumnHeaderFrame::rug_ink`]. Held as the token rather than as an
    /// `egui::Color32` because alpha is made on the token and converted once.
    mark: Rgba,
    /// Whether the grid under the band shows stored values
    /// ([`crate::data_grid::showing_stored`]), so each name is drawn without
    /// the unit that names how the formatted values read. False as made; the
    /// grid sets it for the table it draws.
    pub stored: bool,
}

/// The band's style at `density` in `mode`, on the token set.
///
/// The one place this module resolves a colour. A caller that wants the rug's
/// per-bucket ink asks [`ColumnHeaderFrame::rug_ink`] rather than reaching for
/// the mark token itself.
#[must_use]
pub fn column_header_frame(density: GridDensity, mode: Mode) -> ColumnHeaderFrame {
    let dark = mode.is_dark();
    let sem = semantic(dark);
    let mark = if dark {
        viz::MARK_DEFAULT_DARK
    } else {
        viz::MARK_DEFAULT_LIGHT
    };
    let palette = if dark {
        viz::CATEGORICAL_DARK
    } else {
        viz::CATEGORICAL_LIGHT
    };
    // The strength of a storage tint is the design system's: which hue marks
    // which storage type is this header's, how strong the hue is is not.
    let mut tints = [egui::Color32::TRANSPARENT; 8];
    for (slot, token) in tints.iter_mut().zip(palette.iter()) {
        *slot = chrome::colour(viz::chrome_tint(*token, dark));
    }
    ColumnHeaderFrame {
        density,
        mode,
        fill: chrome::colour(sem.rows.header_background),
        separator: chrome::colour(sem.rows.row_border),
        rule: chrome::colour(sem.borders.default_),
        name: chrome::colour(sem.text.primary),
        glyph: chrome::colour(sem.text.muted),
        leaf: chrome::colour(sem.text.secondary),
        storage: chrome::colour(sem.text.muted),
        range: chrome::colour(sem.text.muted),
        caption: chrome::colour(sem.text.secondary),
        count: chrome::colour(sem.text.muted),
        valid: chrome::colour(mark.with_alpha_u8(VALID_ALPHA)),
        invalid: chrome::colour(viz::STATUS.critical),
        missing: chrome::colour(if dark {
            viz::NULL_INK_DARK
        } else {
            viz::NULL_INK_LIGHT
        }),
        bar: chrome::colour(mark),
        tints,
        mark,
        stored: false,
    }
}

impl ColumnHeaderFrame {
    /// The name the band draws for `facts`: with its unit over formatted
    /// values, and the column's name alone over stored ones.
    #[must_use]
    pub fn name_of(&self, facts: &ColumnFacts) -> String {
        if self.stored {
            facts.column.clone()
        } else {
            facts.header_name()
        }
    }

    /// The band's height in logical points: the rows this density stacks, plus
    /// the inset above the first and below the last.
    #[must_use]
    pub fn extent(&self) -> f32 {
        let stacked = NAME_ROW
            + VALIDITY_ROW
            + TYPES_ROW
            + self.plot_row()
            + self.range_row()
            + if self.density.is_full() {
                #[allow(clippy::cast_precision_loss)]
                let captions = CAPTION_ROWS as f32 * CAPTION_ROW;
                captions
            } else {
                DISTINCT_ROW
            };
        2.0f32.mul_add(INSET_Y, stacked)
    }

    /// The row the picture of the distribution is drawn in: the rug's at the
    /// compact density, the bar chart's at the full one.
    #[must_use]
    pub const fn plot_row(&self) -> f32 {
        match self.density {
            GridDensity::Full => DISTRIBUTION_ROW,
            GridDensity::Compact => RUG_ROW,
        }
    }

    /// The row the minimum and the maximum are drawn in.
    #[must_use]
    pub const fn range_row(&self) -> f32 {
        if self.density.is_full() {
            RANGE_ROW_FULL
        } else {
            RANGE_ROW_COMPACT
        }
    }

    /// The narrowest a column of this band may be drawn.
    #[must_use]
    pub const fn floor(&self) -> f32 {
        if self.density.is_full() {
            FLOOR_FULL
        } else {
            FLOOR_COMPACT
        }
    }

    /// The tint for storage type number `index`, wrapping at the palette's
    /// length so a table of more storage types than the palette has slots
    /// still draws.
    #[must_use]
    pub fn tint(&self, index: usize) -> egui::Color32 {
        self.tints[index % self.tints.len()]
    }

    /// The ink one column of the rug takes for `share` of the busiest
    /// bucket's count.
    ///
    /// Square-rooted so a long tail is visible beside a mode, and floored at
    /// this module's private `RUG_ALPHA_FLOOR` so a bucket holding a single row
    /// is not invisible.
    #[must_use]
    pub fn rug_ink(&self, share: f32) -> egui::Color32 {
        chrome::colour(Rgba::new(
            self.mark.r,
            self.mark.g,
            self.mark.b,
            self.rug_alpha(share),
        ))
    }

    /// The alpha [`ColumnHeaderFrame::rug_ink`] resolves, recorded beside the
    /// ink so a test reads the number rather than a quantised colour.
    #[must_use]
    pub fn rug_alpha(&self, share: f32) -> f32 {
        share.max(0.0).sqrt().clamp(RUG_ALPHA_FLOOR, 1.0)
    }
}

// ---------------------------------------------------------------------------
// The faces.
// ---------------------------------------------------------------------------

/// The column name's face: the UI sans at the UI size — the same face the
/// cells beneath it draw in.
fn name_font() -> egui::FontId {
    egui::FontId::proportional(typography::UI_SIZE)
}

/// The validity count's face: the smallest mono step the band uses, because it
/// sits inside a 12-point row beside a 3-point rule.
fn count_font() -> egui::FontId {
    egui::FontId::monospace(typography::UI_SIZE - 3.5)
}

/// The face every other line takes: the leaf, the storage type, the range and
/// the caption rows. Mono, because those lines are read against each other
/// down a column of cells and a proportional face lines nothing up.
fn detail_font() -> egui::FontId {
    egui::FontId::monospace(typography::UI_SIZE - 3.0)
}

// ---------------------------------------------------------------------------
// What a band knows about its columns.
// ---------------------------------------------------------------------------

/// The facts one table's band draws from: the profile of each column by name,
/// and the tint each storage type takes.
///
/// Built once per document rather than per frame, and looked up by column name
/// because the grid's columns come back from the engine's own rows query while
/// the facts come from the profile the file was opened with.
#[derive(Clone, Debug, Default)]
pub struct ColumnBandFacts {
    by_name: std::collections::BTreeMap<String, ColumnFacts>,
    /// The columns' names in the order the table declares them.
    order: Vec<String>,
    tints: std::collections::BTreeMap<String, usize>,
    /// How each column's values are shown, for the grid's cells.
    shown: crate::data_grid::Shown,
}

impl ColumnBandFacts {
    /// The facts of `columns`, with a tint assigned to each distinct storage
    /// type in the order the columns first mention it — so the leftmost
    /// column's type is tint 0 whatever the table is.
    #[must_use]
    pub fn new(columns: &[ColumnFacts]) -> Self {
        let mut tints = std::collections::BTreeMap::new();
        let mut next = 0usize;
        for column in columns {
            if !tints.contains_key(&column.storage) {
                tints.insert(column.storage.clone(), next);
                next += 1;
            }
        }
        Self {
            by_name: columns
                .iter()
                .map(|c| (c.column.clone(), c.clone()))
                .collect(),
            order: columns.iter().map(|c| c.column.clone()).collect(),
            tints,
            shown: columns
                .iter()
                .map(|c| (c.column.clone(), c.representation.clone()))
                .collect(),
        }
    }

    /// How each column's values are shown, by column name.
    #[must_use]
    pub fn shown(&self) -> &crate::data_grid::Shown {
        &self.shown
    }

    /// Whether any column was declared.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }

    /// How many columns were declared.
    #[must_use]
    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// Each column's facts, in the order the table declares them.
    pub fn columns(&self) -> impl Iterator<Item = &ColumnFacts> {
        self.order.iter().filter_map(|name| self.by_name.get(name))
    }

    /// The facts for the column the table spells `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&ColumnFacts> {
        self.by_name.get(name)
    }

    /// Which tint that column's storage type takes.
    #[must_use]
    pub fn tint_index(&self, facts: &ColumnFacts) -> usize {
        self.tints.get(&facts.storage).copied().unwrap_or(0)
    }

    /// **These facts, measured over fewer rows**: each column `profiles`
    /// names takes its row and null counts, its bounds and its moments from
    /// that profile, and keeps everything else (its label, tile, glyph and
    /// how its values are shown), which the rows a filter keeps cannot
    /// change. A column `profiles` does not name keeps its own figures.
    ///
    /// The grid's band reads this while a `where` holds, so its counts,
    /// ranges and histograms describe the rows the grid shows rather than
    /// the whole table.
    #[must_use]
    pub fn narrowed(&self, profiles: &[brightfield_engine::ColumnProfile]) -> Self {
        let mut narrowed = self.clone();
        for profile in profiles {
            if let Some(facts) = narrowed.by_name.get_mut(&profile.name) {
                let had = facts.rows.saturating_sub(facts.nulls);
                facts.invalid = invalid_share_of(facts.invalid, had, profile.non_null);
                facts.rows = profile.non_null.saturating_add(profile.nulls);
                facts.nulls = profile.nulls;
                facts.min.clone_from(&profile.min);
                facts.max.clone_from(&profile.max);
                facts.moments.clone_from(&profile.moments);
                facts.distinct = profile.distinct;
                facts.distinct_approximate = profile.distinct_approximate;
                facts.top_values.clone_from(&profile.top_values);
                facts.temporal.clone_from(&profile.temporal);
            }
        }
        narrowed
    }
}

/// The table's `invalid` count of `had` values carried to `kept` of them at
/// the same rate. The count is the FineType sample's failure rate scaled to
/// the table, and the filtered rows carry no type source to check again, so
/// the rate is what is known. A column with failures keeps at least one
/// while any value remains, so the band still shows the type failed there.
pub(crate) fn invalid_share_of(invalid: u64, had: u64, kept: u64) -> u64 {
    if invalid == 0 || had == 0 || kept == 0 {
        return 0;
    }
    let scaled = u128::from(invalid) * u128::from(kept) / u128::from(had);
    u64::try_from(scaled).unwrap_or(u64::MAX).clamp(1, kept)
}

// ---------------------------------------------------------------------------
// The drawn record.
// ---------------------------------------------------------------------------

/// The statistics rows of one cell, at the full density: the number the engine
/// gave and the text drawn from it, so a test can hold the band to arithmetic
/// rather than to a format string.
#[derive(Clone, Debug, PartialEq)]
pub struct BandStats {
    pub mean: f64,
    pub mean_text: String,
    pub median: f64,
    pub median_text: String,
    pub sd: Option<f64>,
    pub sd_text: String,
    pub distinct: u64,
    pub distinct_text: String,
}

/// **The parts of a band cell an operation can start from**, where each was
/// drawn: see [`crate::operation_ui::header`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BandParts {
    /// The column's name.
    pub name: egui::Rect,
    /// The column's type: its leaf and storage type, else its title, else its
    /// glyph. `None` for a column that drew no such thing.
    pub kind: Option<egui::Rect>,
    /// The validity band with its share of valid values.
    pub missing: egui::Rect,
}

/// Kind of proportion bar painted in the header band's plot slot for a
/// categorical, text, boolean, or constant column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CategoryBarKind {
    /// Full-width fill for a constant 1-value column.
    Constant,
    /// Leading value's share (>= 5% of rows) in a stacked proportion bar.
    TopValue,
    /// Remaining non-null share beside [`Self::TopValue`].
    Remainder,
    /// Distinct-to-non-null cardinality proportion bar for high-cardinality text.
    Cardinality,
}

/// One proportion bar painted in the header band's plot slot for a non-numeric
/// column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CategoryBarDrawn {
    /// Screen rect painted for this segment.
    pub rect: egui::Rect,
    /// Concrete fill colour painted.
    pub fill: egui::Color32,
    /// Which proportion-bar role this segment represents.
    pub kind: CategoryBarKind,
}

/// What one column's band cell drew.
///
/// Recorded from the same expressions that paint, so a row that stopped being
/// drawn stops being here. The rects are window-space logical points.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnBandDrawn {
    /// The column's index in the table.
    pub column: usize,
    /// Active role wash painted on this header cell.
    pub role: ColumnRoleWash,
    /// Top accent rule or active role bar rect and colour painted at the top
    /// of the header cell, if any.
    pub header_bar: Option<(egui::Rect, egui::Color32)>,
    /// Proportion bars painted in the plot slot for categorical/text/constant
    /// columns.
    pub category_bars: Vec<CategoryBarDrawn>,
    /// Where the parts an operation can start from were drawn.
    pub parts: BandParts,
    /// The column's name, as drawn.
    pub name: String,
    /// The Tabler icon name of the FineType glyph painted before the column name.
    pub glyph: String,
    /// The shared column mark painted for this header cell.
    pub mark: ColumnMarkDrawn,
    /// The density this cell drew at.
    pub density: GridDensity,
    /// The catalogue title naming the column's type, at the compact density,
    /// when the catalogue had one. Drawn on a row of its own under the
    /// validity band, elided when the column is narrower than it.
    pub title: Option<String>,
    /// Where [`Self::title`] was painted.
    pub title_rect: Option<egui::Rect>,
    /// Legacy field kept empty because the catalogue icon is now drawn as the
    /// leading [`Self::glyph`] rather than separately before [`Self::title`].
    pub icon: Option<String>,
    /// The cell's own box.
    pub cell: egui::Rect,
    /// The clip it drew under.
    pub clip: egui::Rect,
    /// The band's height, summed from the rows this density stacks.
    pub extent: f32,
    /// Rows carrying a value that is neither invalid nor missing.
    pub valid: u64,
    /// Rows whose value fails the column's FineType type, which is zero for a
    /// column whose values nothing checked.
    pub invalid: u64,
    /// Rows where the column is null.
    pub missing: u64,
    /// The validity band's own rect — the cell less the count's width.
    pub validity: egui::Rect,
    /// The three segments of it, valid then invalid then missing.
    pub segments: [egui::Rect; 3],
    /// The count at its trailing end.
    pub count_text: String,
    /// The rug's rect, at the compact density.
    pub rug: Option<egui::Rect>,
    /// One alpha per rug column, in the order they were painted.
    pub rug_alphas: Vec<f32>,
    /// The minimum and the maximum, as drawn.
    pub range: Option<(String, String)>,
    /// Where each of them was painted.
    pub range_rects: Option<(egui::Rect, egui::Rect)>,
    /// The finetype leaf, at the full density.
    pub leaf: Option<String>,
    /// The storage type beside it.
    pub storage: Option<String>,
    /// Where [`Self::leaf`] and [`Self::storage`] were painted — the leading
    /// and trailing rects [`text_ink::row_ends`] handed back for the same
    /// two-ended row [`Self::range_rects`] is for the range below it.
    ///
    /// A caller checking "did this cell draw its leaf" by asking whether
    /// *any* text inside the cell contains the leaf string cannot tell a
    /// drawn leaf from a drawn storage type that happens to read the same —
    /// which is the ordinary case on a build with no FineType bundle, where
    /// [`crate::one_step::ColumnFacts::leaf`] falls back to the storage type
    /// itself. These two rects are what let a test ask the position-specific
    /// question instead: is the leaf's own string among the text painted at
    /// its own end of the row, independent of what the other end drew.
    pub type_rects: Option<(egui::Rect, egui::Rect)>,
    /// One rect per bar of the distribution, at the full density: the distinct
    /// count of them where that is at most
    /// [`VALUE_BAR_LIMIT`](brightfield_engine::profile::VALUE_BAR_LIMIT), and
    /// [`DISPLAY_BINS`](brightfield_engine::profile::DISPLAY_BINS) otherwise. A
    /// bin holding no row is a zero-height rect and is still here, so the count
    /// is the shape of the distribution rather than a count of what happened
    /// to be non-empty.
    pub bars: Vec<egui::Rect>,
    /// The statistics rows, at the full density.
    pub stats: Option<BandStats>,
    /// How far down the cell the rows actually stacked, from the top of the
    /// content box to the bottom of the last row that painted.
    ///
    /// The band's own arithmetic, read back off the drawing rather than off
    /// [`ColumnHeaderFrame::extent`], which is where the same sum is stated.
    /// A block that paints a row and forgets to advance past it leaves the
    /// two disagreeing, and `the_rows_stack_to_the_extent_the_frame_claims`
    /// is what notices — the distinct row was that block, and nothing could
    /// have failed for it.
    pub stacked: f32,
    /// The distinct count, at the compact density's own row. `None` for a
    /// column with no moments, and `None` at the full density too, whose
    /// [`Self::stats`] carries the same number on its own `distinct` field
    /// instead.
    pub distinct: Option<u64>,
    /// The text [`Self::distinct`] was painted as.
    pub distinct_text: Option<String>,
    /// Where [`Self::distinct_text`] was painted — the compact density's own
    /// row, below the range and never over the rug, which
    /// `the_compact_bands_distinct_row_draws_below_the_range_and_never_over_the_rug`
    /// holds. `None` under the same conditions as [`Self::distinct`].
    pub distinct_rect: Option<egui::Rect>,
}

// ---------------------------------------------------------------------------
// Formatting.
// ---------------------------------------------------------------------------

/// A count with thousands separators.
#[must_use]
pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// A statistic as the band prints it.
///
/// Two decimal places below a thousand, a separated integer at or above one,
/// and an exponent where the magnitude would otherwise print as a wall of
/// digits or as `0.00`. A non-finite value prints as an em dash rather than as
/// `NaN`, which reads as a bug in the band rather than as an absent number.
#[must_use]
pub fn format_statistic(v: f64) -> String {
    if !v.is_finite() {
        return "\u{2014}".to_string();
    }
    let magnitude = v.abs();
    if magnitude >= 1e9 || (magnitude > 0.0 && magnitude < 1e-3) {
        return format!("{v:.3e}");
    }
    if magnitude >= 1000.0 {
        let rounded = v.round();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let whole = rounded.abs() as u64;
        let sign = if rounded < 0.0 { "-" } else { "" };
        return format!("{sign}{}", thousands(whole));
    }
    format!("{v:.2}")
}

/// One value as the band's range and the grid's cells print it.
///
/// [`format_statistic`]'s rule, so a column's bounds, its cells and its mean
/// read at one precision, except that a whole number below a thousand prints
/// as its digits: `52` where a count of years or rooms is stored as a double,
/// not `52.00`. Below a thousand, a value that only rounds to a whole number
/// keeps its two places, so `10.00` still says the stored value is not exactly
/// ten. From a thousand up to a billion the statistic's rule rounds each value
/// to a separated whole number, so `1,000` may stand for `1000.4`, and above
/// that it prints an exponent; the cell keeps the stored text for the status
/// band to show.
#[must_use]
pub fn format_value(v: f64) -> String {
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 1000.0 {
        // Adding zero turns a negative zero into a positive one, which would
        // otherwise print as `-0`.
        return format!("{:.0}", v + 0.0);
    }
    format_statistic(v)
}

/// Whether a column stored as `storage` holds fractional numbers: the types
/// [`format_value`] rounds. Integer types are left out on purpose, because
/// their text is already exact and short, and a year or an identifier printed
/// with a thousands separator (`2,024`) reads as a quantity it is not.
#[must_use]
pub fn is_fractional_storage(storage: &str) -> bool {
    let upper = storage.trim().to_ascii_uppercase();
    let base = upper.split('(').next().unwrap_or(&upper).trim();
    matches!(
        base,
        "FLOAT" | "FLOAT4" | "FLOAT8" | "REAL" | "DOUBLE" | "DECIMAL" | "NUMERIC"
    )
}

/// One bound of a column stored as `storage`: the engine's text rounded by
/// [`format_value`] when the column holds fractional numbers, and the engine's
/// text unchanged otherwise, which
/// `a_value_reads_at_two_places_and_a_whole_one_as_digits` pins. The band's
/// range row does not print a date or a timestamp through this:
/// [`range_bounds`] sends those through
/// [`crate::receipt::fitted_temporal_bounds`]. The inspector's rail keeps the
/// engine's text whole, so the exact bound stays one click away.
#[must_use]
pub fn format_bound(storage: &str, text: &str) -> String {
    if is_fractional_storage(storage) {
        if let Ok(v) = text.trim().parse::<f64>() {
            if v.is_finite() {
                return format_value(v);
            }
        }
    }
    text.to_string()
}

/// The two bounds the range row prints for `facts`, or `None` for a column
/// with no minimum or maximum.
///
/// A date or timestamp column's bounds are printed at the resolution their
/// span fits ([`crate::receipt::fitted_temporal_bounds`]), the receipt's rule:
/// a year of timestamps prints two dates, not two full stamps that cannot both
/// fit a column. A number's bounds go through [`format_bound`], as
/// `a_timestamp_range_prints_at_the_resolution_its_span_fits` reads back.
#[must_use]
pub fn range_bounds(facts: &ColumnFacts) -> Option<(String, String)> {
    let (min, max) = facts.min.as_deref().zip(facts.max.as_deref())?;
    if crate::receipt::is_temporal_type(&facts.storage) {
        return Some(crate::receipt::fitted_temporal_bounds(min, max));
    }
    Some((
        format_bound(&facts.storage, min),
        format_bound(&facts.storage, max),
    ))
}

/// The FineType glyph a column carries: the coordinate icon for one half of a
/// coordinate pair, else the catalogue entry's icon override, else the
/// FineType family icon, else the storage type fallback.
///
/// Off [`ColumnFacts::coordinate`], not [`ColumnFacts::paired`]: `paired`
/// carries a name on the joint map's own entry and stays empty on a
/// coordinate column's own histogram entry, which
/// `a_coordinate_columns_own_histogram_reports_its_own_reason_and_no_pair`
/// reads back — so a coordinate column's own histogram row would draw the
/// plain-number glyph if this read that field instead. `coordinate` stays
/// true on that row too, which
/// `the_glyph_and_the_map_title_do_not_depend_on_tile_order` reads back as
/// the coordinate glyph whichever tile the generator lists first.
#[must_use]
pub fn glyph_for(facts: &ColumnFacts) -> crate::type_glyph::Glyph {
    crate::type_glyph::glyph_for_resolved(
        facts.label.as_deref(),
        facts.icon.as_deref(),
        &facts.storage,
        facts.coordinate,
    )
}

/// The three segments of the validity band, left to right: valid, invalid,
/// missing.
///
/// Widths are shares of the row count, so the three abut and together span
/// `band`. A column with no rows gives the whole width to the valid segment,
/// which is the honest shape for an empty table: nothing is missing from it.
#[must_use]
pub fn validity_segments(
    band: egui::Rect,
    valid: u64,
    invalid: u64,
    missing: u64,
) -> [egui::Rect; 3] {
    let total = valid.saturating_add(invalid).saturating_add(missing);
    #[allow(clippy::cast_precision_loss)]
    let share = |n: u64| -> f32 {
        if total == 0 {
            0.0
        } else {
            n as f32 / total as f32
        }
    };
    let a = if total == 0 { 1.0 } else { share(valid) };
    let b = a + share(invalid);
    let at = |t: f32| band.left() + band.width() * t.clamp(0.0, 1.0);
    [
        egui::Rect::from_min_max(band.min, egui::pos2(at(a), band.bottom())),
        egui::Rect::from_min_max(
            egui::pos2(at(a), band.top()),
            egui::pos2(at(b), band.bottom()),
        ),
        egui::Rect::from_min_max(egui::pos2(at(b), band.top()), band.max),
    ]
}

// ---------------------------------------------------------------------------
// The paint.
// ---------------------------------------------------------------------------

/// How wide one cell's band content wants to be, before the density's floor
/// and the cells beneath it are considered.
///
/// The header's own claim on the column's width: the glyph and the name on one
/// row, at the full density the leaf and the storage type on another, and at
/// the compact density the catalogue title (up to `RANGE_CLAIM_MAX`, past
/// which it elides) and the distinct count, each on a row of its own.
///
/// **A row that can be wider than the name has to be in this sum**, or the
/// column is sized for a header it does not have —
/// `the_width_a_column_claims_covers_its_distinct_row` is what holds that for
/// the row it was missing. The distinct row was not in it:
/// `1,234,567 distinct` lays out at 97 points against the 80 of content a
/// column at the compact floor has, so a seven-figure count ran into the
/// column beside it. It is the row here with no way to give way — the
/// two-ended rows elide through [`text_ink::row_ends`] when the column is
/// narrow, and a lone left-aligned label just keeps going.
#[must_use]
pub fn band_content_width(
    painter: &egui::Painter,
    facts: &ColumnFacts,
    frame: &ColumnHeaderFrame,
) -> f32 {
    let width_of = |text: &str, font: egui::FontId| -> f32 {
        if text.is_empty() {
            0.0
        } else {
            painter
                .layout_no_wrap(text.to_owned(), font, egui::Color32::PLACEHOLDER)
                .size()
                .x
        }
    };
    let name = control::ICON_XS + spacing::SPACE_3 + width_of(&frame.name_of(facts), name_font());
    let types = if frame.density.is_full() {
        width_of(&facts.leaf, detail_font())
            + spacing::SPACE_4
            + width_of(&facts.storage, detail_font())
    } else {
        // The title elides when the column is narrower, so its claim stops at
        // the same limit as the range row's rather than widen a column for a
        // long title.
        facts.title.as_deref().map_or(0.0, |title| {
            width_of(title, detail_font()).min(RANGE_CLAIM_MAX)
        })
    };
    let non_null = facts.rows.saturating_sub(facts.nulls);
    let distinct = if frame.density.is_full() {
        // The full density states its distinct count inside the caption rows,
        // which are two-ended and elide.
        0.0
    } else {
        facts.moments.as_ref().map_or(0.0, |moments| {
            width_of(
                &format!("{} distinct", thousands(moments.distinct.min(non_null))),
                detail_font(),
            )
        })
    };
    // Both bounds whole with the range row's gap between them, up to a limit:
    // past it the row elides its lower bound rather than widen the column.
    let range = range_bounds(facts).map_or(0.0, |(min, max)| {
        (width_of(&min, detail_font()) + RANGE_ROW_GAP + width_of(&max, detail_font()))
            .min(RANGE_CLAIM_MAX)
    });
    2.0f32.mul_add(INSET_X, name.max(types).max(distinct).max(range))
}

/// Paint one column's band cell into `cell` at resting shading
/// ([`ColumnRoleWash::None`]), and report what it drew.
///
/// `painter` is the header cell's own, already clipped by the widget to what
/// survives the scroll; `cell` is the whole box the column occupies whether or
/// not all of it is visible, so the record reads as *where this column is*
/// with the clip beside it saying how much of it reaches the reader.
pub fn draw_column_band(
    painter: &egui::Painter,
    cell: egui::Rect,
    column: usize,
    facts: &ColumnFacts,
    tint: usize,
    frame: &ColumnHeaderFrame,
) -> ColumnBandDrawn {
    draw_column_band_with_role(
        painter,
        cell,
        column,
        facts,
        tint,
        ColumnRoleWash::None,
        frame,
    )
}

/// Paint one column's band cell into `cell` with an explicit [`ColumnRoleWash`]
/// (resting storage-type shading when [`ColumnRoleWash::None`], or an active
/// `Source`/`Filtered`/`Preview` role wash override), and report what it drew.
#[allow(clippy::too_many_lines)]
pub fn draw_column_band_with_role(
    painter: &egui::Painter,
    cell: egui::Rect,
    column: usize,
    facts: &ColumnFacts,
    tint: usize,
    role: ColumnRoleWash,
    frame: &ColumnHeaderFrame,
) -> ColumnBandDrawn {
    let mark = ColumnMark::from_facts_with_label(facts, frame.name_of(facts));
    let kind = mark.kind;
    let inks = mark.inks(frame.mode);
    if let Some(wash) = resolve_column_wash(kind, role, frame.mode) {
        painter.rect_filled(cell, 0.0, wash);
    } else {
        painter.rect_filled(cell, 0.0, frame.fill);
        painter.rect_filled(cell, 0.0, frame.tint(tint));
    }
    let header_bar = resolve_header_bar(kind, role, frame.mode).map(|colour| {
        let rect =
            egui::Rect::from_min_size(cell.left_top(), egui::vec2(cell.width(), HEADER_BAR_HEIGHT));
        painter.rect_filled(rect, 0.0, colour);
        (rect, colour)
    });
    painter.line_segment(
        [cell.right_top(), cell.right_bottom()],
        egui::Stroke::new(1.0, frame.separator),
    );
    painter.line_segment(
        [cell.left_bottom(), cell.right_bottom()],
        egui::Stroke::new(1.0, frame.rule),
    );

    let inner = cell.shrink2(egui::vec2(INSET_X, INSET_Y));
    let mut y = inner.top();

    // 1. The glyph and the name, painted through the shared ColumnMark component.
    let name_slot = egui::Rect::from_min_size(
        egui::pos2(inner.left(), y),
        egui::vec2(inner.width().max(0.0), NAME_ROW),
    );
    let mark_drawn = mark.paint(
        painter,
        name_slot,
        &MarkPaint::new(name_font(), control::ICON_XS, MarkShape::Inline, frame.mode),
    );
    let glyph_rect = mark_drawn.glyph_rect;
    let name_rect = mark_drawn.name_rect;
    y += NAME_ROW;

    // 2. The validity band, with its count at the trailing end.
    //
    // The count is the share of the column's rows that hold a value valid for
    // its FineType type: present, and not failing the type's check. Nulls and
    // failed values both count against it, so it is the one figure where the
    // band once named the missing rows and the statistics the nulls. A column
    // nothing checked has no invalid values, and its share is the rows that
    // carry a value.
    let missing = facts.nulls;
    let invalid = facts.invalid.min(facts.rows.saturating_sub(missing));
    let valid = facts.rows.saturating_sub(invalid).saturating_sub(missing);
    let count_text = format!("{} valid", crate::receipt::share_text(valid, facts.rows));
    let count_width = painter
        .layout_no_wrap(count_text.clone(), count_font(), egui::Color32::PLACEHOLDER)
        .size()
        .x;
    let validity = egui::Rect::from_min_size(
        egui::pos2(inner.left(), (VALIDITY_ROW - VALIDITY_BAND) / 2.0 + y),
        egui::vec2(
            (inner.width() - count_width - spacing::SPACE_3).max(0.0),
            VALIDITY_BAND,
        ),
    );
    // The validity row whole, the band and its count: where a gesture on the
    // column's missing values lands.
    let missing_row = egui::Rect::from_min_max(
        egui::pos2(inner.left(), y),
        egui::pos2(inner.right(), y + VALIDITY_ROW),
    );
    let segments = validity_segments(validity, valid, invalid, missing);
    for (rect, ink) in segments
        .iter()
        .zip([frame.valid, frame.invalid, frame.missing])
    {
        painter.rect_filled(*rect, 0.0, ink);
    }
    painter.text(
        egui::pos2(inner.right(), y + VALIDITY_ROW / 2.0),
        egui::Align2::RIGHT_CENTER,
        &count_text,
        count_font(),
        frame.count,
    );
    y += VALIDITY_ROW;

    // 3. The type: the finetype leaf and the storage type at the full density,
    // the catalogue title at the compact one.
    let (mut title, icon, mut title_rect) = (None, None, None);
    let (leaf, storage, type_rects) = if frame.density.is_full() {
        // The same two-ended row as the range and the statistics below it. No
        // fixture in this repository makes these two collide — a full-density
        // cell is wide — but the shape is the one that collided at three other
        // sites, and a narrow column with a long storage type is the case
        // nobody has opened yet.
        let ends = text_ink::row_ends(
            painter,
            egui::Rect::from_min_max(
                egui::pos2(inner.left(), y),
                egui::pos2(inner.right(), y + TYPES_ROW),
            ),
            &text_ink::TwoEndedRow {
                leading: &facts.leaf,
                trailing: &facts.storage,
                font: detail_font(),
                gap: RANGE_GAP,
                leading_ink: frame.leaf,
                trailing_ink: frame.storage,
            },
        );
        y += TYPES_ROW;
        (
            Some(facts.leaf.clone()),
            Some(facts.storage.clone()),
            Some((ends.leading, ends.trailing)),
        )
    } else {
        // The title on a row of its own, elided when the column is narrower
        // than it. A column with no title, such as one opened with no
        // catalogue, leaves the row empty: the frame reserves it for every
        // column, so the rows under it line up across the band.
        if let Some(text) = facts.title.as_deref() {
            let galley = text_ink::fit(painter, text, detail_font(), inner.width(), frame.caption);
            let pos = egui::pos2(inner.left(), y + (TYPES_ROW - galley.size().y) / 2.0);
            title_rect = Some(egui::Rect::from_min_size(pos, galley.size()));
            painter.galley(pos, galley, frame.caption);
            title = Some(text.to_owned());
        }
        y += TYPES_ROW;
        (None, None, None)
    };

    // 4. The picture of the distribution: a bar chart at the full density, a
    //    rug at the compact one for numeric columns, a 24-bin histogram for
    //    temporal columns, and a top-value / cardinality / constant proportion
    //    bar for categorical/text columns.
    let plot = egui::Rect::from_min_size(
        egui::pos2(inner.left(), y),
        egui::vec2(inner.width(), frame.plot_row()),
    );
    let mut bars = Vec::new();
    let mut rug = None;
    let mut rug_alphas = Vec::new();
    let mut category_bars = Vec::new();
    let non_null = facts.rows.saturating_sub(facts.nulls);
    if frame.density.is_full() {
        if let Some(moments) = facts.moments.as_ref() {
            bars = draw_bars(painter, plot, moments, chrome::colour(inks.bar));
        } else if let Some(dist) = facts
            .temporal
            .as_ref()
            .and_then(|t| t.distribution.as_ref())
            .filter(|_| non_null > 0)
        {
            bars = draw_temporal_bars(painter, plot, &dist.bins, chrome::colour(inks.bar), frame);
        } else {
            category_bars = draw_category_bars(painter, plot, facts, kind, frame);
        }
        painter.line_segment(
            [plot.left_bottom(), plot.right_bottom()],
            egui::Stroke::new(1.0, frame.rule),
        );
    } else if let Some(moments) = facts.moments.as_ref() {
        let drawn = draw_rug_in_colour(painter, plot, moments, frame, inks.bar);
        rug = Some(drawn.rect);
        rug_alphas = drawn.alphas;
    } else if let Some(dist) = facts
        .temporal
        .as_ref()
        .and_then(|t| t.distribution.as_ref())
        .filter(|_| non_null > 0)
    {
        bars = draw_temporal_bars(painter, plot, &dist.bins, chrome::colour(inks.bar), frame);
    } else {
        category_bars = draw_category_bars(painter, plot, facts, kind, frame);
    }
    y += frame.plot_row();

    // 5. The range.
    let (range_texts, range_rects) = match range_bounds(facts) {
        Some((min, max)) => {
            // The upper bound is laid out first and the lower one fitted to
            // what is left. Drawn at fixed anchors this row put
            // `2026-02-02` on top of `2026-02-07` on a date column at the
            // compact width, which `no_two_texts_are_drawn_into_one_place`
            // measured at 28 points of shared ink.
            let ends = text_ink::row_ends(
                painter,
                egui::Rect::from_min_max(
                    egui::pos2(inner.left(), y),
                    egui::pos2(inner.right(), y + frame.range_row()),
                ),
                &text_ink::TwoEndedRow {
                    leading: &min,
                    trailing: &max,
                    font: detail_font(),
                    gap: RANGE_ROW_GAP,
                    leading_ink: frame.range,
                    trailing_ink: frame.range,
                },
            );
            (Some((min, max)), Some((ends.leading, ends.trailing)))
        }
        None => (None, None),
    };
    y += frame.range_row();

    // 6. The statistics — the full density's alone.
    let stats = if frame.density.is_full() {
        let non_null = facts.rows.saturating_sub(facts.nulls);
        let stats = facts.moments.as_ref().map(|moments| {
            let distinct = moments.distinct.min(non_null);
            let stats = BandStats {
                mean: moments.mean,
                mean_text: format!("mean {}", format_statistic(moments.mean)),
                median: moments.median,
                median_text: format!("median {}", format_statistic(moments.median)),
                sd: moments.sd,
                sd_text: format!(
                    "sd {}",
                    moments
                        .sd
                        .map_or_else(|| "\u{2014}".to_string(), format_statistic)
                ),
                distinct,
                distinct_text: format!("{} distinct", thousands(distinct)),
            };
            // Two clauses to a row, and the same measured shape the range
            // row above uses: `median 859,702` and `sd 5,634,890` at fixed
            // anchors shared 28 points of ink on this file's own numbers.
            for (left, right) in [
                (stats.mean_text.as_str(), ""),
                (stats.median_text.as_str(), stats.sd_text.as_str()),
                (stats.distinct_text.as_str(), ""),
            ] {
                let row = egui::Rect::from_min_max(
                    egui::pos2(inner.left(), y),
                    egui::pos2(inner.right(), y + CAPTION_ROW),
                );
                if right.is_empty() {
                    painter.text(
                        egui::pos2(inner.left(), y + CAPTION_ROW / 2.0),
                        egui::Align2::LEFT_CENTER,
                        left,
                        detail_font(),
                        frame.caption,
                    );
                } else {
                    text_ink::row_ends(
                        painter,
                        row,
                        &text_ink::TwoEndedRow {
                            leading: left,
                            trailing: right,
                            font: detail_font(),
                            gap: RANGE_GAP,
                            leading_ink: frame.caption,
                            trailing_ink: frame.caption,
                        },
                    );
                }
                y += CAPTION_ROW;
            }
            stats
        });
        if stats.is_none() {
            // The rows belong to the frame, not to the column. A column with
            // no moments states nothing in them and the band still reserves
            // them, so the cursor moves whether or not anything was painted —
            // otherwise the next row lands on top of this one the day a row is
            // added below.
            #[allow(clippy::cast_precision_loss)]
            let reserved = CAPTION_ROWS as f32 * CAPTION_ROW;
            y += reserved;
        }
        stats
    } else {
        None
    };

    // 7. The distinct / top-value summary — the compact density's own row,
    //    below the range. The full density does not draw this a second time:
    //    its own distinct count is already inside `stats`, painted above.
    let mut distinct = None;
    let mut distinct_text = None;
    let mut distinct_rect = None;
    if !frame.density.is_full() {
        let non_null = facts.rows.saturating_sub(facts.nulls);
        if let Some(moments) = facts.moments.as_ref() {
            let count = moments.distinct.min(non_null);
            let text = format!("{} distinct", thousands(count));
            let rect = painter.text(
                egui::pos2(inner.left(), y + DISTINCT_ROW / 2.0),
                egui::Align2::LEFT_CENTER,
                &text,
                detail_font(),
                frame.caption,
            );
            distinct = Some(count);
            distinct_text = Some(text);
            distinct_rect = Some(rect);
        } else if non_null > 0 && (facts.distinct > 0 || !facts.top_values.is_empty()) {
            let shade = semantic(frame.mode.is_dark()).column_shading;
            let is_constant = facts.distinct == 1
                || (facts.top_values.len() == 1 && facts.top_values[0].count == non_null);
            let (count, text, ink) = if is_constant {
                (1u64, "1 const".to_owned(), frame.caption)
            } else if let Some(top) = facts
                .top_values
                .first()
                .filter(|t| t.count > 1 && t.count.saturating_mul(TOP_SHARE_FROM) >= facts.rows)
            {
                let share = crate::receipt::share_text(top.count, facts.rows);
                let label = crate::column_explorer::value_label(&top.value);
                let ink = if is_known_sentinel(&top.value) {
                    chrome::colour(shade.sentinel_ink)
                } else {
                    frame.caption
                };
                (
                    facts.distinct.min(non_null),
                    format!("{label} {share}"),
                    ink,
                )
            } else {
                let count = facts.distinct.min(non_null);
                let tilde = if facts.distinct_approximate { "~" } else { "" };
                (
                    count,
                    format!("{tilde}{} distinct", thousands(count)),
                    frame.caption,
                )
            };
            let galley = text_ink::fit(painter, &text, detail_font(), inner.width(), ink);
            let pos = egui::pos2(inner.left(), y + (DISTINCT_ROW - galley.size().y) / 2.0);
            let rect = egui::Rect::from_min_size(pos, galley.size());
            painter.galley(pos, galley, ink);
            distinct = Some(count);
            distinct_text = Some(text);
            distinct_rect = Some(rect);
        }
        // Reserved by the frame, so advanced past whether or not this column
        // had a count to put in it.
        y += DISTINCT_ROW;
    }

    // The type, as a place to act: the leaf and storage row at the full
    // density, the title row at the compact one, and the glyph where neither
    // was drawn. One of them and not their union, which would reach across the
    // name or the validity row between them.
    let kind_part = type_rects
        .map(|(leaf, storage)| leaf.union(storage))
        .or(title_rect)
        .or(glyph_rect);
    let glyph_name = mark_drawn.glyph.to_string();
    ColumnBandDrawn {
        column,
        role,
        header_bar,
        category_bars,
        parts: BandParts {
            name: name_rect,
            kind: kind_part,
            missing: missing_row,
        },
        name: facts.column.clone(),
        glyph: glyph_name,
        mark: mark_drawn,
        density: frame.density,
        title,
        title_rect,
        icon,
        cell,
        clip: painter.clip_rect(),
        extent: frame.extent(),
        valid,
        invalid,
        missing,
        validity,
        segments,
        count_text,
        rug,
        rug_alphas,
        range: range_texts,
        range_rects,
        leaf,
        storage,
        type_rects,
        bars,
        stats,
        distinct,
        distinct_text,
        distinct_rect,
        stacked: y - inner.top(),
    }
}

/// Whether `storage` is a nested or binary DuckDB type whose values carry no
/// categorical proportion bar.
fn is_nested_or_binary(storage: &str) -> bool {
    let upper = storage.trim().to_ascii_uppercase();
    if upper.ends_with(']') {
        return true;
    }
    let base = upper.split('(').next().unwrap_or(&upper).trim();
    matches!(
        base,
        "BLOB" | "BYTEA" | "BIT" | "BITSTRING" | "STRUCT" | "MAP" | "LIST" | "UNION" | "ARRAY"
    )
}

/// Paint top-value, constant, or cardinality proportion bars in `plot` for a
/// populated non-numeric, non-temporal column, matching the Column Explorer's
/// visual vocabulary.
fn draw_category_bars(
    painter: &egui::Painter,
    plot: egui::Rect,
    facts: &ColumnFacts,
    kind: Option<ColumnKind>,
    frame: &ColumnHeaderFrame,
) -> Vec<CategoryBarDrawn> {
    let non_null = facts.rows.saturating_sub(facts.nulls);
    if facts.rows == 0
        || non_null == 0
        || plot.width() <= 0.0
        || is_nested_or_binary(&facts.storage)
        || (facts.distinct == 0 && facts.top_values.is_empty())
    {
        return Vec::new();
    }
    let shade = semantic(frame.mode.is_dark()).column_shading;
    let inks = ColumnInks::of(kind, frame.mode);
    let soft_fill = chrome::colour(top_share_remainder_fill(kind, frame.mode));
    let bar = egui::Rect::from_center_size(plot.center(), egui::vec2(plot.width(), RUG_HEIGHT));
    #[allow(clippy::cast_precision_loss)]
    let share = |n: u64, of: u64| -> f32 {
        if of == 0 {
            0.0
        } else {
            (n as f32 / of as f32).clamp(0.0, 1.0)
        }
    };
    let part = |from: f32, to: f32| {
        egui::Rect::from_min_max(
            egui::pos2(bar.left() + bar.width() * from, bar.top()),
            egui::pos2(bar.left() + bar.width() * to, bar.bottom()),
        )
    };
    let min_share = 1.0 / bar.width().max(1.0);
    let is_constant = facts.distinct == 1
        || (facts.top_values.len() == 1 && facts.top_values[0].count == non_null);
    if is_constant {
        let constant_val = facts
            .top_values
            .first()
            .map(|t| t.value.as_str())
            .or(facts.min.as_deref());
        let fill = if constant_val.is_some_and(is_known_sentinel) {
            chrome::colour(shade.sentinel_fill)
        } else {
            soft_fill
        };
        painter.rect_filled(bar, 0.0, fill);
        return vec![CategoryBarDrawn {
            rect: bar,
            fill,
            kind: CategoryBarKind::Constant,
        }];
    }
    if let Some(top) = facts
        .top_values
        .first()
        .filter(|t| t.count > 1 && t.count.saturating_mul(TOP_SHARE_FROM) >= facts.rows)
    {
        let lead = share(top.count, facts.rows).max(min_share);
        let kept = share(non_null, facts.rows).max(lead);
        let lead_fill = if is_known_sentinel(&top.value) {
            chrome::colour(shade.sentinel_fill)
        } else {
            chrome::colour(inks.bar)
        };
        let lead_rect = part(0.0, lead);
        painter.rect_filled(lead_rect, 0.0, lead_fill);
        let mut out = vec![CategoryBarDrawn {
            rect: lead_rect,
            fill: lead_fill,
            kind: CategoryBarKind::TopValue,
        }];
        if kept > lead {
            let rest_rect = part(lead, kept);
            painter.rect_filled(rest_rect, 0.0, soft_fill);
            out.push(CategoryBarDrawn {
                rect: rest_rect,
                fill: soft_fill,
                kind: CategoryBarKind::Remainder,
            });
        }
        return out;
    }
    painter.line_segment(
        [bar.left_bottom(), bar.right_bottom()],
        egui::Stroke::new(control::HAIRLINE, frame.separator),
    );
    let fill_share = share(facts.distinct.min(non_null), non_null).max(min_share);
    let fill_rect = part(0.0, fill_share);
    painter.rect_filled(fill_rect, 0.0, soft_fill);
    vec![CategoryBarDrawn {
        rect: fill_rect,
        fill: soft_fill,
        kind: CategoryBarKind::Cardinality,
    }]
}

/// Paint a 24-bin temporal distribution in `plot` using the column's bar ink
/// on a hairline baseline.
fn draw_temporal_bars(
    painter: &egui::Painter,
    plot: egui::Rect,
    bins: &[u64],
    ink: egui::Color32,
    frame: &ColumnHeaderFrame,
) -> Vec<egui::Rect> {
    let peak = bins.iter().copied().max().unwrap_or(0);
    if peak == 0 || plot.width() <= 0.0 || bins.is_empty() {
        return Vec::new();
    }
    let band = egui::Rect::from_center_size(
        plot.center(),
        egui::vec2(plot.width(), plot.height().min(RUG_HEIGHT)),
    );
    painter.line_segment(
        [band.left_bottom(), band.right_bottom()],
        egui::Stroke::new(control::HAIRLINE, frame.separator),
    );
    #[allow(clippy::cast_precision_loss)]
    let width = band.width() / bins.len() as f32;
    #[allow(clippy::cast_precision_loss)]
    let peak_f = peak as f32;
    let mut out = Vec::with_capacity(bins.len());
    for (i, &count) in bins.iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let left = (i as f32).mul_add(width, band.left());
        let h = if count == 0 {
            0.0
        } else {
            #[allow(clippy::cast_precision_loss)]
            let scaled = band.height() * (count as f32 / peak_f);
            scaled.max(1.0)
        };
        let rect = egui::Rect::from_min_max(
            egui::pos2(left, band.bottom() - h),
            egui::pos2((left + width - 0.5).max(left + 0.5), band.bottom()),
        );
        if count > 0 {
            painter.rect_filled(rect, 0.0, ink);
        }
        out.push(rect);
    }
    out
}

/// The bar distribution: one bar per distinct value where there are few
/// enough, and the binned branch otherwise. Returns one rect per bar, in the
/// order they were painted, an empty bin included as a bar of no height.
fn draw_bars(
    painter: &egui::Painter,
    plot: egui::Rect,
    moments: &ColumnMoments,
    bar_colour: egui::Color32,
) -> Vec<egui::Rect> {
    let bars = moments.bars();
    #[allow(clippy::cast_precision_loss)]
    let peak = bars.peak() as f32;
    let mut out = Vec::with_capacity(bars.len());
    match &bars {
        Bars::PerValue(values) => {
            #[allow(clippy::cast_precision_loss)]
            let width = (plot.width() / values.len().max(1) as f32).max(1.0);
            for (t, n) in values {
                #[allow(clippy::cast_precision_loss)]
                let height = plot.height() * (*n as f32 / peak);
                #[allow(clippy::cast_possible_truncation)]
                let left = (*t as f32).mul_add(plot.width() - width, plot.left());
                let rect = egui::Rect::from_min_max(
                    egui::pos2(left, plot.bottom() - height),
                    egui::pos2(left + (width - 0.5).max(0.5), plot.bottom()),
                );
                painter.rect_filled(rect, 0.0, bar_colour);
                out.push(rect);
            }
        }
        Bars::Binned(counts) => {
            #[allow(clippy::cast_precision_loss)]
            let width = plot.width() / counts.len().max(1) as f32;
            for (b, n) in counts.iter().enumerate() {
                #[allow(clippy::cast_precision_loss)]
                let height = plot.height() * (*n as f32 / peak);
                #[allow(clippy::cast_precision_loss)]
                let left = (b as f32).mul_add(width, plot.left());
                let rect = egui::Rect::from_min_max(
                    egui::pos2(left + 0.5, plot.bottom() - height),
                    egui::pos2((left + width - 0.5).max(left + 0.5), plot.bottom()),
                );
                painter.rect_filled(rect, 0.0, bar_colour);
                out.push(rect);
            }
        }
    }
    out
}

/// A rug as it was drawn: the rect it filled, and one alpha per pixel column in
/// the order they were painted — the empty ones recorded as zero.
///
/// What the crate-private `draw_rug_in` returns, so that a surface drawing a
/// rug beside the grid head's (the shelf's column list is one) records it
/// the way [`ColumnBandDrawn::rug`] and [`ColumnBandDrawn::rug_alphas`] do, and
/// a test compares the two off the drawing rather than off the values they
/// were drawn from.
#[derive(Clone, Debug, PartialEq)]
pub struct RugDrawn {
    /// The rug's rect.
    pub rect: egui::Rect,
    /// One alpha per rug column.
    pub alphas: Vec<f32>,
}

/// The rug a column of `moments` draws, inside `row`: the compact band's own
/// painter, geometry and ink, for the grid head and the shelf's column list
/// alike.
///
/// `row` is the whole row the rug sits in — [`RUG_ROW`] tall in the grid head,
/// [`spacing::ROW_DENSE`] tall in the Outline — and the rug is [`RUG_HEIGHT`]
/// tall and centred in it, the full width of it. `frame` is the compact
/// density's, from [`column_header_frame`], so the two surfaces take the rug's
/// ink and alpha from one place.
pub(crate) fn draw_rug_in(
    painter: &egui::Painter,
    row: egui::Rect,
    moments: &ColumnMoments,
    frame: &ColumnHeaderFrame,
) -> RugDrawn {
    draw_rug_in_colour(painter, row, moments, frame, frame.mark)
}

/// Same as [`draw_rug_in`], painting the rug's columns in `base_colour`
/// (the column kind's bar colour) at [`ColumnHeaderFrame::rug_alpha`].
pub(crate) fn draw_rug_in_colour(
    painter: &egui::Painter,
    row: egui::Rect,
    moments: &ColumnMoments,
    frame: &ColumnHeaderFrame,
    base_colour: Rgba,
) -> RugDrawn {
    let rect = egui::Rect::from_min_size(
        egui::pos2(row.left(), row.top() + (row.height() - RUG_HEIGHT) / 2.0),
        egui::vec2(row.width(), RUG_HEIGHT),
    );
    let alphas = draw_rug(painter, rect, moments, frame, base_colour);
    RugDrawn { rect, alphas }
}

/// The rug: one pixel column per point of the cell's width, each inked at the
/// alpha its share of the busiest bucket earns. Returns one alpha per column
/// painted, in order — the empty ones skipped, and recorded as zero so the
/// record's length is the rug's width rather than its density.
fn draw_rug(
    painter: &egui::Painter,
    rug: egui::Rect,
    moments: &ColumnMoments,
    frame: &ColumnHeaderFrame,
    base_colour: Rgba,
) -> Vec<f32> {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let columns = (rug.width().floor().max(1.0)) as usize;
    let counts = moments.rug(columns);
    #[allow(clippy::cast_precision_loss)]
    let peak = counts.iter().copied().max().unwrap_or(1).max(1) as f32;
    let mut alphas = Vec::with_capacity(counts.len());
    for (k, n) in counts.iter().enumerate() {
        if *n == 0 {
            alphas.push(0.0);
            continue;
        }
        #[allow(clippy::cast_precision_loss)]
        let share = *n as f32 / peak;
        let alpha = frame.rug_alpha(share);
        #[allow(clippy::cast_precision_loss)]
        let left = k as f32 + rug.left();
        let ink = chrome::colour(Rgba::new(
            base_colour.r,
            base_colour.g,
            base_colour.b,
            alpha,
        ));
        painter.rect_filled(
            egui::Rect::from_min_size(egui::pos2(left, rug.top()), egui::vec2(1.0, rug.height())),
            0.0,
            ink,
        );
        alphas.push(alpha);
    }
    alphas
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A context with a font system behind it, so a measurement here is the
    /// measurement the shell takes.
    fn painter() -> egui::Painter {
        let ctx = egui::Context::default();
        let _ = ctx.run_ui(egui::RawInput::default(), |_ui| {});
        egui::Painter::new(
            ctx,
            egui::LayerId::background(),
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 1000.0)),
        )
    }

    /// One column, with `distinct` distinct values and a name short enough
    /// that the name row cannot be what decides the width.
    fn facts(distinct: u64) -> ColumnFacts {
        ColumnFacts {
            column: "n".to_owned(),
            label: None,
            leaf: "BIGINT".to_owned(),
            storage: "BIGINT".to_owned(),
            tile: None,
            because: String::new(),
            paired: None,
            coordinate: false,
            rows: distinct,
            nulls: 0,
            invalid: 0,
            min: Some("0".to_owned()),
            max: Some("1".to_owned()),
            moments: Some(ColumnMoments {
                mean: 0.0,
                median: 0.0,
                upper_quartile: None,
                p5: None,
                lower_quartile: None,
                p95: None,
                skew: None,
                sd: None,
                distinct,
                min: 0.0,
                max: 1.0,
                distribution: brightfield_engine::Distribution::Bins(Vec::new()),
            }),
            distinct,
            distinct_approximate: false,
            top_values: Vec::new(),
            temporal: None,
            title: None,
            icon: None,
            representation: crate::representation::Representation::default(),
        }
    }

    /// One column of `storage` running from `min` to `max`.
    fn bounded(storage: &str, min: &str, max: &str) -> ColumnFacts {
        ColumnFacts {
            storage: storage.to_owned(),
            leaf: storage.to_owned(),
            min: Some(min.to_owned()),
            max: Some(max.to_owned()),
            ..facts(10)
        }
    }

    fn width(painter: &egui::Painter, text: &str) -> f32 {
        painter
            .layout_no_wrap(text.to_owned(), detail_font(), egui::Color32::PLACEHOLDER)
            .size()
            .x
    }

    /// **A column claims the width to print both bounds whole, a clear gap
    /// apart.** Longitude's `-124.35` and `-114.31` fit the compact floor two
    /// points apart and read as one string there; the claim is what keeps the
    /// wider gap from eliding either.
    #[test]
    fn the_width_a_column_claims_keeps_both_bounds_whole_and_apart() {
        let painter = painter();
        let compact = column_header_frame(GridDensity::Compact, Mode::Light);
        // What the constants' doc comments say of them, measured.
        assert!(RANGE_ROW_GAP > width(&painter, "0"));
        let fifteen = width(&painter, "123456789012345");
        assert!(2.0f32.mul_add(fifteen, RANGE_ROW_GAP) <= RANGE_CLAIM_MAX);
        for (storage, min, max) in [
            ("DOUBLE", "-124.35", "-114.31"),
            ("DOUBLE", "-1234567.5", "9876543.25"),
            ("DATE", "2024-01-01", "2024-12-30"),
        ] {
            let facts = bounded(storage, min, max);
            let (lo, hi) = range_bounds(&facts).expect("a range");
            let wanted = width(&painter, &lo) + RANGE_ROW_GAP + width(&painter, &hi);
            let claimed = band_content_width(&painter, &facts, &compact) - 2.0 * INSET_X;
            assert!(
                claimed >= wanted,
                "{lo:?} and {hi:?} need {wanted} points with the gap between \
                 them and the column claims {claimed}"
            );
        }
    }

    /// **Drawn in the column it claims, the two bounds stand the range row's
    /// gap apart and neither is elided.**
    #[test]
    fn the_range_rows_bounds_are_drawn_whole_and_a_gap_apart() {
        let painter = painter();
        for density in [GridDensity::Compact, GridDensity::Full] {
            let frame = column_header_frame(density, Mode::Light);
            let facts = bounded("DOUBLE", "-124.35", "-114.31");
            let w = band_content_width(&painter, &facts, &frame).max(frame.floor());
            let cell = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, frame.extent()));
            let drawn = draw_column_band(&painter, cell, 0, &facts, 0, &frame);
            let (lo, hi) = drawn.range_rects.expect("a range was drawn");
            assert!(
                hi.left() - lo.right() >= RANGE_ROW_GAP - 0.01,
                "{density:?}: the bounds stand {} points apart, under the \
                 row's gap of {RANGE_ROW_GAP}",
                hi.left() - lo.right()
            );
            assert!(
                lo.width() >= width(&painter, "-124.35") - 0.01,
                "{density:?}: the lower bound was elided to {} points",
                lo.width()
            );
        }
    }

    /// **A timestamp column's bounds print at the resolution their span
    /// fits.** A year of stamps printed whole is two 26-character strings in
    /// one row, which overprinted on the earthquakes file's `time` column.
    #[test]
    fn a_timestamp_range_prints_at_the_resolution_its_span_fits() {
        let year = bounded(
            "TIMESTAMP WITH TIME ZONE",
            "2024-01-01 00:01:02.123+00",
            "2024-12-30 23:56:29.977+00",
        );
        assert_eq!(
            range_bounds(&year),
            Some(("2024-01-01".to_owned(), "2024-12-30".to_owned()))
        );
        let afternoon = bounded("TIMESTAMP", "2024-03-01 12:00:05", "2024-03-01 18:30:59");
        assert_eq!(
            range_bounds(&afternoon),
            Some(("2024-03-01 12:00".to_owned(), "2024-03-01 18:30".to_owned()))
        );
        let minute = bounded("TIMESTAMP", "2024-03-01 12:00:05", "2024-03-01 12:00:59");
        assert_eq!(
            range_bounds(&minute),
            Some((
                "2024-03-01 12:00:05".to_owned(),
                "2024-03-01 12:00:59".to_owned()
            ))
        );
        // A number keeps the rule it had.
        assert_eq!(
            range_bounds(&bounded("DOUBLE", "-124.3456", "-114.31")),
            Some(("-124.35".to_owned(), "-114.31".to_owned()))
        );
    }

    /// **A narrowed band keeps the table's invalid rate**: the whole table's
    /// count measured against a filter's few rows would read as none valid.
    #[test]
    fn narrowed_carries_the_invalid_rate_to_the_kept_rows() {
        let mut column = facts(16_640);
        column.invalid = 832;
        let band = ColumnBandFacts::new(&[column]);
        let profile = |non_null| brightfield_engine::ColumnProfile {
            name: "n".to_owned(),
            type_name: "BIGINT".to_owned(),
            non_null,
            nulls: 0,
            distinct: non_null,
            min: None,
            max: None,
            semantic: brightfield_engine::SemanticType::NotAsked,
            moments: None,
            temporal: None,
            top: None,
            example: None,
            distinct_approximate: false,
            top_values: Vec::new(),
        };
        let narrowed = band.narrowed(&[profile(800)]);
        let kept = narrowed.by_name.get("n").expect("the column");
        assert_eq!((kept.rows, kept.invalid), (800, 40));
        let few = band.narrowed(&[profile(3)]);
        assert_eq!(few.by_name.get("n").expect("the column").invalid, 1);
        let none = band.narrowed(&[profile(0)]);
        assert_eq!(none.by_name.get("n").expect("the column").invalid, 0);
    }

    /// **Over stored values the band names a column without its unit**, and
    /// claims only the width that bare name needs; over formatted ones it
    /// names the unit, as the grid's plain header does.
    #[test]
    fn over_stored_values_the_band_names_the_column_without_its_unit() {
        let painter = painter();
        let mut facts = facts(10);
        facts.column = "revenue".to_owned();
        facts.representation.symbol = Some("£".to_owned());
        let formatted = column_header_frame(GridDensity::Compact, Mode::Light);
        let mut stored = formatted.clone();
        stored.stored = true;
        assert_eq!(formatted.name_of(&facts), "revenue · £");
        assert_eq!(stored.name_of(&facts), "revenue");
        assert!(
            band_content_width(&painter, &facts, &stored)
                < band_content_width(&painter, &facts, &formatted),
            "the band claims the unit's width over stored values"
        );
    }

    /// **The band's count is the share of rows holding a valid value**, and
    /// the values that fail the column's type take the invalid segment.
    ///
    /// 100 rows, 10 of them null and 18 failing the type: 72% valid, with
    /// the band's three segments in proportion and no `missing` or `nulls`
    /// text left anywhere in the record.
    #[test]
    fn the_band_states_the_valid_share_and_draws_the_invalid_values() {
        let painter = painter();
        let frame = column_header_frame(GridDensity::Full, Mode::Light);
        let mut facts = facts(100);
        facts.nulls = 10;
        facts.invalid = 18;
        let cell = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(220.0, frame.extent()));
        let drawn = draw_column_band(&painter, cell, 0, &facts, 0, &frame);

        assert_eq!(drawn.count_text, "72% valid");
        assert_eq!((drawn.valid, drawn.invalid, drawn.missing), (72, 18, 10));
        let [valid, invalid, missing] = drawn.segments;
        let width = drawn.validity.width();
        for (segment, share) in [(valid, 0.72), (invalid, 0.18), (missing, 0.10)] {
            assert!(
                (segment.width() - width * share).abs() < 1.0,
                "a segment of {} points where {share} of {width} is due",
                segment.width()
            );
        }
        let stats = drawn.stats.expect("a numeric column states its statistics");
        assert!(
            ![
                &stats.mean_text,
                &stats.median_text,
                &stats.sd_text,
                &stats.distinct_text
            ]
            .iter()
            .any(|t| t.contains("null") || t.contains("missing")),
            "the statistics still name the nulls: {stats:?}"
        );
    }

    /// **The width a column claims covers the distinct row it draws.**
    ///
    /// The compact band states the distinct count on a row of its own, and
    /// that row is a lone left-aligned label: the two-ended rows elide when
    /// the column is narrow and this one just keeps going into the column
    /// beside it. So the count has to be in the width claim, and it was not —
    /// `1,234,567 distinct` needs 97 points against the 80 of content a column
    /// at the compact floor has.
    ///
    /// Driven through the width function rather than through a frame, because
    /// reaching a seven-figure count in a frame means a fixture with a million
    /// rows in it.
    #[test]
    fn the_width_a_column_claims_covers_its_distinct_row() {
        let painter = painter();
        let compact = column_header_frame(GridDensity::Compact, Mode::Light);
        let facts = facts(1_234_567);
        let text = format!("{} distinct", thousands(1_234_567));
        let wanted = painter
            .layout_no_wrap(text.clone(), detail_font(), egui::Color32::PLACEHOLDER)
            .size()
            .x;

        // The case has to be one the floor does not already cover, or this
        // test passes on a width nothing claimed.
        assert!(
            2.0f32.mul_add(INSET_X, wanted) > compact.floor(),
            "{text:?} lays out at {wanted} points, which fits inside the \
             compact floor of {} — this test is not driving a column the \
             claim has to widen",
            compact.floor()
        );

        let claimed = band_content_width(&painter, &facts, &compact);
        assert!(
            claimed - 2.0 * INSET_X >= wanted,
            "the column claims {claimed} points, which leaves {} of content \
             for a distinct row that needs {wanted}",
            claimed - 2.0 * INSET_X,
        );

        // …and the full density does not pay for it, because there the count
        // is a clause of a caption row that elides.
        let full = column_header_frame(GridDensity::Full, Mode::Light);
        assert!(
            band_content_width(&painter, &facts, &full) < claimed,
            "the full density claimed as much width for the distinct count as \
             the compact one, where it has no row of its own"
        );
    }

    /// **The two extents are the rows the density stacks**, added up here.
    ///
    /// The ratified frames hard-code 57 and 127. This file adds its rows up
    /// and reaches 83 and 127 — the full density still agrees with its frame,
    /// and the compact one deliberately does not: it gained its own
    /// distinct-count row and its own type row after the frames were drawn,
    /// and 57 + 13 (`DISTINCT_ROW`) + 13 (`TYPES_ROW`) is 83. The assertion is
    /// what makes a row changing height a change this reports rather than one
    /// it absorbs.
    #[test]
    fn the_band_extents_are_the_sums_of_the_rows_each_density_stacks() {
        let compact = column_header_frame(GridDensity::Compact, Mode::Light);
        let full = column_header_frame(GridDensity::Full, Mode::Light);
        assert!(
            (compact.extent() - 83.0).abs() < f32::EPSILON,
            "the compact band is {} points, where the rows this file stacks \
             come to 83",
            compact.extent()
        );
        assert!(
            (full.extent() - 127.0).abs() < f32::EPSILON,
            "the full band is {} points, and the ratified frame is 127",
            full.extent()
        );
        // What the full density adds over the compact one: the bar chart over
        // the rug, two more points of range row, and three caption rows — less
        // the one row the compact density has that the full density does not,
        // its own solo distinct-count row. Both stack the type row.
        #[allow(clippy::cast_precision_loss)]
        let added = (DISTRIBUTION_ROW - RUG_ROW)
            + (RANGE_ROW_FULL - RANGE_ROW_COMPACT)
            + CAPTION_ROWS as f32 * CAPTION_ROW
            - DISTINCT_ROW;
        assert!(
            (full.extent() - compact.extent() - added).abs() < f32::EPSILON,
            "full {} less compact {} is not the {added} points the contract adds",
            full.extent(),
            compact.extent()
        );
    }

    /// **The invalid segment is declared and drawn, at whatever width its
    /// count gives it.**
    ///
    /// Nothing in this build reports a per-column invalid count, so the band a
    /// reader sees has a zero-width invalid segment — and a test that only ever
    /// passed zero would leave the segment's arithmetic unexercised, which is
    /// how a declared-but-dead branch ships. This drives the arithmetic
    /// directly at both.
    #[test]
    fn the_validity_bands_three_segments_abut_and_span_the_band() {
        let band = egui::Rect::from_min_size(egui::pos2(10.0, 4.0), egui::vec2(100.0, 3.0));

        let none = validity_segments(band, 240, 0, 0);
        assert!(
            (none[0].width() - 100.0).abs() < 1e-3,
            "240 valid rows and nothing else fill the band: {none:?}"
        );
        assert!(
            none[1].width().abs() < 1e-3 && none[2].width().abs() < 1e-3,
            "no invalid and no missing rows draw no width: {none:?}"
        );

        let mixed = validity_segments(band, 50, 25, 25);
        assert!((mixed[0].width() - 50.0).abs() < 1e-3, "{mixed:?}");
        assert!((mixed[1].width() - 25.0).abs() < 1e-3, "{mixed:?}");
        assert!((mixed[2].width() - 25.0).abs() < 1e-3, "{mixed:?}");
        assert!(
            (mixed[0].right() - mixed[1].left()).abs() < 1e-3
                && (mixed[1].right() - mixed[2].left()).abs() < 1e-3,
            "the segments do not abut: {mixed:?}"
        );
        assert!(
            (mixed[2].right() - band.right()).abs() < 1e-3,
            "the segments do not reach the band's end: {mixed:?}"
        );

        let empty = validity_segments(band, 0, 0, 0);
        assert!(
            (empty[0].width() - 100.0).abs() < 1e-3,
            "a table with no rows is not a table that is all missing: {empty:?}"
        );
    }

    /// The rug's alpha is the square root of a share, floored so a single row
    /// is visible and capped at opaque.
    #[test]
    fn a_rug_columns_alpha_is_the_square_root_of_its_share() {
        let frame = column_header_frame(GridDensity::Compact, Mode::Light);
        assert!((frame.rug_alpha(1.0) - 1.0).abs() < 1e-6);
        assert!((frame.rug_alpha(0.25) - 0.5).abs() < 1e-6);
        assert!(
            (frame.rug_alpha(0.001) - RUG_ALPHA_FLOOR).abs() < 1e-6,
            "a share under the floor is drawn at the floor, not invisibly"
        );
    }

    /// The statistic format: two decimals below a thousand, separated digits
    /// above it, an exponent at the extremes, an em dash for a non-number.
    #[test]
    fn a_statistic_is_formatted_by_its_magnitude() {
        assert_eq!(format_statistic(3.870_671), "3.87");
        assert_eq!(format_statistic(1_425.476_744), "1,425");
        assert_eq!(format_statistic(-12.5), "-12.50");
        assert_eq!(format_statistic(0.0), "0.00");
        assert_eq!(format_statistic(f64::NAN), "\u{2014}");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }

    /// A value in the range or a cell: the statistic's two places, digits
    /// alone for a whole number, and a bound the engine wrote for a date or
    /// an integer column passed through as written.
    #[test]
    fn a_value_reads_at_two_places_and_a_whole_one_as_digits() {
        assert_eq!(format_value(34.066_666_666_666_67), "34.07");
        assert_eq!(format_value(0.375), "0.38");
        assert_eq!(format_value(10.0), "10");
        assert_eq!(format_value(-0.0), "0");
        assert_eq!(
            format_value(9.999),
            "10.00",
            "rounding to whole is not whole"
        );
        assert_eq!(format_value(1_160.0), "1,160");

        assert_eq!(format_bound("DOUBLE", "34.06666666666667"), "34.07");
        assert_eq!(format_bound("DOUBLE", "52.0"), "52");
        assert_eq!(format_bound("DECIMAL(18,4)", "12.3456"), "12.35");
        assert_eq!(format_bound("DATE", "2026-02-07"), "2026-02-07");
        assert_eq!(format_bound("BIGINT", "2024"), "2024");
        assert_eq!(format_bound("DOUBLE", "nan"), "nan");
    }

    /// Two storage types on one table take two tints, and a column of the same
    /// type as the first takes the first's.
    #[test]
    fn a_storage_type_takes_one_tint_across_the_table() {
        let facts = |name: &str, storage: &str| ColumnFacts {
            column: name.to_string(),
            label: None,
            leaf: storage.to_string(),
            storage: storage.to_string(),
            tile: None,
            because: String::new(),
            paired: None,
            coordinate: false,
            rows: 0,
            nulls: 0,
            invalid: 0,
            min: None,
            max: None,
            moments: None,
            distinct: 0,
            distinct_approximate: false,
            top_values: Vec::new(),
            temporal: None,
            title: None,
            icon: None,
            representation: crate::representation::Representation::default(),
        };
        let columns = vec![
            facts("a", "DOUBLE"),
            facts("b", "BIGINT"),
            facts("c", "DOUBLE"),
        ];
        let band = ColumnBandFacts::new(&columns);
        let index = |n: &str| band.tint_index(band.get(n).expect("declared"));
        assert_eq!(index("a"), 0, "the leftmost column's type is tint 0");
        assert_eq!(index("b"), 1, "a second storage type is a second tint");
        assert_eq!(index("c"), 0, "the same type is the same tint");
        let frame = column_header_frame(GridDensity::Compact, Mode::Light);
        assert_ne!(
            frame.tint(0),
            frame.tint(1),
            "two storage types that read as one tint say the table is uniform \
             when it is not"
        );
    }

    /// A storage tint is its hue at the strength the design system names for
    /// the mode.
    ///
    /// The hue comes from the design system's palette and the strength from its
    /// two alpha constants, both stated here and neither read back from the
    /// frame, so a header that draws a tint at any other strength fails.
    #[test]
    fn a_storage_tint_is_the_design_systems_strength_of_its_hue() {
        for mode in [Mode::Light, Mode::Dark] {
            let (palette, alpha) = if mode.is_dark() {
                (viz::CATEGORICAL_DARK, viz::CHROME_TINT_ALPHA_DARK)
            } else {
                (viz::CATEGORICAL_LIGHT, viz::CHROME_TINT_ALPHA_LIGHT)
            };
            let frame = column_header_frame(GridDensity::Compact, mode);
            assert!(
                frame.tints.len() <= palette.len(),
                "{mode:?}: the header draws {} tints from a palette of {}",
                frame.tints.len(),
                palette.len()
            );
            for (index, hue) in palette.iter().take(frame.tints.len()).enumerate() {
                assert_eq!(
                    frame.tint(index),
                    chrome::colour(hue.with_alpha_u8(alpha)),
                    "{mode:?}: tint {index} is not its hue at the design \
                     system's strength"
                );
            }
        }
    }

    #[test]
    fn band_paints_finetype_glyph_from_catalogue_coordinate_and_storage() {
        let painter = painter();
        let frame = column_header_frame(GridDensity::Compact, Mode::Light);
        let cell = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(220.0, frame.extent()));

        let mut email = facts(12);
        email.column = "email".to_owned();
        email.label = Some("identity.person.email".to_owned());
        email.leaf = "email".to_owned();
        email.storage = "VARCHAR".to_owned();
        email.title = Some("Email Address".to_owned());
        email.icon = Some("mail".to_owned());
        email.moments = None;

        let drawn_email = draw_column_band(&painter, cell, 0, &email, 0, &frame);
        assert_eq!(drawn_email.glyph, "mail");
        assert_eq!(drawn_email.icon, None);
        assert!(
            drawn_email.parts.name.left() >= INSET_X + control::ICON_XS + spacing::SPACE_3 - 0.5
        );

        let mut paired_email = email.clone();
        paired_email.coordinate = true;
        let drawn_coord = draw_column_band(&painter, cell, 1, &paired_email, 0, &frame);
        assert_eq!(drawn_coord.glyph, "current-location");

        let mut unlabelled = facts(5);
        unlabelled.column = "note".to_owned();
        unlabelled.storage = "VARCHAR".to_owned();
        unlabelled.moments = None;
        let drawn_text = draw_column_band(&painter, cell, 2, &unlabelled, 0, &frame);
        assert_eq!(drawn_text.glyph, "letter-case");
    }

    #[test]
    fn band_clamps_distinct_count_to_non_null_rows() {
        let painter = painter();
        let mut column = facts(120);
        column.rows = 100;
        column.nulls = 10;

        let compact = column_header_frame(GridDensity::Compact, Mode::Light);
        let compact_cell =
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(220.0, compact.extent()));
        let drawn_compact = draw_column_band(&painter, compact_cell, 0, &column, 0, &compact);
        assert_eq!(drawn_compact.distinct, Some(90));
        assert_eq!(drawn_compact.distinct_text.as_deref(), Some("90 distinct"));

        let full = column_header_frame(GridDensity::Full, Mode::Light);
        let full_cell =
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(220.0, full.extent()));
        let drawn_full = draw_column_band(&painter, full_cell, 0, &column, 0, &full);
        let stats = drawn_full.stats.expect("full density draws stats");
        assert_eq!(stats.distinct, 90);
        assert_eq!(stats.distinct_text, "90 distinct");
    }
}
