//! The dashboard a table gets when nobody wrote a spec for it: **one tile per
//! column, each chosen from what that column means**, laid out, and handed over
//! as a spec the reader can open.
//!
//! # Why per column, and not one picture for the table
//!
//! [`crate::chart_kinds::registry`] can answer *"which of my kinds does this
//! whole table fill"*, and the open-a-data-file route used to take the first
//! answer: one chart, over whichever columns that kind's slots swallowed, and
//! silence about every other column in the file. A table of eleven columns
//! opened as a picture of one of them.
//!
//! So the question asked here is the other one: for **each** column, which
//! kinds' *required* slots can that single column fill? That is not the same
//! question and the difference is not cosmetic — `count-grid` requires two
//! categorical slots, and a chooser that reused whole-table applicability would
//! answer "count-grid" for a table of names and then have nothing to say about
//! the third column onwards. [`Dashboard::of`] therefore selects over the kinds
//! a lone column can fill ([`single_column_kinds`]), in the registry's own
//! declaration order, which is where the preference between two applicable
//! kinds is stated.
//!
//! # What decides the tile
//!
//! **The column's semantic type first, its storage type second.** A
//! [`ColumnProfile`] carries a [`SemanticType`] — what the column *means*, as
//! opposed to what DuckDB stored it as — and that is the input that makes this
//! generator different from one switching on a database type. A `BIGINT` of
//! central index keys and a `BIGINT` of currency amounts are the same column to
//! DuckDB and are not the same column to a reader: binning the first produces a
//! histogram of an accession sequence, which is a true picture of nothing.
//!
//! The rule is [`role_of_label`] — one `match` over the label's namespace and
//! family, with the leaf exceptions written out. It answers one of three
//! things, and a label it has no rule for answers nothing at all and leaves the
//! storage type in charge:
//!
//! | role | what it means | what the column gets |
//! |---|---|---|
//! | [`ColumnRole::Measure`] | a measured quantity | binned, if the storage type can be binned |
//! | [`ColumnRole::Category`] | a member of a set | ranked, if it is narrow enough to read |
//! | [`ColumnRole::Neither`] | a value that *names* a thing | no tile at all |
//!
//! [`SemanticType::Unusable`] — a label whose own values contradict it — is
//! deliberately **not** trusted: it falls back to the storage type, because a
//! column labelled an email address whose values are not email addresses is a
//! column nobody has classified.
//!
//! # What is skipped, and why that is a feature
//!
//! A tile drawn badly is worse than a tile not drawn. Five things earn an
//! omission, each recorded with its reason on [`Dashboard::omitted`] and
//! written into the emitted spec as a comment: a column holding one distinct
//! value (its histogram is one bar and its ranking one row), a column holding
//! no values at all, a column whose meaning is to identify rather than to
//! describe, an integer column that numbers the rows (a row id: its histogram
//! is a flat block, and its label says only that it is an integer), and a
//! column no kind in this build can draw — which is where a
//! free-text column too wide to read as a category lands, by way of
//! [`crate::chart_kinds::fields_of`]'s own ceiling.
//!
//! **A temporal column is not one of them.** That ceiling bounds how many
//! categories a reader can tell apart, and applying it to a lone column refused
//! a tile to any date past two months of daily readings — the commonest column
//! in a data file, told there was no chart in this build that fits it. A `DATE`
//! now takes [`crate::chart_kinds::COUNTS_OVER_TIME`] at any width, and the
//! ceiling is applied where it was argued for: to categories.
//!
//! A `TIMESTAMP` takes the same kind by a longer road, because it has no band
//! to stand on and a `barY` bound to one draws nothing — the test that measures
//! that is `a_timestamp_band_puts_no_ink_on_the_page`, in
//! [`crate::chart_kinds`]. [`crate::resample`] chooses the calendar step its
//! own span asks for, [`Dashboard::to_spec`] declares a bucket column at that
//! step beside the file's own, and the tile is drawn over that. The step is
//! written into the tile's comment, so the reader holding the spec can see it
//! was counted by the day rather than the hour.
//!
//! # A long-tailed measure opens on a log axis
//!
//! A histogram cut into equal widths over a column with a long right tail puts
//! nearly every row in its first bins and says little about them. So a
//! histogram tile opens on `xScale: log`, which cuts its bins at equal ratios,
//! when the column's skew is past 3, its minimum is above zero and its maximum
//! is at least ten times that. The first two are
//! [`crate::grid_scale::resolve`]'s `auto` rule, the one a column card draws
//! by. A column reaching zero or below stays linear, since a log axis would
//! leave those rows out, and so does one spanning less than a decade, over
//! which a log axis can hold no tick. The tile's comment says when the rule
//! chose the axis.
//!
//! # One selection, every tile
//!
//! Every tile drives and reads one `select: crossfilter` param named
//! [`SELECTION`], so a brush on any tile reaches every other tile's query. How
//! it reaches them is the receiving kind's business rather than this module's:
//! a histogram consumes through `filterBy:` and narrows, while a ranked-bars
//! module consumes through `select: highlight` and keeps its total behind the
//! subset — see [`crate::ranked_bars`], whose header says what a `filterBy:`
//! there would cost.
//!
//! # Why the tile forms live here and not on the kinds
//!
//! A [`ChartKind`]'s builder emits a **self-contained top-level document
//! fragment** over one table — that is the contract [`crate::chart_kinds`]
//! states, and it is what the chart pane's module route rebuilds. A tile is a
//! different thing: an entry in a concat list, at an indent, sharing one
//! declared selection with its siblings.
//!
//! [`crate::ranked_bars::RankedCategoryBars::plot_yaml`] is the tile form of
//! its kind and is used here verbatim. The other kinds have no such method, so
//! their tile form is the private `tile_form` below — keyed by kind id, and
//! `every_kind_one_column_can_fill_has_a_tile_form` is what stops a kind added
//! later from being silently skipped.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::OnceLock;

use brightfield_engine::{ColumnProfile, SemanticType};
use brightfield_protocol::display::FinetypeDisplays;
use brightfield_protocol::silver::FinetypeTransforms;
use brightfield_spec::layout::ScaleType;
use brightfield_workbench::registry::{ChartKind, ChartKindId, Field, FieldType};

use crate::chart_kinds;
use crate::column_record::FieldRecord;
use crate::data_file::{file_label, SOURCE};
use crate::grid_scale::{self, GridScale};
use crate::ranked_bars::RankedCategoryBars;
use crate::representation::{representation_of, Representation, Scale};
use crate::resample::{self, Step};

/// One tile's width in logical points.
///
/// The plots flex — [`brightfield_spec::layout`] distributes a concat's offered
/// box across its items in proportion to their declared sizes — so this is a
/// weight and an aspect ratio rather than a pixel count the reader is stuck
/// with. It is [`RankedCategoryBars`]'s own default, so a dashboard of one
/// ranking is the size that module already ships at.
pub const TILE_WIDTH: u32 = 360;
/// One tile's height in logical points. See [`TILE_WIDTH`].
pub const TILE_HEIGHT: u32 = 300;

/// How many tiles stand in a row before the next row starts.
///
/// A legibility judgement, not a measured one: three 360-point tiles is a
/// 1080-point row, which is the width a laptop panel gives a docked pane
/// without the reflow squeezing each tile below the width its axis labels
/// need.
///
/// The one-tile fallback in [`Dashboard::to_spec`] is what still reads it,
/// now that a dashboard of two tiles or more is a hero beside a column — see
/// [`HERO_WIDTH`], and `a_single_tile_dashboard_is_not_a_pane_group` for the
/// case that still comes through here.
pub const TILES_PER_ROW: usize = 3;

// ---------------------------------------------------------------------------
// The hero and the column beside it
// ---------------------------------------------------------------------------

/// The share of the canvas the hero takes, as a fraction of the width.
///
/// The declared widths below are this ratio written as two weights, because
/// [`brightfield_spec::layout`] shares a constrained `hconcat`'s residual out
/// in proportion to its items' intrinsic sizes. Stated as a number as well so
/// the ratio has a name: `the_hero_takes_the_larger_share_of_the_page` lays
/// the emitted spec out and reads the hero's width back as a fraction of what
/// the gutter leaves, so a weight that stopped agreeing with this number
/// reddens there.
///
/// **It is the emitted source's proportion and no longer the canvas's.** The
/// shell draws the hero and the grid at
/// [`crate::window::EVEN_CANVAS_SPLIT`], writing the hero's own pane width
/// onto the live spec through
/// [`crate::app::ChartDoc::set_page_widths`] as it lays each frame out, so
/// what is here is what a reader opening the generated `.bf` sees and what an
/// unconstrained layout is sized from.
pub const HERO_SHARE: f32 = 0.62;

/// The hero plot's declared width in logical points — [`HERO_SHARE`] of a
/// thousand, so the pair of weights below reads as the ratio it is.
pub const HERO_WIDTH: u32 = 620;

/// The hero plot's declared height. Only the *unconstrained* layout reads it —
/// the size the window is first derived from — because a constrained `hconcat`
/// stretches its items to the box it was offered.
pub const HERO_HEIGHT: u32 = 620;

/// One stacked tile's declared width — the remainder of [`HERO_WIDTH`]'s
/// thousand.
pub const COLUMN_TILE_WIDTH: u32 = 380;

/// One stacked tile's declared height, unconstrained.
///
/// Small deliberately: it is the *weight* the column's tiles share their box
/// out by (all equal, so the split is even) and it is what a window derived
/// from an unconstrained layout is sized around. At [`TILE_HEIGHT`] a file of
/// nine columns would ask for a two-thousand-point window.
pub const COLUMN_TILE_HEIGHT: u32 = 100;

/// The gutter between the hero and the column, in logical points, written into
/// the emitted spec as an `hspace`.
///
/// **It is a chrome measurement, and that is deliberate.** The emitted source
/// is a hero beside a column, and a reader who renders that source on its own
/// gets no panes to separate the two — so the gutter carries what the shell's
/// own chrome would have put between them: the inset each of two panes takes
/// out of its rect at both sides, and the pane gap they stand apart, at the
/// ratio the two weights declare.
///
/// ```text
/// gutter = (2 · HERO_SHARE · pane_content_inset + pane_gap) / (1 − HERO_SHARE)
/// ```
///
/// `the_gutter_carries_what_two_pane_frames_would_have` derives it from the
/// chrome and reddens if either moves.
///
/// The shell subtracts it again on the way in: the canvas offers the page a
/// box of *hero + gutter + tile* and declares the two widths it wants, so the
/// `hspace` comes off the residual before the split rather than out of either
/// pane.
pub const HERO_GUTTER: u32 = 42;

/// The spacer under the hero, as the emitted spec declares it: **zero**.
///
/// The hero stands under a `vspace` in the first item of the root `hconcat`.
/// An `hconcat` offers each item that flexes its whole height, and a spacer
/// does not flex, so a spacer of zero leaves the hero the page's whole height.
pub const HERO_BOUND: u32 = 0;

/// The crossfilter param every tile drives and reads.
///
/// One name for the whole dashboard, declared once under `params:`. An
/// undeclared selection is an `intersect`, under which a brushed tile filters
/// itself, so the declaration is not decoration.
pub const SELECTION: &str = "sel";

/// The label whose column draws as counts per year in time order, whatever the category ceiling
/// says: a year is a member of an ordered set, and ranking the busiest ten loses the series.
pub const YEAR_LABEL: &str = "datetime.component.year";

/// The longest run of years, first to last, a year tile writes as its x domain. A longer run is
/// left to the data: at a column tile's width, 120 slots is about the narrowest a year's bar can
/// be and still be seen, and a run past it is a series where a missing year is a gap too thin to
/// read.
pub const YEAR_RUN_CEILING: i64 = 120;

// ---------------------------------------------------------------------------
// What a column is for
// ---------------------------------------------------------------------------

/// What a column is *for*, as far as choosing a picture goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnRole {
    /// A measured quantity: it has a distribution worth binning.
    Measure,
    /// A member of a set: it has a ranking worth counting.
    Category,
    /// Neither — a value whose job is to *identify* a thing (an LEI, a hash, a
    /// URL, an email address) or to hold a document (a JSON blob, a delimited
    /// list). Counting it counts rows, and binning it bins an accession
    /// sequence; both are true pictures of nothing.
    Neither,
}

/// The role a semantic label implies, or `None` for a label this build has no
/// rule for.
///
/// Read on the label's **namespace and family** — its first two dotted
/// segments — with the leaves that disagree with their family written out.
///
/// The families, and why each falls where it does:
///
/// - **`identity`** identifies people and things, so it draws nothing — except
///   a person's height and weight, which are measurements, and the small closed
///   sets (gender, blood type), which are categories.
/// - **`finance`** splits: a currency `amount` and a `rate` are measures, a
///   currency code is a category, and every security, bank and payment
///   identifier draws nothing.
/// - **`geography`** is categorical — a country, a region, a city, a postal
///   code — except a latitude and a longitude, which are measures, and the
///   packed coordinate encodings (geohash, MGRS, WKT), which identify a place
///   rather than describing one.
/// - **`datetime`** is categorical: a period is a member of a set, and the bin
///   arithmetic cannot take a logarithm of an interval. Where the column is
///   *stored* as a date, `field_as` keeps the temporal field its type offers
///   instead, so the set's order survives — see that function.
/// - **`representation`** is where the numbers live: `numeric` and a file size
///   are measures; booleans, ordinals, file extensions and mime types are
///   categories; an identifier, a colour literal, a chemical or biological
///   sequence and free prose are none of it. A single `word` or an entity name
///   is a category.
/// - **`technology`** identifies: hosts, URLs, hashes, tokens, paths. The three
///   closed sets it carries — an HTTP method, a top-level domain, a locale —
///   are categories.
/// - **`container`** holds a document per cell, so it draws nothing.
#[must_use]
pub fn role_of_label(label: &str) -> Option<ColumnRole> {
    let mut parts = label.split('.');
    let namespace = parts.next()?;
    let family = parts.next()?;
    let leaf = parts.next().unwrap_or_default();
    Some(match (namespace, family, leaf) {
        ("identity", "person", "height" | "weight") => ColumnRole::Measure,
        ("identity", "person", "gender" | "gender_code" | "blood_type") => ColumnRole::Category,
        ("identity", _, _) => ColumnRole::Neither,

        ("finance", "currency", leaf) if leaf.starts_with("amount") => ColumnRole::Measure,
        ("finance", "currency", _) => ColumnRole::Category,
        ("finance", "rate", _) => ColumnRole::Measure,
        ("finance", _, _) => ColumnRole::Neither,

        ("geography", "coordinate", "latitude" | "longitude") => ColumnRole::Measure,
        ("geography", "coordinate" | "format" | "index", _) => ColumnRole::Neither,
        ("geography", _, _) => ColumnRole::Category,

        ("datetime", _, _) => ColumnRole::Category,

        ("representation", "numeric", _) => ColumnRole::Measure,
        ("representation", "file", "file_size") => ColumnRole::Measure,
        ("representation", "file", _) => ColumnRole::Category,
        ("representation", "boolean" | "discrete", _) => ColumnRole::Category,
        ("representation", "scientific", "measurement_unit") => ColumnRole::Category,
        ("representation", "text", "word" | "entity_name") => ColumnRole::Category,
        ("representation", _, _) => ColumnRole::Neither,

        ("technology", "internet", "http_method" | "top_level_domain") => ColumnRole::Category,
        ("technology", "code", "locale_code") => ColumnRole::Category,
        ("technology", _, _) => ColumnRole::Neither,

        ("container", _, _) => ColumnRole::Neither,

        _ => return None,
    })
}

/// The role a profiled column's semantic type implies, and the label it came
/// from.
///
/// `None` for a label that is not trusted: nobody was asked, the source could
/// not answer, it answered *unlabelled* — and [`SemanticType::Unusable`],
/// where a label came back and the column's own values contradict it. The
/// last is the one worth stating: a label the values fail is not weak
/// evidence about the column, it is evidence about the classifier, so the
/// storage type takes the decision back.
#[must_use]
pub fn role_of(semantic: &SemanticType) -> Option<(&str, ColumnRole)> {
    match semantic {
        SemanticType::Labelled { label, .. } => role_of_label(label).map(|role| (&**label, role)),
        SemanticType::NotAsked
        | SemanticType::Unanswered { .. }
        | SemanticType::Unlabelled
        | SemanticType::Unusable { .. } => None,
    }
}

// ---------------------------------------------------------------------------
// Columns → tiles
// ---------------------------------------------------------------------------

/// Where a tile's field type came from — what the emitted spec's comment says,
/// so the rule is legible in the artefact and not only in this file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChosenBy {
    /// The column's semantic label, and the role [`role_of_label`] gave it.
    Meaning {
        /// The label the classifier returned.
        label: String,
        /// What this build takes that label to be for.
        role: ColumnRole,
    },
    /// No trusted label, so the DuckDB type decided.
    Storage {
        /// The DuckDB type name the profile carried.
        type_name: String,
    },
    /// Two columns identified together as a coordinate pair — see this
    /// module's private `coordinate_pair`. This tile's own [`Tile::column`]
    /// is the longitude; `latitude` names the column beside it.
    CoordinatePair {
        /// The paired latitude column's name.
        latitude: String,
        /// Which test found the pair: `"label"` or `"name"` — see
        /// this module's private `coordinate_pair`.
        rule: &'static str,
    },
}

/// One tile of a generated dashboard: a column, the kind drawn over it, and why
/// that kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tile {
    kind: ChartKindId,
    column: String,
    /// Optional DuckDB SQL expression for a struct leaf field (e.g.
    /// `"category"."name"`). `None` for top-level columns.
    sql_expr: Option<String>,
    /// Optional DuckDB SQL expression for [`Tile::paired`]'s struct leaf field
    /// (the latitude of a point map when it sits inside a `STRUCT`). `None`
    /// for top-level paired columns and single-column tiles.
    paired_sql_expr: Option<String>,
    field: Field,
    block: String,
    chosen_by: ChosenBy,
    resampled: Option<Step>,
    /// The second column and field of a two-column tile — the latitude beside
    /// [`Tile::column`]'s longitude, for [`chart_kinds::POINT_MAP`]. `None`
    /// for the rest of the kinds this dashboard draws, each one column.
    paired: Option<(String, Field)>,
    /// Whether a point map draws the countries behind its points, and if so
    /// whether those points reach below 60°S — see
    /// [`chart_kinds::backdrop_layer`]. Set when a countries backdrop (the
    /// Protocol's copy or [`crate::boundaries::bundled_backdrop_copy`]) is
    /// attached; `None` for non-map tiles, for `CountriesBackdrop::None`, or
    /// when no backdrop copy is available.
    backdrop: Option<bool>,
    /// Inferred identity columns (at most [`POINT_MAP_TOOLTIP_MAX`]) emitted
    /// under `channels:` on a generated point map so hover tooltips identify
    /// each point alongside its coordinates. Empty for other tile kinds.
    tooltip_columns: Vec<String>,
}

impl Tile {
    /// Which chart kind draws this tile.
    #[must_use]
    pub const fn kind(&self) -> ChartKindId {
        self.kind
    }

    /// The **drawn** column, and what the chooser decided it holds.
    ///
    /// The same column as [`Self::column`] except where [`Self::resampled`]
    /// answers: a timestamp is drawn through the bucket column derived beside
    /// it, so the field names that one and this tile is still *of* the
    /// timestamp.
    #[must_use]
    pub const fn field(&self) -> &Field {
        &self.field
    }

    /// The table's own column this tile is of.
    #[must_use]
    pub fn column(&self) -> &str {
        &self.column
    }

    /// The column the tile's marks name — [`Self::field`]'s.
    #[must_use]
    pub fn drawn_column(&self) -> &str {
        &self.field.name
    }

    /// The calendar step this tile counts at, for a column that had to be
    /// resampled to have a band at all. `None` for a column drawn as it stands.
    #[must_use]
    pub const fn resampled(&self) -> Option<Step> {
        self.resampled
    }

    /// The second column of a two-column tile — the latitude beside
    /// [`Self::column`]'s longitude, for [`chart_kinds::POINT_MAP`]. `None`
    /// for the rest of the kinds this dashboard draws.
    #[must_use]
    pub fn paired_column(&self) -> Option<&str> {
        self.paired.as_ref().map(|(name, _)| name.as_str())
    }

    /// What decided this tile's field type.
    #[must_use]
    pub const fn chosen_by(&self) -> &ChosenBy {
        &self.chosen_by
    }

    /// The **kind's own** standalone block for this column — the document
    /// fragment [`ChartKind::spec`] builds, which is what the chart pane's
    /// module route rebuilds and compares against.
    ///
    /// Not the tile's YAML: see this module's header for why the two forms
    /// differ. They describe the same picture over the same column.
    #[must_use]
    pub fn block(&self) -> &str {
        &self.block
    }
}

/// Why a column got no tile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Omission {
    /// One distinct value: a histogram of one bar, a ranking of one row.
    OneValue,
    /// No non-null value at all.
    NoValues,
    /// The column identifies rather than describes — see
    /// [`ColumnRole::Neither`].
    Identifies {
        /// The label that said so.
        label: String,
    },
    /// The column numbers the rows: whole numbers in an unbroken run, one to a
    /// row, as a row id or a sequence number is. The private
    /// `numbers_the_rows` holds the rule.
    NumbersRows,
    /// Brightfield's own internal staging lineage metadata (`__source_file`,
    /// `__source_part`, `__source_row`).
    InternalLineage,
    /// Nothing in this build draws it: a category too wide to read, a name that
    /// cannot be written into the emitted SQL, or a type no kind's slot takes.
    NoPicture,
}

impl std::fmt::Display for Omission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OneValue => f.write_str("one distinct value, so every picture of it is one bar"),
            Self::NoValues => f.write_str("no values at all"),
            Self::Identifies { label } => {
                write!(f, "{label} — it identifies rather than describes")
            }
            Self::NumbersRows => f.write_str(
                "it numbers the rows, one whole number to a row in an unbroken run, \
                 so every bin of it holds the same count",
            ),
            Self::InternalLineage => {
                f.write_str("an internal lineage column recording where each row came from")
            }
            Self::NoPicture => f.write_str("no chart in this build fits it"),
        }
    }
}

/// A column this dashboard left out, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Omitted {
    /// The column's name, as the table spells it.
    pub column: String,
    /// Why it got no tile.
    pub because: Omission,
}

/// The dashboard a table with no spec opens as.
///
/// Built by [`Dashboard::of`], emitted by [`Dashboard::to_spec`], and carrying
/// the omissions so the reader can be told what was left out rather than
/// wondering.
#[derive(Clone, Debug)]
pub struct Dashboard {
    path: std::path::PathBuf,
    tiles: Vec<Tile>,
    omitted: Vec<Omitted>,
    /// The columns the source casts as it reads the file, each with the SQL
    /// that casts it — see [`crate::flat_cast`]. Empty for a file read as it
    /// is.
    casts: Vec<(String, String)>,
    /// The profiled columns the tiles were chosen from: the range each one's representation is
    /// decided from. On a cast open these are the cast copy's profiles.
    columns: Vec<ColumnProfile>,
    /// The column record's fields, column name to field: the currency symbol a column was
    /// written with, and an analyst's preferred format. Empty for a source with no record.
    records: BTreeMap<String, FieldRecord>,
    /// The file's columns were cast from their labels before it was opened, as a Protocol's grid
    /// copy is: a column whose label FineType's projection casts holds the cast values.
    cast_before_open: bool,
    /// The Parquet copy of the countries table the point map draws behind its
    /// points, declared beside the file under [`crate::boundaries::COUNTRIES`]
    /// (from the Protocol's [`crate::boundaries::backdrop_copy`] or the offline
    /// [`crate::boundaries::bundled_backdrop_copy`]). `None` when this
    /// dashboard has no point map, for `CountriesBackdrop::None`, or when no
    /// copy is available.
    countries: Option<std::path::PathBuf>,
}

impl Dashboard {
    /// Walk `columns` and choose a tile for each, over the file at `path` —
    /// and, where this module's private `coordinate_pair` finds a pair, one
    /// joint [`chart_kinds::POINT_MAP`] tile **besides** the two its own
    /// columns earn, not instead of them.
    ///
    /// The walk is in the table's own column order, so the dashboard reads in
    /// the order the file does. The joint tile takes the position of
    /// whichever of the two coordinate columns the table declares first and
    /// stands immediately ahead of that column's own tile, so a reader going
    /// down the list meets the map where the file first mentions a
    /// coordinate and meets each coordinate's own distribution in file order
    /// after it.
    ///
    /// Every column ends in exactly one of the two lists — [`Self::tiles`] or
    /// [`Self::omitted`] — whether or not the table has a pair, which is what
    /// `every_column_is_either_a_tile_or_an_omission` and
    /// `a_coordinate_pair_keeps_both_columns_own_tiles_beside_the_joint_map`
    /// hold; a pair adds its joint tile to [`Self::tiles`] on top of that
    /// accounting, so a table with one has one more tile than columns that
    /// earned a picture.
    #[must_use]
    pub fn of(path: &Path, columns: &[ColumnProfile]) -> Self {
        let expanded = ColumnProfile::expand_struct_fields(columns);
        let columns = expanded.as_slice();
        let mut tiles = Vec::new();
        let mut omitted = Vec::new();
        let taken: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
        let pair = coordinate_pair(columns);
        for (i, column) in columns.iter().enumerate() {
            // The joint tile, ahead of the first coordinate column's own —
            // and the walk falls through, so both coordinates reach
            // `tile_for` and keep the histogram every other column gets,
            // which
            // `a_coordinate_pair_keeps_both_columns_own_tiles_beside_the_joint_map`
            // reads back by column and by kind.
            if let Some((lon_i, lat_i, rule)) = pair {
                if i == lon_i.min(lat_i) {
                    let tooltip = point_map_tooltip_columns(
                        columns,
                        &columns[lon_i].name,
                        &columns[lat_i].name,
                    );
                    tiles.push(point_map_tile_for(
                        &columns[lon_i],
                        &columns[lat_i],
                        rule,
                        None,
                        tooltip,
                    ));
                }
            }
            match tile_for(column, &taken) {
                Ok(tile) => tiles.push(tile),
                Err(because) => omitted.push(Omitted {
                    column: column.name.clone(),
                    because,
                }),
            }
        }
        Self {
            path: path.to_path_buf(),
            tiles,
            omitted,
            casts: Vec::new(),
            columns: columns.to_vec(),
            records: BTreeMap::new(),
            cast_before_open: false,
            countries: None,
        }
    }

    /// Whether this dashboard contains a geographic point-map tile.
    #[must_use]
    pub fn has_point_map(&self) -> bool {
        self.tiles.iter().any(|t| t.kind == chart_kinds::POINT_MAP)
    }

    /// This dashboard with the countries at `file` drawn behind its point map:
    /// `file` is a Parquet copy of the [`crate::boundaries::COUNTRIES`] table
    /// (from the Protocol's [`crate::boundaries::backdrop_copy`] or the
    /// offline [`crate::boundaries::bundled_backdrop_copy`]), declared as a
    /// source of that name. A dashboard with no point map is handed back as it
    /// was, declaring nothing.
    ///
    /// Whether the map keeps Antarctica is read off the latitude's profile: it does when the
    /// column's minimum is south of [`chart_kinds::ANTARCTIC_LATITUDE`].
    #[must_use]
    pub(crate) fn with_countries(mut self, file: std::path::PathBuf) -> Self {
        let drawn = self.enable_countries_backdrop();
        if drawn {
            self.countries = Some(file);
        }
        self
    }

    /// Enable the countries `geo` backdrop layer behind any point-map tile
    /// without embedding a local `file:` path under `data:` (used for portable
    /// specs whose caller binds `countries` separately, such as four-square
    /// suggestions).
    #[must_use]
    pub(crate) fn with_countries_backdrop(mut self) -> Self {
        let _ = self.enable_countries_backdrop();
        self
    }

    fn enable_countries_backdrop(&mut self) -> bool {
        let mut drawn = false;
        for tile in &mut self.tiles {
            let (Some((lat, _)), ChosenBy::CoordinatePair { rule, .. }) =
                (tile.paired.as_ref(), &tile.chosen_by)
            else {
                continue;
            };
            let profile = |name: &str| self.columns.iter().find(|c| c.name == name);
            let (Some(lon), Some(lat)) = (profile(&tile.column), profile(lat)) else {
                continue;
            };
            let rule = *rule;
            let tooltip = tile.tooltip_columns.clone();
            *tile = point_map_tile_for(lon, lat, rule, Some(reaches_below_60s(lat)), tooltip);
            drawn = true;
        }
        drawn
    }

    /// This dashboard with the column record's `fields`, and whether the file's columns were
    /// `cast_before_open` (a Protocol's grid copy), so each tile is shown as the record and the
    /// cast say.
    #[must_use]
    pub(crate) fn with_records(
        mut self,
        fields: BTreeMap<String, FieldRecord>,
        cast_before_open: bool,
    ) -> Self {
        self.records = fields;
        self.cast_before_open = cast_before_open;
        self
    }

    /// How `column`'s values are shown, from FineType's display block for its trusted label, its
    /// profile, its record and whether its label's cast ran on it. A column this dashboard was
    /// not given gets [`Representation::default`].
    ///
    /// The cast ran on a column the source casts as it reads the file, and, on a file cast
    /// before it was opened, on each column whose label FineType's projection casts.
    #[must_use]
    pub fn representation(&self, column: &str) -> Representation {
        self.representation_from(column, self.records.get(column))
    }

    /// [`Self::representation`] with `record` in place of the column's own record.
    fn representation_from(&self, column: &str, record: Option<&FieldRecord>) -> Representation {
        let Some(profile) = self.columns.iter().find(|c| c.name == column) else {
            return Representation::default();
        };
        let label = trusted_label(&profile.semantic);
        let cast = self.casts.iter().any(|(c, _)| c == column)
            || (self.cast_before_open
                && brightfield_protocol::silver::cast_expr(column, label, vendored_transforms())
                    .is_some());
        representation_of(
            profile,
            label.and_then(|l| vendored_displays().get(l)),
            record,
            cast,
        )
    }

    /// Whether `column`'s recorded preference changed how it is shown: a preference the rule
    /// passed over (one that does not parse, or a date format on a number column) is not used
    /// (`a_preference_is_credited_only_when_it_is_used`).
    fn preference_used(&self, column: &str) -> bool {
        let Some(record) = self.records.get(column) else {
            return false;
        };
        let without = FieldRecord {
            prefer: crate::column_record::Prefer::default(),
            ..record.clone()
        };
        self.representation_from(column, Some(record))
            != self.representation_from(column, Some(&without))
    }

    /// What `tile` writes of how its column's values are shown: the rule's tick format on the
    /// column's axis, the axis title with its unit, a scaled bin, a year run's domain, and the
    /// gridlines Brightfield draws.
    fn look_of(&self, tile: &Tile) -> Look {
        if tile.kind == chart_kinds::POINT_MAP {
            // A map's x and y are a projection's, which takes no axis keys.
            return Look::default();
        }
        let mut shown = self.representation(tile.column());
        // A resampled column is drawn through its bucket, which its label's format does not
        // describe.
        if tile.resampled.is_some() {
            shown.tick_format = None;
        }
        let profile = self.columns.iter().find(|c| c.name == tile.column);
        let year =
            matches!(tile.chosen_by(), ChosenBy::Meaning { label, .. } if label == YEAR_LABEL);
        Look {
            tick_format: shown.tick_format.clone(),
            scale: shown.scale,
            sql_expr: tile
                .resampled
                .is_none()
                .then(|| tile.sql_expr.clone())
                .flatten(),
            title: shown
                .title_unit
                .as_ref()
                .map(|unit| format!("{} ({unit})", tile.column)),
            domain: if year {
                profile.and_then(year_run)
            } else {
                None
            },
            grid: true,
            chosen: self.format_chosen_by(tile, &shown),
            log_x: tile.kind == chart_kinds::BINNED_HISTOGRAM && profile.is_some_and(opens_on_log),
        }
    }

    /// What chose `tile`'s format, for its comment: the analyst's recorded preference, or the
    /// label whose display block it came from, with the scale its values are divided by. `None`
    /// for a tile written with no format.
    fn format_chosen_by(&self, tile: &Tile, shown: &Representation) -> Option<String> {
        if shown.tick_format.is_none() && shown.scale.is_none() {
            return None;
        }
        let by = if self.preference_used(tile.column()) {
            "its recorded preference chose its format".to_string()
        } else {
            let profile = self.columns.iter().find(|c| c.name == tile.column)?;
            format!("{} chose its format", trusted_label(&profile.semantic)?)
        };
        Some(match shown.scale {
            Some(scale) => format!("{by}, and its scale ({})", scale.unit),
            None => by,
        })
    }

    /// This dashboard over a source that casts `casts` — each a column and
    /// the SQL that casts it — as it reads the file, so the spec declares the
    /// cast and any session loaded from it reads the columns as cast.
    #[must_use]
    pub(crate) fn with_casts(mut self, casts: Vec<(String, String)>) -> Self {
        self.casts = casts;
        self
    }

    /// The columns the source casts as it reads the file, each with the SQL that casts it: the
    /// casts that stood on open. Empty for a file read as it is.
    #[must_use]
    pub(crate) fn casts(&self) -> &[(String, String)] {
        &self.casts
    }

    /// The tiles, in the table's own column order.
    #[must_use]
    pub fn tiles(&self) -> &[Tile] {
        &self.tiles
    }

    /// The columns that got no tile, and why.
    #[must_use]
    pub fn omitted(&self) -> &[Omitted] {
        &self.omitted
    }

    /// Test support: this dashboard, with its joint coordinate-pair tile (if
    /// it has one) moved to the end of [`Self::tiles`].
    ///
    /// [`Self::of`] itself places the joint tile immediately ahead of the
    /// first coordinate column's own tile — the order
    /// `a_coordinate_pairs_tile_takes_the_position_of_whichever_column_comes_first`
    /// pins — so a caller downstream of [`Self::tiles`] that is meant not to
    /// care where the joint tile stands cannot be proven against that output
    /// alone. A stable sort on "is the joint tile" keeps the rest of the
    /// tiles in their relative order and moves just that one, which is the
    /// rearrangement [`Self::of`]'s own construction does not produce.
    #[cfg(test)]
    pub(crate) fn with_joint_tile_last(mut self) -> Self {
        self.tiles
            .sort_by_key(|t| matches!(t.chosen_by(), ChosenBy::CoordinatePair { .. }));
        self
    }

    /// **Which tile takes the map pane** — the hero — as an index into
    /// [`Self::tiles`], or `None` for a dashboard of fewer than two tiles,
    /// which has no column to stand a hero beside.
    ///
    /// The generator names it: the joint tile a coordinate pair earned, if the
    /// table has one, and **otherwise the generator's first tile**. That
    /// fallback is decided here rather than left to the tile order by
    /// accident, because a table with no coordinate pair still opens as a hero
    /// beside a column and something has to be the hero. The first tile is the
    /// first column of the file that earned a picture, which is the one a
    /// reader's eye is already going to.
    #[must_use]
    pub fn hero_index(&self) -> Option<usize> {
        if self.tiles.len() < 2 {
            return None;
        }
        Some(
            self.tiles
                .iter()
                .position(|t| t.kind == chart_kinds::POINT_MAP)
                .unwrap_or(0),
        )
    }

    /// The tiles **in the order the composition places its plots**: the hero
    /// first, then every other tile in the table's own column order.
    ///
    /// Not the same list as [`Self::tiles`], which stays in file order: a
    /// coordinate pair's joint tile sits where its first column does, and the
    /// hero is lifted out of that order to head the page. Anything that maps a
    /// plot index back to a column — the inspector's read of a clicked tile —
    /// has to read this one. `the_plot_order_leads_with_the_hero` holds it.
    #[must_use]
    pub fn plot_order(&self) -> Vec<&Tile> {
        match self.hero_index() {
            None => self.tiles.iter().collect(),
            Some(hero) => std::iter::once(&self.tiles[hero])
                .chain(
                    self.tiles
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| *i != hero)
                        .map(|(_, t)| t),
                )
                .collect(),
        }
    }

    /// The tiles that stack in the column beside the hero, in file order.
    ///
    /// Empty for a dashboard with no hero, which draws no column.
    #[must_use]
    pub fn column_tiles(&self) -> Vec<&Tile> {
        match self.hero_index() {
            None => Vec::new(),
            Some(hero) => self
                .tiles
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != hero)
                .map(|(_, t)| t)
                .collect(),
        }
    }

    /// The one tile this dashboard has, when it has exactly one.
    ///
    /// The single-tile dashboard is the case where a tile's picture *is* the
    /// document's picture, which is what lets the chart pane host it through
    /// that kind's module. See [`crate::app::Authored`].
    #[must_use]
    pub fn sole_tile(&self) -> Option<&Tile> {
        match self.tiles.as_slice() {
            [only] => Some(only),
            _ => None,
        }
    }

    /// The whole dashboard as spec source: the header comment, the title, the
    /// shared selection, the data block — the file, and the bucket column of
    /// every tile that had to be resampled — and the tiles laid out as **the
    /// hero beside the column that holds the rest**. The tests are
    /// `every_tile_reads_the_one_table_however_many_columns_are_derived` over
    /// the derived half and `the_hero_takes_the_larger_share_of_the_page` over
    /// the layout.
    ///
    /// A dashboard of one tile has no column to stand a hero beside and is
    /// written as it always was: one row of one plot.
    ///
    /// **This is the artefact, not a rendering of one.** The picture is
    /// composed from these exact bytes, so a reader who opens the spec is
    /// reading what ran — the same property the filter readout has, one level
    /// up.
    #[must_use]
    pub fn to_spec(&self) -> String {
        let mut out = String::new();
        out.push_str(&self.preamble());
        let _ = writeln!(out, "meta:");
        let _ = writeln!(out, "  title: {}", yaml_string(&file_label(&self.path)));
        let _ = writeln!(out, "params:");
        let _ = writeln!(out, "  {SELECTION}: {{ select: crossfilter }}");
        out.push_str(&crate::flat_cast::source_spec_casting(
            &self.path,
            &self.casts,
            &self.derived_columns(),
        ));
        if let Some(file) = &self.countries {
            let _ = writeln!(out, "  {}:", crate::boundaries::COUNTRIES);
            let _ = writeln!(
                out,
                "    file: '{}'",
                file.to_string_lossy().replace('\'', "''")
            );
        }
        // No column to chart: a page of no charts, whose rows the grid shows.
        // A bare `vconcat:` would be a null, which the parser refuses.
        if self.tiles.is_empty() {
            let _ = writeln!(out, "vconcat: []");
            return out;
        }
        let Some(hero) = self.hero_index() else {
            let _ = writeln!(out, "vconcat:");
            for row in self.tiles.chunks(TILES_PER_ROW) {
                let _ = writeln!(out, "  - hconcat:");
                for tile in row {
                    let look = self.look_of(tile);
                    let _ = writeln!(out, "    # {}", tile_comment(tile, &look));
                    out.push_str(&tile_yaml(tile, &look, 4, TILE_WIDTH, TILE_HEIGHT));
                }
            }
            return out;
        };
        let _ = writeln!(out, "hconcat:");
        // The hero stands in a column of its own, under a spacer, because an
        // `hconcat` offers each flexing item its whole height and the page is
        // as tall as the *column* needs — see `HERO_BOUND`.
        let _ = writeln!(out, "  - vconcat:");
        let look = self.look_of(&self.tiles[hero]);
        let _ = writeln!(out, "    # {}", tile_comment(&self.tiles[hero], &look));
        out.push_str(&tile_yaml(
            &self.tiles[hero],
            &look,
            4,
            HERO_WIDTH,
            HERO_HEIGHT,
        ));
        let _ = writeln!(out, "    - vspace: {HERO_BOUND}");
        // The gutter the two panes' own frames take out of the page between
        // them. See `HERO_GUTTER`.
        let _ = writeln!(out, "  - hspace: {HERO_GUTTER}");
        let _ = writeln!(out, "  - vconcat:");
        for tile in self.column_tiles() {
            let look = self.look_of(tile);
            let _ = writeln!(out, "    # {}", tile_comment(tile, &look));
            out.push_str(&tile_yaml(
                tile,
                &look,
                4,
                COLUMN_TILE_WIDTH,
                COLUMN_TILE_HEIGHT,
            ));
        }
        out
    }

    /// A compact dashboard spec for the suggestion four-square's preview cell:
    /// the hero beside at most `max_column_tiles` column tiles, with a compact
    /// gutter and no rotated y-axis titles on the stacked tiles so the preview
    /// draws legibly without squashing a wide table's columns into a narrow
    /// strip.
    ///
    /// Tables with fewer than two tiles have no column stack to trim and return
    /// [`Self::to_spec`] unchanged. Picking the four-square's dashboard cell
    /// still loads the full [`Self::to_spec`].
    #[must_use]
    pub fn to_preview_spec(&self, max_column_tiles: usize) -> String {
        let Some(hero) = self.hero_index() else {
            return self.to_spec();
        };
        let hero_tile = &self.tiles[hero];
        let column_tiles: Vec<&Tile> = self
            .column_tiles()
            .into_iter()
            .take(max_column_tiles.max(1))
            .collect();
        let derived: Vec<String> = std::iter::once(hero_tile)
            .chain(column_tiles.iter().copied())
            .filter_map(|tile| {
                tile.resampled.map(|step| match &tile.sql_expr {
                    Some(expr) => resample::projection_expr(expr, tile.drawn_column(), step),
                    None => resample::projection(&tile.column, tile.drawn_column(), step),
                })
            })
            .collect();
        let mut out = String::new();
        let _ = writeln!(out, "meta:");
        let _ = writeln!(out, "  title: {}", yaml_string(&file_label(&self.path)));
        let _ = writeln!(out, "params:");
        let _ = writeln!(out, "  {SELECTION}: {{ select: crossfilter }}");
        out.push_str(&crate::flat_cast::source_spec_casting(
            &self.path,
            &self.casts,
            &derived,
        ));
        if let Some(file) = &self.countries {
            let _ = writeln!(out, "  {}:", crate::boundaries::COUNTRIES);
            let _ = writeln!(
                out,
                "    file: '{}'",
                file.to_string_lossy().replace('\'', "''")
            );
        }
        let _ = writeln!(out, "hconcat:");
        let hero_look = self.look_of(hero_tile);
        out.push_str(&tile_yaml(
            hero_tile,
            &hero_look,
            2,
            PREVIEW_HERO_WIDTH,
            PREVIEW_HERO_HEIGHT,
        ));
        let _ = writeln!(out, "  - hspace: {PREVIEW_HERO_GUTTER}");
        let _ = writeln!(out, "  - vconcat:");
        for tile in column_tiles {
            let look = self.look_of(tile);
            out.push_str(&preview_tile_yaml(
                tile,
                &look,
                4,
                PREVIEW_COLUMN_TILE_WIDTH,
                PREVIEW_COLUMN_TILE_HEIGHT,
            ));
        }
        out
    }

    /// The SQL projections the data block declares beside the file's own
    /// columns: one bucket column per resampled tile, in tile order.
    ///
    /// Empty for a dashboard whose columns all draw as they stand, which is
    /// what keeps the data block a single `file:` entry for a table carrying no
    /// timestamp.
    pub(crate) fn derived_columns(&self) -> Vec<String> {
        self.tiles
            .iter()
            .filter_map(|tile| {
                tile.resampled.map(|step| match &tile.sql_expr {
                    Some(expr) => resample::projection_expr(expr, tile.drawn_column(), step),
                    None => resample::projection(&tile.column, tile.drawn_column(), step),
                })
            })
            .collect()
    }

    /// The comment block above the spec: what chose this dashboard, and what it
    /// left out.
    ///
    /// The omissions are here rather than nowhere because a column silently
    /// missing from a generated analysis is indistinguishable from a bug in the
    /// generator, and the reader is the only one who can tell which.
    fn preamble(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "# Brightfield wrote this dashboard by walking {}'s own columns: one",
            file_label(&self.path)
        );
        let _ = writeln!(
            out,
            "# tile per column, each chosen from what that column holds, and every"
        );
        let _ = writeln!(
            out,
            "# tile brushing into one shared crossfilter selection. Nobody authored"
        );
        let _ = writeln!(
            out,
            "# it — and it is an ordinary spec, so change anything in it."
        );
        if !self.omitted.is_empty() {
            let _ = writeln!(out, "#");
            let _ = writeln!(out, "# Columns with no tile, and why:");
            for left in &self.omitted {
                let _ = writeln!(out, "#   {}: {}", left.column, left.because);
            }
        }
        out
    }
}

/// The tile `column` gets, or why it gets none.
///
/// Three steps. The column becomes a field, which is where the eligibility
/// rules and the DuckDB-type mapping are applied — through
/// [`chart_kinds::fields_of`], so this module holds no second copy of either.
/// The semantic label then gets to overrule the field's type, or to refuse the
/// column outright. Finally the registry is asked which of the kinds a lone
/// column can fill takes that field, and the first one builds.
fn tile_for(column: &ColumnProfile, taken: &[String]) -> Result<Tile, Omission> {
    if crate::protocol_panels::is_lineage_column(&column.name) {
        return Err(Omission::InternalLineage);
    }
    if column.non_null == 0 {
        return Err(Omission::NoValues);
    }
    if column.distinct <= 1 {
        return Err(Omission::OneValue);
    }
    // The bucket column, when this is a timestamp. It outranks both doors
    // below, for the reason `field_as` keeps a stored date temporal: the label
    // still gets to refuse the column outright, and a label that answers
    // "category" does not take a column's time order away.
    let bucket = bucket_field(column, taken);
    let offered = |own: Option<Field>| bucket.clone().map(|(f, _)| f).or(own);
    let (field, chosen_by) = match role_of(&column.semantic) {
        Some((label, ColumnRole::Neither)) => {
            return Err(Omission::Identifies {
                label: label.to_string(),
            })
        }
        Some((label, role)) if label == YEAR_LABEL => return year_tile_for(column, role),
        Some((label, role)) => (
            offered(field_as(column, role)).ok_or(Omission::NoPicture)?,
            ChosenBy::Meaning {
                label: label.to_string(),
                role,
            },
        ),
        None => (
            offered(field_of(column)).ok_or(Omission::NoPicture)?,
            ChosenBy::Storage {
                type_name: column.type_name.clone(),
            },
        ),
    };
    // Asked of a column about to be binned, whichever door called it a
    // measure: a label that reads "an integer" says nothing about what the
    // integer is for.
    if field.ty == FieldType::Quantitative && bucket.is_none() && numbers_the_rows(column) {
        return Err(Omission::NumbersRows);
    }
    let kind = kind_for(&field).ok_or(Omission::NoPicture)?;
    let binding = kind.bind(std::slice::from_ref(&field)).ok();
    let block = binding
        .and_then(|b| kind.spec(&b, &kind.options()).ok())
        .ok_or(Omission::NoPicture)?;
    Ok(Tile {
        kind: kind.id,
        column: column.name.clone(),
        sql_expr: column.is_struct_field().then(|| column.sql_expr()),
        paired_sql_expr: None,
        field,
        block,
        chosen_by,
        resampled: bucket.map(|(_, step)| step),
        paired: None,
        backdrop: None,
        tooltip_columns: Vec::new(),
    })
}

/// Whether `column`'s histogram opens on a log x axis: the `auto` rule of
/// [`grid_scale::resolve`], a skew past 3 over a minimum above zero, and a
/// maximum at least ten times that minimum. Over less than a decade a log axis
/// can hold no tick, and a tile has only its axis to read values by. A column
/// profiled with no moments stays linear.
pub(crate) fn opens_on_log(column: &ColumnProfile) -> bool {
    column.moments.as_ref().is_some_and(|m| {
        grid_scale::resolve(GridScale::Auto, Some(m)).scale == ScaleType::Log
            && m.max >= 10.0 * m.min
    })
}

/// Whether `column` numbers the rows: an integer column whose values run from
/// its minimum to its maximum without a gap, each on one row. A row id, a
/// passenger number and a sequence number are such columns, and a histogram of
/// one is a flat block, every bin holding the same count.
///
/// Read off the profile: the type is an integer, and the run from `min` to
/// `max` is exactly as long as the count of rows that hold a value. The profile's
/// distinct count is approximate, so it is asked only to be within a tenth of
/// that count, which is what tells a run from a column that repeats some
/// values and skips as many.
///
/// An id with gaps, such as one that survived deleted rows, is not caught:
/// nothing in a profile tells it from a measure that happens never to repeat.
pub(crate) fn numbers_the_rows(column: &ColumnProfile) -> bool {
    if !chart_kinds::is_integer_type(&column.type_name) {
        return false;
    }
    let end = |text: &Option<String>| text.as_deref()?.trim().parse::<i128>().ok();
    let (Some(min), Some(max)) = (end(&column.min), end(&column.max)) else {
        return false;
    };
    // Checked, since a `HUGEINT` column's ends can be further apart than an
    // `i128` holds.
    let run = max.checked_sub(min).and_then(|span| span.checked_add(1));
    run == Some(i128::from(column.non_null))
        && u128::from(column.distinct) * 10 >= u128::from(column.non_null) * 9
}

/// The tile a year column gets: its rows counted per year, in time order, by
/// [`chart_kinds::COUNTS_OVER_TIME`], whatever the category ceiling says. A year
/// ranked by count is the ten busiest years, each bar true and the series gone.
///
/// The year's band is laid out in value order, so the tile writes no `sort:`;
/// [`Dashboard::look_of`] gives it the run of years as its domain.
fn year_tile_for(column: &ColumnProfile, role: ColumnRole) -> Result<Tile, Omission> {
    if !chart_kinds::nameable(&column.name) {
        return Err(Omission::NoPicture);
    }
    let field = Field::new(&column.name, FieldType::Temporal);
    let kind = chart_kinds::find(chart_kinds::COUNTS_OVER_TIME).ok_or(Omission::NoPicture)?;
    let block = kind
        .bind(std::slice::from_ref(&field))
        .ok()
        .and_then(|b| kind.spec(&b, &kind.options()).ok())
        .ok_or(Omission::NoPicture)?;
    Ok(Tile {
        kind: kind.id,
        column: column.name.clone(),
        sql_expr: column.is_struct_field().then(|| column.sql_expr()),
        paired_sql_expr: None,
        field,
        block,
        chosen_by: ChosenBy::Meaning {
            label: YEAR_LABEL.to_string(),
            role,
        },
        resampled: None,
        paired: None,
        backdrop: None,
        tooltip_columns: Vec::new(),
    })
}

/// The run of whole years from `column`'s profiled minimum to its maximum, when it is no longer
/// than [`YEAR_RUN_CEILING`]: the x domain that keeps a year with no rows as an empty slot.
/// `None` for a longer run, which is left to the data, or for a column whose ends are not years.
fn year_run(column: &ColumnProfile) -> Option<Vec<i64>> {
    // A year stored as text draws a band of words, which another Mosaic tool matches against a
    // listed domain by value: the number 2001 is not the word "2001", and every bar would go.
    if !crate::flat_cast::is_number_type(&column.type_name) {
        return None;
    }
    let end = |text: &Option<String>| -> Option<i64> {
        let value: f64 = text.as_deref()?.trim().parse().ok()?;
        (value.fract() == 0.0 && value.abs() < 1e6).then_some(value as i64)
    };
    let (first, last) = (end(&column.min)?, end(&column.max)?);
    (first < last && last - first < YEAR_RUN_CEILING).then(|| (first..=last).collect())
}

/// FineType's display blocks, read once.
fn vendored_displays() -> &'static FinetypeDisplays {
    static DISPLAYS: OnceLock<FinetypeDisplays> = OnceLock::new();
    DISPLAYS.get_or_init(FinetypeDisplays::vendored)
}

/// Recompute how `profile` is shown from its FineType `label` (when known, falling back to
/// `profile.semantic`), its updated column `record`, and whether its label's cast ran on it.
#[must_use]
pub(crate) fn representation_with_record(
    profile: &ColumnProfile,
    label: Option<&str>,
    record: &FieldRecord,
    cast: bool,
) -> Representation {
    let label = label.or_else(|| trusted_label(&profile.semantic));
    representation_of(
        profile,
        label.and_then(|l| vendored_displays().get(l)),
        Some(record),
        cast,
    )
}

/// FineType's transforms, read once.
fn vendored_transforms() -> &'static FinetypeTransforms {
    static TRANSFORMS: OnceLock<FinetypeTransforms> = OnceLock::new();
    TRANSFORMS.get_or_init(FinetypeTransforms::vendored)
}

/// The label `semantic` carries when it is trusted: [`role_of`]'s rule, so a label whose values
/// contradict it chooses no format, as it chooses no tile.
fn trusted_label(semantic: &SemanticType) -> Option<&str> {
    match semantic {
        SemanticType::Labelled { label, .. } => Some(label),
        _ => None,
    }
}

/// The columns [`Dashboard::of`] draws as one [`chart_kinds::POINT_MAP`] tile
/// besides their own histograms, not instead of them — the longitude's
/// index, the latitude's, and which test found them — or `None` when no pair
/// is there.
///
/// Two tests, in strength order, and the first that answers wins:
///
/// - **a finetype label** naming one column `geography.coordinate.longitude`
///   and another `geography.coordinate.latitude` — read straight off
///   [`role_of`], which already gives both that role;
/// - **a column name**, case-insensitively `longitude`/`lon`/`lng` beside
///   `latitude`/`lat`.
///
/// A column's measured range is not a test: a rating from 0 to 1 beside a
/// duration of 60 to 180 minutes fits degrees as well as a real pair does.
///
/// Each candidate still has to be a column [`tile_for`] would draw in the
/// first place — nameable, non-null, more than one distinct value, and
/// quantitative — so a constant or all-null `latitude` column does not steal
/// its neighbour into a tile neither of them can hold.
pub(crate) fn coordinate_pair(columns: &[ColumnProfile]) -> Option<(usize, usize, &'static str)> {
    let eligible = |c: &ColumnProfile| {
        chart_kinds::nameable(&c.name)
            && c.non_null > 0
            && c.distinct > 1
            && chart_kinds::fields_of(std::slice::from_ref(c))
                .first()
                .is_some_and(|f| f.ty == FieldType::Quantitative)
    };

    // Tier 1: the finetype label.
    let labelled_as = |leaf: &str| {
        columns.iter().position(|c| {
            eligible(c)
                && matches!(role_of(&c.semantic), Some((label, _)) if label == format!("geography.coordinate.{leaf}"))
        })
    };
    if let (Some(lon_i), Some(lat_i)) = (labelled_as("longitude"), labelled_as("latitude")) {
        return Some((lon_i, lat_i, "label"));
    }

    // Tier 2: the column name.
    let named = |names: &[&str]| {
        columns
            .iter()
            .position(|c| eligible(c) && names.iter().any(|n| c.name.eq_ignore_ascii_case(n)))
    };
    if let (Some(lon_i), Some(lat_i)) = (
        named(&["longitude", "lon", "lng"]),
        named(&["latitude", "lat"]),
    ) {
        if lon_i != lat_i {
            return Some((lon_i, lat_i, "name"));
        }
    }

    None
}

/// The column a choropleth fills the world's countries from: its index, how it names its
/// countries, and which test found it, or `None` when the table has no such column.
///
/// Two tests, in strength order, and the first that answers wins, as [`coordinate_pair`]'s do:
///
/// - **a finetype label**: `geography.location.country_code` is a two-letter code;
///   `geography.location.country` is a name;
/// - **a column name**, case-insensitively: `iso2`, `iso_a2` and `country_code` are two-letter
///   codes; `iso3`, `iso_a3` and `country_iso3` are three-letter codes; `country`,
///   `country_name` and `nation` are names.
///
/// A candidate holds text and at least one value, and its name can be written into SQL and YAML
/// unchanged. A profile carries no values of a text column, so a two-letter answer here is read
/// again from the table's values when the choropleth is chosen
/// ([`crate::chart_kinds::choose_choropleth`]): a column of three-letter values is joined as
/// three-letter codes.
pub(crate) fn country_column(
    columns: &[ColumnProfile],
) -> Option<(usize, crate::boundaries::CountryForm, &'static str)> {
    use crate::boundaries::CountryForm;
    let eligible = |c: &ColumnProfile| {
        !c.is_struct_field()
            && chart_kinds::nameable(&c.name)
            && c.non_null > 0
            && chart_kinds::fields_of(std::slice::from_ref(&ColumnProfile {
                distinct: 2,
                ..c.clone()
            }))
            .first()
            .is_some_and(|f| f.ty == FieldType::Categorical)
    };

    // Tier 1: the finetype label.
    let labelled = columns.iter().enumerate().find_map(|(i, c)| {
        if !eligible(c) {
            return None;
        }
        match trusted_label(&c.semantic)? {
            "geography.location.country_code" => Some((i, CountryForm::Alpha2, "label")),
            "geography.location.country" => Some((i, CountryForm::Name, "label")),
            _ => None,
        }
    });
    if labelled.is_some() {
        return labelled;
    }

    // Tier 2: the column name.
    columns.iter().enumerate().find_map(|(i, c)| {
        if !eligible(c) {
            return None;
        }
        let name = c.name.to_ascii_lowercase();
        let form = match name.as_str() {
            "iso2" | "iso_a2" | "country_code" => CountryForm::Alpha2,
            "iso3" | "iso_a3" | "country_iso3" => CountryForm::Alpha3,
            "country" | "country_name" | "nation" => CountryForm::Name,
            _ => return None,
        };
        Some((i, form, "name"))
    })
}

/// Maximum number of inferred identity columns attached to an auto-generated
/// geographic point map's hover tooltip alongside longitude and latitude.
pub const POINT_MAP_TOOLTIP_MAX: usize = 3;

/// Column names (case-insensitive) treated as primary human-readable names or
/// labels for a mapped point.
const TOOLTIP_NAME_COLUMNS: &[&str] = &[
    "name",
    "label",
    "title",
    "place",
    "place_name",
    "location",
    "site",
    "site_name",
    "station",
    "station_name",
    "airport",
    "airport_name",
    "venue",
    "landmark",
    "facility",
    "display_name",
    "full_name",
    "entity",
    "entity_name",
    "common_name",
];

/// Column names (case-insensitive) treated as city or locality names.
const TOOLTIP_CITY_COLUMNS: &[&str] = &[
    "city",
    "city_name",
    "town",
    "locality",
    "municipality",
    "suburb",
];

/// Column names (case-insensitive) treated as country names.
const TOOLTIP_COUNTRY_COLUMNS: &[&str] = &["country", "country_name", "nation"];

/// Column names (case-insensitive) treated as sub-national region, state or
/// continent names.
const TOOLTIP_REGION_COLUMNS: &[&str] = &[
    "state",
    "state_name",
    "province",
    "region",
    "subregion",
    "county",
    "district",
    "continent",
];

/// Short code, sentinel or technical column names excluded from the
/// high-cardinality plain-text tooltip fallback when unlabelled.
const TOOLTIP_EXCLUDED_FALLBACK_NAMES: &[&str] = &[
    "id",
    "uuid",
    "code",
    "iata",
    "icao",
    "country_code",
    "iso2",
    "iso3",
    "iso_a2",
    "iso_a3",
    "state_code",
    "postal_code",
    "zip",
    "zipcode",
    "dst",
    "timezone",
    "tz",
    "type",
    "source",
    "status",
    "param",
    "selection",
];

/// Whether `type_name` is a DuckDB text or enum storage type suitable for
/// human-readable identity tooltip fields.
fn is_tooltip_text_type(type_name: &str) -> bool {
    let base = type_name
        .split('(')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    matches!(
        base.as_str(),
        "VARCHAR" | "TEXT" | "STRING" | "CHAR" | "CHARACTER" | "BPCHAR" | "ENUM"
    )
}

/// Whether a trusted FineType label is a known technical, code, temporal,
/// numeric, container, or sensitive non-identity type excluded from point-map
/// hover tooltips.
///
/// Human-readable text labels (such as `representation.text.word`,
/// `representation.text.entity_name`, and `representation.text.plain_text`),
/// geographic place labels (`geography.location.city`, `country`, `region`,
/// `continent`, `geography.address.*`), and person/organisation names are
/// allowed through so name-based tiers and plain-text fallbacks still match.
fn is_excluded_tooltip_label(label: &str) -> bool {
    let mut parts = label.split('.');
    let Some(domain) = parts.next() else {
        return false;
    };
    let family = parts.next().unwrap_or_default();
    let leaf = parts.next().unwrap_or_default();
    match (domain, family, leaf) {
        ("datetime" | "finance" | "technology" | "container", _, _) => true,
        ("geography", "coordinate" | "format" | "index", _) => true,
        ("geography", _, l) if l.ends_with("_code") || matches!(l, "postal_code" | "zip_code") => {
            true
        }
        (
            "representation",
            "numeric" | "boolean" | "discrete" | "identifier" | "code" | "file" | "scientific",
            _,
        ) => true,
        ("representation", "text", _) => false,
        ("representation", _, l) if l.ends_with("_code") || l.ends_with("_id") => true,
        ("identity", "person", "full_name" | "first_name" | "last_name" | "username") => false,
        ("identity", "organization", _) => false,
        ("identity", _, l) if l == "name" || l.ends_with("_name") => false,
        ("identity", _, _) => true,
        _ => false,
    }
}

/// Select up to [`POINT_MAP_TOOLTIP_MAX`] inferred identity columns for an
/// auto-generated geographic point map's hover tooltip.
///
/// Prefers semantic name/label columns first, then city, country, and
/// region/state/continent columns, before falling back to high-cardinality
/// plain text. Excludes coordinate columns, internal lineage columns,
/// empty/constant columns, numeric/temporal/boolean columns, opaque codes, and
/// reserved Mosaic lift keys (`param`, `selection`).
#[must_use]
pub(crate) fn point_map_tooltip_columns(
    columns: &[ColumnProfile],
    lon: &str,
    lat: &str,
) -> Vec<String> {
    let mut ranked: Vec<(u8, std::cmp::Reverse<u64>, usize, &str)> = Vec::new();
    for (idx, col) in columns.iter().enumerate() {
        if col.is_struct_field()
            || col.name == lon
            || col.name == lat
            || crate::protocol_panels::is_lineage_column(&col.name)
            || !chart_kinds::nameable(&col.name)
            || col.non_null == 0
            || col.distinct <= 1
            || !is_tooltip_text_type(&col.type_name)
        {
            continue;
        }
        let lower = col.name.to_ascii_lowercase();
        if matches!(lower.as_str(), "param" | "selection") {
            continue;
        }
        let label = trusted_label(&col.semantic);
        if let Some(l) = label {
            if is_excluded_tooltip_label(l) {
                continue;
            }
        }
        let tier = match label {
            Some("representation.text.entity_name" | "identity.person.full_name") => Some(0),
            Some("geography.location.city") => Some(1),
            Some("geography.location.country") => Some(2),
            Some("geography.location.region" | "geography.location.continent") => Some(3),
            _ if TOOLTIP_NAME_COLUMNS.contains(&lower.as_str()) => Some(0),
            _ if TOOLTIP_CITY_COLUMNS.contains(&lower.as_str()) => Some(1),
            _ if TOOLTIP_COUNTRY_COLUMNS.contains(&lower.as_str()) => Some(2),
            _ if TOOLTIP_REGION_COLUMNS.contains(&lower.as_str()) => Some(3),
            _ if !TOOLTIP_EXCLUDED_FALLBACK_NAMES.contains(&lower.as_str())
                && col.distinct >= 3
                && (col.distinct > brightfield_engine::profile::VALUE_BAR_LIMIT
                    || col.distinct.saturating_mul(2) >= col.non_null) =>
            {
                Some(4)
            }
            _ => None,
        };
        if let Some(tier) = tier {
            let distinct_key = if tier == 4 { col.distinct } else { 0 };
            ranked.push((tier, std::cmp::Reverse(distinct_key), idx, &col.name));
        }
    }
    ranked.sort_by_key(|(tier, distinct_key, idx, _)| (*tier, *distinct_key, *idx));
    ranked
        .into_iter()
        .take(POINT_MAP_TOOLTIP_MAX)
        .map(|(_, _, _, name)| name.to_string())
        .collect()
}

/// The joint [`chart_kinds::POINT_MAP`] tile over `lon` and `lat`, found by
/// `rule` — [`coordinate_pair`]'s own account of why these two columns and not
/// two histograms.
///
/// `backdrop` is [`Tile`]'s field of that name: whether the countries are drawn
/// behind the points, and if so whether the points reach below 60°S.
/// `tooltip_columns` holds up to [`POINT_MAP_TOOLTIP_MAX`] inferred identity
/// columns emitted under `channels:` on the subset `dot` mark.
fn point_map_tile_for(
    lon: &ColumnProfile,
    lat: &ColumnProfile,
    rule: &'static str,
    backdrop: Option<bool>,
    tooltip_columns: Vec<String>,
) -> Tile {
    let x = Field::new(&lon.name, FieldType::Quantitative);
    let y = Field::new(&lat.name, FieldType::Quantitative);
    let sql_expr = lon.is_struct_field().then(|| lon.sql_expr());
    let paired_sql_expr = lat.is_struct_field().then(|| lat.sql_expr());
    let block = chart_kinds::point_map_block_with_exprs(
        &lon.name,
        sql_expr.as_deref(),
        &lat.name,
        paired_sql_expr.as_deref(),
        backdrop,
        &tooltip_columns,
    );
    Tile {
        kind: chart_kinds::POINT_MAP,
        column: lon.name.clone(),
        sql_expr,
        paired_sql_expr,
        field: x,
        block,
        chosen_by: ChosenBy::CoordinatePair {
            latitude: lat.name.clone(),
            rule,
        },
        resampled: None,
        paired: Some((lat.name.clone(), y)),
        backdrop,
        tooltip_columns,
    }
}

/// Whether any of `lat`'s values lies south of
/// [`chart_kinds::ANTARCTIC_LATITUDE`], read off the minimum its profile
/// measured. A profile with no minimum, or one that does not read as a number,
/// answers no, and the countries behind the map leave Antarctica out.
pub(crate) fn reaches_below_60s(lat: &ColumnProfile) -> bool {
    lat.min
        .as_deref()
        .and_then(|min| min.trim().parse::<f64>().ok())
        .is_some_and(|min| min < chart_kinds::ANTARCTIC_LATITUDE)
}

/// The temporal field a timestamp column is drawn through, and the step it is
/// counted at — or `None` for a column that draws as it stands.
///
/// The field names a column the table does not have: [`crate::resample`]
/// derives it, and [`Dashboard::to_spec`] declares it beside the file. That is
/// why the field is built here rather than asked of
/// [`chart_kinds::fields_of`], which maps the columns a profile carries — and
/// why the one eligibility rule a derived name can still break, `nameable`, is
/// asked for explicitly.
///
/// `taken` is the table's own column names, so the derived one cannot collide
/// with a column the file already has.
fn bucket_field(column: &ColumnProfile, taken: &[String]) -> Option<(Field, Step)> {
    if !resample::is_resampled_type(&column.type_name) || !chart_kinds::nameable(&column.name) {
        return None;
    }
    let step = resample::step_for(column);
    let name = resample::derived_name(&column.name, step, taken);
    Some((Field::new(name, FieldType::Temporal), step))
}

/// The field `column` offers on its DuckDB type alone.
///
/// One column in, at most one field out: [`chart_kinds::fields_of`] answers
/// with an empty list for a column it will not offer to any kind, and that is
/// the whole of the eligibility rule — a name that cannot be written into the
/// emitted SQL, or a category too wide to read.
fn field_of(column: &ColumnProfile) -> Option<Field> {
    chart_kinds::fields_of(std::slice::from_ref(column))
        .into_iter()
        .next()
}

/// The field `column` offers when its **meaning** says it is a `role`.
///
/// The eligibility rules still apply, and they are still
/// [`chart_kinds::fields_of`]'s: the column is re-offered under the DuckDB type
/// that carries the role's field type, and the answer comes back through the
/// same door. That is why a `VARCHAR` labelled a measure stays a category —
/// `fields_of` will not call a string binnable, and it is right not to, since
/// the bin scheme is arithmetic — and why a numeric column labelled a category
/// is still refused when it holds more distinct values than a band axis can
/// show. The ceiling that decides *that* is private to `chart_kinds`, and
/// asking through this door is how this module honours it without holding a
/// second copy of the number.
fn field_as(column: &ColumnProfile, role: ColumnRole) -> Option<Field> {
    let wanted = match role {
        ColumnRole::Measure => FieldType::Quantitative,
        ColumnRole::Category => FieldType::Categorical,
        // `Neither` never reaches here: `tile_for` refuses the column first.
        ColumnRole::Neither => return None,
    };
    // A column DuckDB stored as a date keeps the temporal field its own type
    // offers, whatever the label says it is for. `datetime.*` labels answer
    // `Category` — a period IS a member of a set — but the set is ordered, and
    // restating the column as text to honour that answer would put it back
    // under the category ceiling and take its time order away. The label is
    // still what refuses the column outright: a date labelled an identifier
    // never reaches here.
    let own = field_of(column);
    if own.as_ref().is_some_and(|f| f.ty == FieldType::Temporal) {
        return own;
    }
    let restated = ColumnProfile {
        type_name: match wanted {
            FieldType::Quantitative => "DOUBLE".to_string(),
            _ => "VARCHAR".to_string(),
        },
        ..column.clone()
    };
    let offered = chart_kinds::fields_of(std::slice::from_ref(&restated))
        .into_iter()
        .next()?;
    // The role only gets its way where the storage type agrees it could: a
    // measure DuckDB stored as text has no bin arithmetic, so it falls back to
    // what the column's own type offers.
    if offered.ty == wanted && (wanted != FieldType::Quantitative || binnable(column)) {
        Some(offered)
    } else {
        field_of(column)
    }
}

/// Whether the column's own DuckDB type is one `chart_kinds` will bin.
///
/// Asked by offering the column as itself and reading back the field type,
/// rather than by restating the type list — the list is private to
/// `chart_kinds` and is the arithmetic's own business.
fn binnable(column: &ColumnProfile) -> bool {
    field_of(column).is_some_and(|f| f.ty == FieldType::Quantitative)
}

/// The registry kinds a **single** column can fill, in declaration order.
///
/// "Fill" means the required slots: exactly one of them, since a lone column
/// fills one slot. `count-grid` declares two required categorical slots and a
/// scatter would declare two quantitative ones, so neither is ever a per-column
/// tile — which is the whole reason this is not
/// [`brightfield_workbench::registry::ChartKindRegistry::applicable`] over the
/// table's fields.
#[must_use]
pub fn single_column_kinds() -> Vec<&'static ChartKind<String>> {
    chart_kinds::registry()
        .kinds()
        .iter()
        .filter(|kind| kind.slots.iter().filter(|slot| slot.required).count() == 1)
        .filter(|kind| tile_form(kind.id).is_some())
        .collect()
}

/// The kind that draws `field`: the first of [`single_column_kinds`] whose
/// slots take it. Declaration order in the registry is therefore the
/// preference, stated there rather than here.
fn kind_for(field: &Field) -> Option<&'static ChartKind<String>> {
    single_column_kinds()
        .into_iter()
        .find(|kind| kind.accepts(std::slice::from_ref(field)))
}

// ---------------------------------------------------------------------------
// Tiles → YAML
// ---------------------------------------------------------------------------

/// How a kind is written as a tile — an entry in a concat list, at an indent,
/// over [`SOURCE`] and [`SELECTION`].
///
/// `None` for a kind with no tile form, which is how a kind that is not a
/// per-column picture stays out of [`single_column_kinds`]. Adding a one-column
/// kind and no arm here reddens
/// `every_kind_one_column_can_fill_has_a_tile_form`.
fn tile_form(kind: ChartKindId) -> Option<TileForm> {
    if kind == chart_kinds::BINNED_HISTOGRAM {
        Some(TileForm::Histogram)
    } else if kind == chart_kinds::COUNTS_OVER_TIME {
        Some(TileForm::TimeBars)
    } else if kind == crate::ranked_bars::KIND_ID {
        Some(TileForm::RankedBars)
    } else if kind == chart_kinds::POINT_MAP {
        Some(TileForm::PointMap)
    } else {
        None
    }
}

/// The shapes a tile is written in. One per kind that can be one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TileForm {
    /// A binned count, brushed with an `intervalX`.
    Histogram,
    /// A count per date in time order, clicked with a `toggleX`.
    TimeBars,
    /// [`RankedCategoryBars`], whose own emitter writes it.
    RankedBars,
    /// [`chart_kinds::point_map_tile`], over the tile's two columns rather
    /// than one — the form this module writes for a [`Tile`] whose
    /// [`Tile::paired_column`] answers.
    PointMap,
}

/// `tile` as one entry of a concat list, indented by `indent` spaces.
///
/// Written over [`Tile::drawn_column`] rather than [`Tile::column`], which are
/// the same name for every tile a resample did not touch. A timestamp's marks
/// name its bucket column, because that is the one with a band — the test that
/// reads the two apart is `a_timestamp_past_the_grid_ceiling_gets_a_tile`, and
/// `the_dates_tile_counts_in_time_order_and_drops_no_date` is the date beside
/// it, whose mark names the file's own column.
fn tile_yaml(tile: &Tile, look: &Look, indent: usize, width: u32, height: u32) -> String {
    match tile_form(tile.kind) {
        Some(TileForm::Histogram) => {
            histogram_tile_framed(tile.drawn_column(), look, indent, width, height)
        }
        Some(TileForm::TimeBars) => {
            time_bars_tile_framed(tile.drawn_column(), look, indent, width, height)
        }
        Some(TileForm::RankedBars) => {
            let mut out = RankedCategoryBars::new(tile.drawn_column())
                .with_sql_expr(look.sql_expr.clone())
                .with_size(width, height)
                .plot_yaml(SOURCE, SELECTION, indent);
            // The category's title, with its unit when the rule gives one.
            let pad = " ".repeat(indent + 2);
            let bare = yaml_string(tile.drawn_column());
            out = out.replacen(
                &format!("{pad}yLabel: {bare}\n"),
                &format!("{pad}yLabel: {}\n", look.title_or(&bare)),
                1,
            );
            // The category runs along y, so its format is y's; the count's axis writes none.
            out.push_str(&look.axis_lines(&" ".repeat(indent + 2), "y"));
            out
        }
        Some(TileForm::PointMap) => chart_kinds::point_map_tile_with_exprs(
            tile.drawn_column(),
            tile.sql_expr.as_deref(),
            tile.paired_column().unwrap_or_default(),
            tile.paired_sql_expr.as_deref(),
            indent,
            width,
            height,
            tile.backdrop,
            &tile.tooltip_columns,
        ),
        // Unreachable: a tile's kind came from `single_column_kinds` or from
        // `point_map_tile_for`, and a kind reaching here from either one
        // already has a form. Emitting an empty string rather than a
        // half-written plot is the answer that cannot produce a spec which
        // parses and draws something else.
        None => String::new(),
    }
}

/// Hero width weight in [`Dashboard::to_preview_spec`].
const PREVIEW_HERO_WIDTH: u32 = 300;
/// Hero height weight in [`Dashboard::to_preview_spec`].
const PREVIEW_HERO_HEIGHT: u32 = 380;
/// Compact gutter between the hero and stacked tiles in [`Dashboard::to_preview_spec`].
const PREVIEW_HERO_GUTTER: u32 = 16;
/// Stacked tile width weight in [`Dashboard::to_preview_spec`].
const PREVIEW_COLUMN_TILE_WIDTH: u32 = 220;
/// Stacked tile height weight in [`Dashboard::to_preview_spec`].
const PREVIEW_COLUMN_TILE_HEIGHT: u32 = 130;

/// [`tile_yaml`] trimmed for a small preview column: suppresses rotated y-axis
/// titles (`yLabel: null`) and bounds tick density so narrow preview tiles stay
/// legible without vertical text collisions.
fn preview_tile_yaml(tile: &Tile, look: &Look, indent: usize, width: u32, height: u32) -> String {
    let pad = " ".repeat(indent + 2);
    let mut out = tile_yaml(tile, look, indent, width, height);
    match tile_form(tile.kind) {
        Some(TileForm::Histogram) => {
            let _ = writeln!(out, "{pad}yLabel: null");
            // A log axis has a tick per decade, so a count there would only be
            // reported as having no effect.
            if !look.log_x {
                let _ = writeln!(out, "{pad}xTicks: 3");
            }
            let _ = writeln!(out, "{pad}yTicks: 3");
        }
        Some(TileForm::TimeBars) => {
            let _ = writeln!(out, "{pad}yLabel: null");
            let _ = writeln!(out, "{pad}yTicks: 3");
        }
        Some(TileForm::RankedBars) => {
            let bare = yaml_string(tile.drawn_column());
            let title = look.title_or(&bare);
            let old = format!("{pad}yLabel: {title}\n");
            let replacement = format!("{pad}yLabel: null\n{pad}xTicks: 3\n");
            if out.contains(&old) {
                out = out.replacen(&old, &replacement, 1);
            } else {
                let _ = writeln!(out, "{pad}yLabel: null");
                let _ = writeln!(out, "{pad}xTicks: 3");
            }
        }
        Some(TileForm::PointMap) | None => {}
    }
    out
}

/// What a generated tile writes of how its column's values are shown, from
/// [`Dashboard::look_of`]. The default writes nothing, which is how the tile forms
/// a chart kind builds stay as they were.
#[derive(Clone, Debug, Default)]
struct Look {
    /// The rule's tick format, on the axis the column is drawn on.
    tick_format: Option<String>,
    /// The divisor the column's bin applies, so the bins and ticks are in the unit the title
    /// names.
    scale: Option<Scale>,
    /// Optional DuckDB SQL expression reading a struct leaf field (e.g.
    /// `"category"."name"`).
    sql_expr: Option<String>,
    /// The axis title with its unit: `revenue (£bn)`.
    title: Option<String>,
    /// The run of years a year tile lists as its x domain.
    domain: Option<Vec<i64>>,
    /// Write `xGrid` and `yGrid` as Brightfield draws them, since Observable Plot draws no
    /// gridlines by default.
    grid: bool,
    /// What chose the format, for the tile's comment.
    chosen: Option<String>,
    /// Draw a histogram on a log x axis, as [`opens_on_log`] answers for its column.
    log_x: bool,
}

impl Look {
    /// The column's axis's title, quoted, or the column's own name when the rule gives no unit.
    fn title_or(&self, quoted_column: &str) -> String {
        self.title
            .as_deref()
            .map_or_else(|| quoted_column.to_string(), yaml_string)
    }

    /// The plot attributes for the column's axis (`axis` is `x` or `y`) and the gridlines, each
    /// at `pad`, the plot's own attribute indent.
    fn axis_lines(&self, pad: &str, axis: &str) -> String {
        let mut out = String::new();
        if let Some(format) = &self.tick_format {
            let _ = writeln!(out, "{pad}{axis}TickFormat: {}", yaml_string(format));
        }
        if self.grid {
            let _ = writeln!(out, "{pad}xGrid: true");
            let _ = writeln!(out, "{pad}yGrid: true");
        }
        out
    }

    /// What the column's bin reads: the column itself, quoted, or for a scaled column an
    /// expression dividing it, in the `{ sql: … }` form Mosaic's `bin` takes.
    fn bin_operand(&self, column: &str) -> String {
        match (&self.sql_expr, self.scale) {
            (None, None) => yaml_string(column),
            (Some(expr), None) => format!("{{ sql: {} }}", yaml_string(expr)),
            (expr, Some(scale)) => {
                let target = expr.as_deref().map_or_else(
                    || format!("\"{}\"", column.replace('"', "\"\"")),
                    str::to_owned,
                );
                let sql = format!("{target} / {}", divisor_text(scale.divisor));
                format!("{{ sql: '{}' }}", sql.replace('\'', "''"))
            }
        }
    }
}

/// A divisor as the bin's SQL writes it: `1e9` for a power of ten, the whole number otherwise.
fn divisor_text(divisor: f64) -> String {
    let exponent = divisor.log10().round();
    if (10f64.powf(exponent) - divisor).abs() < 0.5 {
        format!("1e{exponent}")
    } else {
        format!("{divisor:.0}")
    }
}

/// The ink the ghost layer is drawn in — the warm-grey border step of the
/// design system's generated grey scale,
/// [`meridian_design::scales::GRAY_LIGHT`].
///
/// A token rather than a hex constant, so a palette regeneration moves the ghost
/// with the rest of the chart's ink instead of leaving it behind. Spelled out
/// with [`meridian_design::colour::Rgba::hex`], which round-trips the scale's own
/// 8-bit channels exactly.
///
/// **Read once, here.** [`ghosted_histogram_body`] is the histogram device's
/// one reader of this token now — the registry's `binned-histogram` kind no
/// longer keeps its own copy of the same step, and [`histogram_tile`]'s
/// header says how the two routes reach it.
const GHOST_INK: meridian_design::colour::Rgba = meridian_design::scales::GRAY_LIGHT[7];

/// [`histogram_tile_sized`] written as `look` says: the bin over the scaled
/// expression, the title with its unit, a log axis, the tick format and the
/// gridlines.
fn histogram_tile_framed(
    column: &str,
    look: &Look,
    indent: usize,
    width: u32,
    height: u32,
) -> String {
    let pad = " ".repeat(indent);
    let title = look.title_or(&yaml_string(column));
    let mut out = String::new();
    let _ = writeln!(out, "{pad}- plot:");
    out.push_str(&ghosted_histogram_body(
        &format!("{pad}  "),
        &yaml_string(SOURCE),
        &look.bin_operand(column),
        Some((width, height)),
        true,
        Some(&title),
    ));
    if look.log_x {
        let _ = writeln!(out, "{pad}  xScale: log");
    }
    out.push_str(&look.axis_lines(&format!("{pad}  "), "x"));
    out
}

/// A measure's distribution, brushable, with **the unfiltered total kept behind
/// the filtered subset**.
///
/// The tile's own frame over the two-layer body's own function (private to
/// this crate): `xDomain: Fixed` so the bin edges are not re-derived from
/// whatever the *other* tiles left (the bars would move sideways under the
/// pointer and two frames of one column would not be comparable), plus the
/// tile's label and its declared size.
///
/// **This shares a body with the `binned-histogram` kind.** Until that shared
/// function existed, the device was written out twice — here as a tile, and
/// by the kind as a standalone document — held in step only by prose, and
/// prose does not redden. Now there is one function that writes the two
/// `rectY` layers, the ghost ink and the selection binding; this function
/// supplies it the tile's frame, and the kind supplies none of it, keeping
/// its own default size and unpinned axis.
#[must_use]
pub fn histogram_tile(column: &str, indent: usize) -> String {
    histogram_tile_sized(column, indent, TILE_WIDTH, TILE_HEIGHT)
}

/// [`histogram_tile`] at a declared size — the weight a constrained concat
/// shares its box out by. See [`HERO_WIDTH`].
#[must_use]
pub fn histogram_tile_sized(column: &str, indent: usize, width: u32, height: u32) -> String {
    histogram_tile_framed(column, &Look::default(), indent, width, height)
}

/// The ghosted two-layer histogram body: the two `rectY` layers over one table
/// and one `x: { bin: }` / `y: { count: }` transform, the ghost ink and the
/// crossfilter selection binding — shared by [`histogram_tile_sized`]'s
/// dashboard tile and the `binned-histogram` kind's registry block (private
/// to `chart_kinds`), so a change to either cannot leave the other silently
/// different.
///
/// The first layer reads `table` straight, with no `filterBy:` clause to
/// narrow it — the ghost, drawn in [`GHOST_INK`]; the second reads it through
/// `filterBy:` the shared selection and lands on top in the default mark ink.
/// They share the plot's
/// scales, so the count axis is fixed by the total and a brushed tile reads as
/// a fraction of the bars behind it. One filtered layer draws a perfectly good
/// histogram after a brush and gives the reader no way to see what fraction of
/// the data it is; `examples/rect-bin-count-ghost.yaml` is the same device
/// authored by hand.
///
/// `pad` is the indent of the `- mark:`/`- select:` list items, so a caller
/// nesting the body one level deeper (the tile, under its own `- plot:` line)
/// passes a deeper pad than one emitting it at a document's top level (the
/// kind, under its own bare `plot:` key). `table` and `column` arrive already
/// YAML-quoted, in whichever style the caller already used, so this function
/// does not decide a quoting convention for either route.
///
/// `size`, `fixed_x_domain` and `x_label` are the tile's own framing, each
/// independently optional: the registry kind passes `None`/`false`/`None` and
/// keeps its own default size and unpinned axis; [`histogram_tile_sized`]
/// supplies its own frame values instead, sized to the tile's declared box.
/// Plot attributes are
/// siblings of the layer list, so they sit at `pad`'s own indent — one level
/// shallower than each layer's own fields, one level deeper and they read as
/// more options on the last interactor, which is a spec that parses and does
/// something else.
pub(crate) fn ghosted_histogram_body(
    pad: &str,
    table: &str,
    column: &str,
    size: Option<(u32, u32)>,
    fixed_x_domain: bool,
    x_label: Option<&str>,
) -> String {
    let mut out = String::new();
    // The ghost, first so the subset covers it: the whole table, with no
    // `filterBy:` to narrow it.
    let _ = writeln!(out, "{pad}- mark: rectY");
    let _ = writeln!(out, "{pad}  data: {{ from: {table} }}");
    let _ = writeln!(out, "{pad}  x: {{ bin: {column} }}");
    let _ = writeln!(out, "{pad}  y: {{ count: }}");
    let _ = writeln!(out, "{pad}  fill: \"{}\"", GHOST_INK.hex());
    // The subset: the same transform, through the selection, in the mark ink a
    // layer binding no colour channel takes.
    let _ = writeln!(out, "{pad}- mark: rectY");
    let _ = writeln!(
        out,
        "{pad}  data: {{ from: {table}, filterBy: ${SELECTION} }}"
    );
    let _ = writeln!(out, "{pad}  x: {{ bin: {column} }}");
    let _ = writeln!(out, "{pad}  y: {{ count: }}");
    // The producer: dragging an x-range publishes it into the shared selection.
    let _ = writeln!(out, "{pad}- select: intervalX");
    let _ = writeln!(out, "{pad}  as: ${SELECTION}");
    if fixed_x_domain {
        let _ = writeln!(out, "{pad}xDomain: Fixed");
    }
    if let Some(label) = x_label {
        let _ = writeln!(out, "{pad}xLabel: {label}");
    }
    if let Some((width, height)) = size {
        let _ = writeln!(out, "{pad}width: {width}");
        let _ = writeln!(out, "{pad}height: {height}");
    }
    out
}

/// A dated column's rows **counted per date, in time order**, with the
/// unfiltered total kept behind the selected part.
///
/// One `barY` over a band of dates: `x:` names the column and `y: { count: }`
/// aggregates it, which is the pair
/// [`brightfield_spec::vocab::MarkKind::band_aggregate_axes`] lifts into one
/// `GROUP BY` and one `COUNT(*)`.
///
/// # The two things it deliberately does not write
///
/// **No `sort:`.** `brightfield-sql`'s `BarLowerer` orders a band aggregation
/// by its band column when no sort is lifted, so the omission is the
/// instruction: ascending on a column of dates is chronological. A
/// [`RankedCategoryBars`] over the same column would write `sort: { y: -x,
/// limit: 10 }` and hand back the ten busiest dates in descending order of
/// count — each bar true, the series gone.
///
/// **No `limit:`.** A cap is a legibility control over categories nobody can
/// rank; dropping the quiet days out of a time series leaves a picture that
/// reads as continuous and is not. A long series draws thin bars, and a thin
/// bar is still where that day was.
///
/// # The selection
///
/// `toggleX` publishes the clicked date into the shared selection and
/// `highlight` reads it back — the same part-of-whole device
/// [`crate::ranked_bars`] documents, in the other orientation, so the dates and
/// their positions are computed from the unfiltered table and no date can drop
/// off the axis by being selected against. There is deliberately no `filterBy:`
/// on the mark; that module's header says what one would cost.
#[must_use]
pub fn time_bars_tile(column: &str, indent: usize) -> String {
    time_bars_tile_sized(column, indent, TILE_WIDTH, TILE_HEIGHT)
}

/// [`time_bars_tile`] at a declared size. See [`histogram_tile_sized`].
#[must_use]
pub fn time_bars_tile_sized(column: &str, indent: usize, width: u32, height: u32) -> String {
    time_bars_tile_framed(column, &Look::default(), indent, width, height)
}

/// [`time_bars_tile_sized`] written as `look` says: the title with its unit, the
/// tick format, a year run's domain and the gridlines. The count's axis writes no
/// format: Plot's default already groups thousands, as Brightfield's does.
fn time_bars_tile_framed(
    column: &str,
    look: &Look,
    indent: usize,
    width: u32,
    height: u32,
) -> String {
    let pad = " ".repeat(indent);
    let col = yaml_string(column);
    let x_channel = match &look.sql_expr {
        Some(expr) => format!("{{ sql: {}, label: {col} }}", yaml_string(expr)),
        None => col.clone(),
    };
    let table = yaml_string(SOURCE);
    let mut out = String::new();
    let _ = writeln!(out, "{pad}- plot:");
    let _ = writeln!(out, "{pad}  - mark: barY");
    let _ = writeln!(out, "{pad}    data: {{ from: {table} }}");
    let _ = writeln!(out, "{pad}    x: {x_channel}");
    let _ = writeln!(out, "{pad}    y: {{ count: }}");
    // The producer: a click on a date's band publishes it into the selection.
    let _ = writeln!(out, "{pad}  - select: toggleX");
    let _ = writeln!(out, "{pad}    as: ${SELECTION}");
    // The consumer: the predicate lands inside the conditional SUM.
    let _ = writeln!(out, "{pad}  - select: highlight");
    let _ = writeln!(out, "{pad}    by: ${SELECTION}");
    // Plot attributes are siblings of `plot:`, so they sit at its indent — one
    // level deeper and they read as more options on the last interactor, which
    // is a spec that parses and does something else.
    let _ = writeln!(out, "{pad}  xLabel: {}", look.title_or(&col));
    let _ = writeln!(out, "{pad}  width: {width}");
    let _ = writeln!(out, "{pad}  height: {height}");
    if let Some(years) = &look.domain {
        let listed: Vec<String> = years.iter().map(i64::to_string).collect();
        let _ = writeln!(out, "{pad}  xDomain: [{}]", listed.join(", "));
    }
    out.push_str(&look.axis_lines(&format!("{pad}  "), "x"));
    out
}

/// The sentence written above a tile in the emitted spec: the column, what
/// decided its type, and the kind that came back.
///
/// **This is where AC-level "the rule is stated somewhere a reader can check
/// it" is discharged in the artefact.** A reader with the spec in front of them
/// can see that `amount` was binned because a label called it a currency
/// amount, and that `region` was ranked because no trusted label came back and
/// DuckDB stored it as text — [`role_of`]'s call, not restated here. A tile
/// written with a format says what chose it, and the scale its values are divided
/// by, and a histogram opened on a log axis says its tail chose that.
fn tile_comment(tile: &Tile, look: &Look) -> String {
    let because = match tile.chosen_by() {
        ChosenBy::Meaning { label, role } => {
            format!(
                "{label} is {}",
                match role {
                    ColumnRole::Measure => "a measure",
                    ColumnRole::Category => "a category",
                    ColumnRole::Neither => "not drawable",
                }
            )
        }
        ChosenBy::Storage { type_name } => {
            format!("no trusted label, and DuckDB stored it as {type_name}")
        }
        ChosenBy::CoordinatePair { latitude, rule } => {
            format!("a coordinate pair with {latitude}, found by its {rule}")
        }
    };
    // The step a resampled column is counted at is part of what the reader has
    // to be able to check: it is the difference between a count per day and a
    // count per year over the same instants, and it was chosen from the span
    // rather than written by anyone.
    let at = match tile.resampled() {
        Some(step) => format!(", counted by the {}", step.label()),
        None => String::new(),
    };
    let format = match &look.chosen {
        Some(chosen) => format!("; {chosen}"),
        None => String::new(),
    };
    let axis = if look.log_x {
        "; its long right tail chose a log axis"
    } else {
        ""
    };
    format!(
        "{}: {because} → {}{at}{format}{axis}",
        tile.column(),
        tile.kind()
    )
}

/// A YAML scalar that cannot be read as anything but a string.
///
/// JSON string syntax is a subset of YAML's double-quoted scalar syntax, so
/// `serde_json` is a correct quoter here — and it is what keeps a column named
/// `y`, `on` or `12:00` from arriving as a boolean, a number or a sexagesimal.
fn yaml_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_spec::{parse_spec, Format};

    fn column(name: &str, type_name: &str, distinct: u64) -> ColumnProfile {
        ColumnProfile {
            name: name.to_string(),
            type_name: type_name.to_string(),
            non_null: 100,
            nulls: 0,
            distinct,
            min: None,
            max: None,
            semantic: SemanticType::NotAsked,
            temporal: None,
            top: None,
            example: None,
            moments: None,
            distinct_approximate: false,
            top_values: Vec::new(),
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        }
    }

    fn labelled(name: &str, type_name: &str, distinct: u64, label: &str) -> ColumnProfile {
        ColumnProfile {
            semantic: SemanticType::Labelled {
                label: label.to_string(),
                confidence: 0.99,
                check: brightfield_engine::ValueCheck::Checked {
                    checked: 100,
                    failed: 0,
                },
            },
            ..column(name, type_name, distinct)
        }
    }

    /// A timestamp column spanning `min` to `max`, rendered the way
    /// `Session::profile_sources` renders a temporal minimum and maximum:
    /// `CAST(… AS VARCHAR)`.
    fn stamped(name: &str, min: &str, max: &str, distinct: u64) -> ColumnProfile {
        ColumnProfile {
            min: Some(min.to_string()),
            max: Some(max.to_string()),
            ..column(name, "TIMESTAMP", distinct)
        }
    }

    fn of(columns: &[ColumnProfile]) -> Dashboard {
        Dashboard::of(Path::new("/tmp/readings.csv"), columns)
    }

    /// **A tile per column** — the property this module exists for, over a
    /// table whose columns are of three different shapes.
    #[test]
    fn every_usable_column_gets_its_own_tile() {
        let dash = of(&[
            column("amount", "DOUBLE", 900),
            column("region", "VARCHAR", 4),
            column("day", "DATE", 30),
            column("weight", "BIGINT", 400),
        ]);
        let columns: Vec<&str> = dash.tiles().iter().map(Tile::column).collect();
        assert_eq!(columns, vec!["amount", "region", "day", "weight"]);
        assert!(dash.omitted().is_empty(), "{:?}", dash.omitted());
    }

    // -----------------------------------------------------------------
    // A coordinate pair draws one joint point-map tile, and both of its
    // columns keep the histogram every other column gets
    // -----------------------------------------------------------------

    /// A profiled column carrying a measured `min`/`max`, written as `DuckDB`'s
    /// own `CAST(min/max AS VARCHAR)` writes them, which is plain decimal text
    /// for these values.
    fn ranged(name: &str, distinct: u64, min: f64, max: f64) -> ColumnProfile {
        ColumnProfile {
            min: Some(min.to_string()),
            max: Some(max.to_string()),
            ..column(name, "DOUBLE", distinct)
        }
    }

    /// **The housing scenario in three columns**: `longitude` and `latitude`
    /// beside an ordinary measure, with no semantic label on the three — a
    /// `cargo test` binary carries no FineType bundle (see [`role_of`]'s
    /// callers), so the pair is found by column name, the tier the label
    /// defers to.
    ///
    /// The pair earns its joint map **and** each of its two columns keeps the
    /// histogram every other column gets. So three columns draw four tiles:
    /// the map at the position of the first coordinate the file names, then
    /// `longitude`, `latitude` and `housing_median_age` in the file's own
    /// order. The list is read back by column and by kind, and each
    /// coordinate's histogram is then looked for by name as well — the state
    /// this replaced, where the pair drew the map alone, differs from this one
    /// by two entries of a list, and a test that only counted tiles or only
    /// checked the map would pass over it.
    #[test]
    fn a_coordinate_pair_keeps_both_columns_own_tiles_beside_the_joint_map() {
        let dash = of(&[
            column("longitude", "DOUBLE", 900),
            column("latitude", "DOUBLE", 900),
            column("housing_median_age", "BIGINT", 52),
        ]);
        let kinds: Vec<(&str, ChartKindId)> = dash
            .tiles()
            .iter()
            .map(|t| (t.column(), t.kind()))
            .collect();
        assert_eq!(
            kinds,
            vec![
                ("longitude", chart_kinds::POINT_MAP),
                ("longitude", chart_kinds::BINNED_HISTOGRAM),
                ("latitude", chart_kinds::BINNED_HISTOGRAM),
                ("housing_median_age", chart_kinds::BINNED_HISTOGRAM),
            ],
            "{kinds:?}"
        );
        for coordinate in ["longitude", "latitude"] {
            assert!(
                dash.tiles()
                    .iter()
                    .any(|t| t.kind() == chart_kinds::BINNED_HISTOGRAM && t.column() == coordinate),
                "{coordinate} reached no histogram tile of its own, so the \
                 transposed grid has no row for it: {kinds:?}"
            );
        }
        assert_eq!(
            dash.tiles()
                .iter()
                .filter(|t| t.kind() == chart_kinds::POINT_MAP)
                .count(),
            1,
            "the pair drew more than one map: {kinds:?}"
        );
        assert_eq!(dash.tiles()[0].paired_column(), Some("latitude"));
        let hero = dash.hero_index().expect("four tiles stand a hero");
        assert_eq!(
            dash.tiles()[hero].kind(),
            chart_kinds::POINT_MAP,
            "the hero is tile {hero}, which is not the map: {kinds:?}"
        );
        assert!(dash.omitted().is_empty(), "{:?}", dash.omitted());
    }

    /// **The finetype label wins over a name that would answer differently.**
    ///
    /// `lon`/`lat` are named so the name tier alone would find them too, but
    /// this asks whether the label tier is consulted FIRST and reads its
    /// rule off [`Tile::chosen_by`] rather than its outcome alone.
    #[test]
    fn a_coordinate_pair_found_by_its_finetype_label_names_the_label_tier() {
        let dash = of(&[
            labelled("lon", "DOUBLE", 900, "geography.coordinate.longitude"),
            labelled("lat", "DOUBLE", 900, "geography.coordinate.latitude"),
        ]);
        // The joint map, then the two columns' own histograms.
        assert_eq!(dash.tiles().len(), 3, "{dash:?}");
        match dash.tiles()[0].chosen_by() {
            ChosenBy::CoordinatePair { latitude, rule } => {
                assert_eq!(latitude, "lat");
                assert_eq!(
                    *rule, "label",
                    "a labelled pair should not fall to the name tier"
                );
            }
            other => panic!("{other:?}"),
        }
    }

    /// **The joint tile takes the position of whichever column the table
    /// declares first** — here the latitude, so the pair's tile sits second,
    /// ahead of that column's own histogram, and `weight` keeps its own after
    /// both coordinates rather than before them.
    #[test]
    fn a_coordinate_pairs_tile_takes_the_position_of_whichever_column_comes_first() {
        let dash = of(&[
            column("region", "VARCHAR", 4),
            column("latitude", "DOUBLE", 900),
            column("longitude", "DOUBLE", 900),
            column("weight", "BIGINT", 400),
        ]);
        let kinds: Vec<(&str, ChartKindId)> = dash
            .tiles()
            .iter()
            .map(|t| (t.column(), t.kind()))
            .collect();
        assert_eq!(
            kinds,
            vec![
                ("region", crate::ranked_bars::KIND_ID),
                ("longitude", chart_kinds::POINT_MAP),
                ("latitude", chart_kinds::BINNED_HISTOGRAM),
                ("longitude", chart_kinds::BINNED_HISTOGRAM),
                ("weight", chart_kinds::BINNED_HISTOGRAM),
            ],
            "{kinds:?}"
        );
        assert_eq!(dash.tiles()[1].paired_column(), Some("latitude"));
    }

    /// **A lone coordinate column, with no partner, gets its own histogram —
    /// the fallback per-column path is unchanged.**
    #[test]
    fn a_lone_coordinate_column_still_gets_its_own_histogram() {
        let dash = of(&[column("longitude", "DOUBLE", 900)]);
        assert_eq!(dash.tiles().len(), 1);
        assert_eq!(dash.tiles()[0].kind(), chart_kinds::BINNED_HISTOGRAM);
        assert_eq!(dash.tiles()[0].paired_column(), None);
    }

    /// **A measured range alone never makes a pair.** Each table holds exactly
    /// one column that fits a latitude and one that fits only a longitude, and
    /// nothing else says they are coordinates: a rating beside a duration with
    /// the labels FineType gives them, the same two as plain numbers, and two
    /// unlabelled columns. Each column keeps its own histogram and no map is
    /// drawn.
    #[test]
    fn columns_whose_ranges_fit_degrees_are_not_a_coordinate_pair() {
        let with_label = |label: &str, profile: ColumnProfile| ColumnProfile {
            semantic: labelled("", "DOUBLE", 2, label).semantic,
            ..profile
        };
        let rating = || ranged("viewer_rating", 98, 0.03, 1.0);
        let duration = || ranged("duration_minutes", 5, 60.0, 180.0);
        let integer = "representation.numeric.integer_number";
        for table in [
            [
                with_label("representation.numeric.percentage", rating()),
                with_label(integer, duration()),
            ],
            [
                with_label("representation.numeric.decimal_number", rating()),
                with_label(integer, duration()),
            ],
            [rating(), duration()],
        ] {
            assert_eq!(coordinate_pair(&table), None, "{table:?}");
            let dash = of(&table);
            let columns: Vec<&str> = dash.tiles().iter().map(Tile::column).collect();
            assert_eq!(columns, vec!["viewer_rating", "duration_minutes"]);
            assert!(
                dash.tiles()
                    .iter()
                    .all(|t| t.kind() != chart_kinds::POINT_MAP),
                "two ordinary measures were paired into a map: {dash:?}"
            );
        }
    }

    /// **The count grid can never be a per-column tile**, and the reason is its
    /// slot declaration rather than a name checked here: two required slots
    /// cannot be filled by one column.
    ///
    /// The table below is exactly the one that would go wrong if this chooser
    /// asked whether a kind accepts the *table*: two categorical columns admit
    /// `count-grid`, which would then swallow both and leave the third column
    /// undrawn.
    #[test]
    fn a_kind_needing_two_columns_is_never_a_tile() {
        let dash = of(&[
            column("tier", "VARCHAR", 3),
            column("method", "VARCHAR", 4),
            column("region", "VARCHAR", 6),
        ]);
        assert_eq!(dash.tiles().len(), 3, "{dash:?}");
        for tile in dash.tiles() {
            assert_ne!(
                tile.kind(),
                chart_kinds::COUNT_GRID,
                "{}: a two-slot kind was chosen for one column",
                tile.column()
            );
        }
        assert!(!single_column_kinds()
            .iter()
            .any(|kind| kind.id == chart_kinds::COUNT_GRID));
    }

    /// **Every kind a lone column can fill has a tile form.** A kind added to
    /// the registry with one required slot and no arm in [`tile_form`] would be
    /// chosen for no column and nothing else would say so.
    #[test]
    fn every_kind_one_column_can_fill_has_a_tile_form() {
        for kind in chart_kinds::registry().kinds() {
            let required = kind.slots.iter().filter(|s| s.required).count();
            if required != 1 {
                continue;
            }
            // A place is read from a column by the kind's own offer, never
            // from the field type a profile gives, so no column of a generated
            // dashboard is one.
            if kind
                .slots
                .iter()
                .any(|s| s.required && s.accepts == [FieldType::Place])
            {
                continue;
            }
            assert!(
                tile_form(kind.id).is_some(),
                "{}: one column fills this kind's required slot, so it can be a \
                 per-column tile — but no tile form is written for it, so the \
                 generator will never choose it",
                kind.id
            );
        }
    }

    /// **The semantic type decides, not the storage type.** Two `BIGINT`
    /// columns, identical to DuckDB: one labelled a currency amount is binned,
    /// one labelled a securities identifier is left out.
    #[test]
    fn two_identical_bigints_get_different_answers_from_their_meaning() {
        let dash = of(&[
            labelled("amount", "BIGINT", 900, "finance.currency.amount"),
            labelled("lei", "BIGINT", 900, "finance.securities.lei"),
        ]);
        assert_eq!(dash.tiles().len(), 1, "{dash:?}");
        let tile = &dash.tiles()[0];
        assert_eq!(tile.column(), "amount");
        assert_eq!(tile.kind(), chart_kinds::BINNED_HISTOGRAM);
        assert_eq!(
            dash.omitted(),
            &[Omitted {
                column: "lei".to_string(),
                because: Omission::Identifies {
                    label: "finance.securities.lei".to_string()
                },
            }]
        );
    }

    /// A numeric column labelled a **category** is ranked rather than binned —
    /// a gender code, an ordinal. The storage type would have binned it. A year
    /// is the exception, counted in time order
    /// (`a_year_counts_in_time_order_and_lists_a_short_run`).
    #[test]
    fn a_number_labelled_a_category_is_ranked_not_binned() {
        let dash = of(&[labelled(
            "code",
            "BIGINT",
            12,
            "identity.person.gender_code",
        )]);
        let tile = &dash.tiles()[0];
        assert_eq!(tile.kind(), crate::ranked_bars::KIND_ID);
        assert_eq!(tile.field().ty, FieldType::Categorical);
        // …and without the label the same column is a measure.
        let bare = of(&[column("code", "BIGINT", 12)]);
        assert_eq!(bare.tiles()[0].kind(), chart_kinds::BINNED_HISTOGRAM);
    }

    /// **A daily series over more than two months gets a tile.**
    ///
    /// The case this rule was written for, end to end: ninety days is past the
    /// category ceiling, and the ceiling used to be applied to every
    /// non-binnable column — so the commonest column in a data file was handed
    /// back with *"no chart in this build fits it"*. It is now a tile, and the
    /// kind is the one that follows from the column holding dates.
    #[test]
    fn a_daily_series_over_more_than_two_months_gets_a_tile() {
        let dash = of(&[column("day", "DATE", 90)]);
        assert!(
            dash.omitted().is_empty(),
            "the date was left out: {:?}",
            dash.omitted()
        );
        let tile = dash.sole_tile().expect("one usable column is one tile");
        assert_eq!(tile.column(), "day");
        assert_eq!(tile.kind(), chart_kinds::COUNTS_OVER_TIME);
        assert_eq!(tile.field().ty, FieldType::Temporal);
        // The device follows from the column being dated, not from its width:
        // a decade of days answers the same as a fortnight.
        for width in [14, 3_650] {
            assert_eq!(
                of(&[column("day", "DATE", width)]).tiles()[0].kind(),
                chart_kinds::COUNTS_OVER_TIME,
                "{width} distinct days"
            );
        }
    }

    /// **The tile the date gets is a count per date in time order, uncapped**,
    /// and the spec says which rule chose it.
    ///
    /// The two absences are the device: a `sort:` would rank the dates by count
    /// and a `limit:` would drop the quiet ones, and either turns a series into
    /// a leaderboard. Asserted on the emitted source, because that is the
    /// artefact and it is where the mistake would be made.
    #[test]
    fn the_dates_tile_counts_in_time_order_and_drops_no_date() {
        let source = of(&[column("day", "DATE", 90)]).to_spec();
        assert!(source.contains("mark: barY"), "{source}");
        assert!(source.contains("x: \"day\""), "{source}");
        assert!(source.contains("y: { count: }"), "{source}");
        assert!(
            !source.contains("sort:"),
            "a sort would rank the dates by count and lose the series:\n{source}"
        );
        assert!(
            !source.contains("limit:"),
            "a limit would drop the quiet dates out of a series that reads as \
             continuous:\n{source}"
        );
        // It drives and reads the one shared selection, like every other tile.
        assert!(source.contains("select: toggleX"), "{source}");
        assert!(source.contains(&format!("by: ${SELECTION}")), "{source}");
        assert!(
            !source.contains("filterBy:"),
            "the selection reaches a band aggregation through `highlight`, \
             inside the conditional sum:\n{source}"
        );
        // And the reader holding the spec can see why this tile is this tile.
        assert!(
            source.contains(
                "# day: no trusted label, and DuckDB stored it as DATE → counts-over-time"
            ),
            "{source}"
        );
    }

    /// **A stored date keeps its time order even when a label calls it a
    /// category.** `datetime.*` answers [`ColumnRole::Category`], and restating
    /// the column as text to honour that would put a year of days back under
    /// the category ceiling — which is the omission this rule exists to end.
    #[test]
    fn a_dated_column_labelled_a_category_is_still_drawn_in_time_order() {
        let dash = of(&[labelled("day", "DATE", 365, "datetime.date.iso")]);
        assert!(dash.omitted().is_empty(), "{:?}", dash.omitted());
        let tile = dash.sole_tile().expect("a tile");
        assert_eq!(tile.kind(), chart_kinds::COUNTS_OVER_TIME);
        assert!(matches!(
            tile.chosen_by(),
            ChosenBy::Meaning {
                role: ColumnRole::Category,
                ..
            }
        ));
        // The label still gets to refuse the column outright — being stored as
        // a date does not make an identifier drawable.
        let refused = of(&[labelled("issued", "DATE", 900, "identity.government.ssn")]);
        assert!(refused.tiles().is_empty(), "{refused:?}");
    }

    /// **A timestamp past the ceiling gets a tile too**, which is the half of
    /// this rule that was excluded rather than solved: a `TIMESTAMP` reaches no
    /// kind of its own, so the column that draws is the bucket one
    /// [`crate::resample`] derives, and the tile is still *of* the timestamp.
    #[test]
    fn a_timestamp_past_the_grid_ceiling_gets_a_tile() {
        let dash = of(&[stamped(
            "observed",
            "2026-01-01 00:00:00",
            "2026-04-01 00:00:00",
            9_000,
        )]);
        assert!(
            dash.omitted().is_empty(),
            "the timestamp was left out: {:?}",
            dash.omitted()
        );
        let tile = dash.sole_tile().expect("one usable column is one tile");
        assert_eq!(tile.column(), "observed", "the tile is of the column");
        assert_eq!(tile.drawn_column(), "observed by day");
        assert_eq!(tile.kind(), chart_kinds::COUNTS_OVER_TIME);
        assert_eq!(tile.field().ty, FieldType::Temporal);
        assert_eq!(tile.resampled(), Some(Step::Day));
        // The device follows from the column being temporal, and the step from
        // its span — neither from how many distinct instants it holds.
        for distinct in [61, 9_000, 4_000_000] {
            let one = of(&[stamped(
                "observed",
                "2026-01-01 00:00:00",
                "2026-04-01 00:00:00",
                distinct,
            )]);
            let tile = one.sole_tile().expect("a tile");
            assert_eq!(tile.kind(), chart_kinds::COUNTS_OVER_TIME, "{distinct}");
            assert_eq!(tile.resampled(), Some(Step::Day), "{distinct}");
        }
    }

    /// **The timestamp's tile is the date's tile, over the bucket column** —
    /// the same two absences, the same interactors, and a `data:` block that
    /// declares where the bucket column comes from.
    #[test]
    fn the_timestamps_tile_is_the_dates_tile_over_the_bucket_column() {
        let source = of(&[stamped(
            "observed",
            "2026-01-01 00:00:00",
            "2026-04-01 00:00:00",
            9_000,
        )])
        .to_spec();
        assert!(source.contains("mark: barY"), "{source}");
        assert!(source.contains("x: \"observed by day\""), "{source}");
        assert!(source.contains("y: { count: }"), "{source}");
        assert!(
            !source.contains("sort:") && !source.contains("limit:"),
            "a sort would rank the days by count and a limit would drop the \
             quiet ones:\n{source}"
        );
        assert!(source.contains("select: toggleX"), "{source}");
        assert!(source.contains(&format!("by: ${SELECTION}")), "{source}");
        // The bucket column, declared: one strftime over the instant, projected
        // beside the file's own columns.
        assert!(
            source.contains(
                "SELECT *, strftime(CAST(\"observed\" AS TIMESTAMP), \
                 ''%Y-%m-%d'') AS \"observed by day\" FROM \"opened_rows\""
            ),
            "{source}"
        );
        // And the reader holding the spec is told the step it was counted at,
        // because a count per day and a count per year are different pictures
        // of the same instants.
        assert!(
            source.contains(
                "# observed: no trusted label, and DuckDB stored it as \
                 TIMESTAMP → counts-over-time, counted by the day"
            ),
            "{source}"
        );
        let parsed = parse_spec(&source, Format::Yaml)
            .unwrap_or_else(|e| panic!("the generated spec does not parse: {e}\n{source}"));
        assert!(
            parsed.warnings.is_empty(),
            "the generated spec warns: {:?}\n{source}",
            parsed.warnings
        );
    }

    /// **Every tile reads one table, however many columns the dashboard
    /// derived.**
    ///
    /// This is what the crossfilter rests on. A clause published by one tile is
    /// applied to every other, so a tile reading a table its siblings' lacks a
    /// column of would take their queries down with it — and the bucket column
    /// exists in exactly one place, which is why the file is read under a
    /// second name rather than the tiles being pointed at a second table.
    #[test]
    fn every_tile_reads_the_one_table_however_many_columns_are_derived() {
        let source = of(&[
            stamped(
                "observed",
                "2026-01-01 00:00:00",
                "2026-04-01 00:00:00",
                900,
            ),
            stamped("settled", "2026-01-01 00:00:00", "2030-01-01 00:00:00", 900),
            column("amount", "DOUBLE", 900),
            column("region", "VARCHAR", 4),
        ])
        .to_spec();
        let one = format!("from: {}", yaml_string(SOURCE));
        let reads = source.match_indices("from: ").count();
        assert!(reads > 0, "no mark reads anything:\n{source}");
        assert_eq!(
            source.matches(one.as_str()).count(),
            reads,
            "a tile reading anything but the one table breaks the \
             crossfilter:\n{source}"
        );
        // Two timestamps, two bucket columns, each at the step its own span
        // asked for — and both in the one projection list.
        assert!(
            source.contains("AS \"observed by day\"") && source.contains("AS \"settled by month\""),
            "{source}"
        );
        assert_eq!(source.matches("SELECT *,").count(), 1, "{source}");
    }

    /// A table with nothing to derive declares the file and nothing else, which
    /// is the shape every dashboard of measures, categories and dates keeps.
    #[test]
    fn a_table_with_nothing_to_derive_declares_the_file_and_nothing_else() {
        let source = of(&[column("amount", "DOUBLE", 900), column("day", "DATE", 90)]).to_spec();
        assert!(
            source.contains("data:\n  opened:\n    file: '/tmp/readings.csv'\n"),
            "{source}"
        );
        assert!(!source.contains("opened_rows"), "{source}");
    }

    /// The bucket column takes a name the table does not already carry, so the
    /// tile's mark binds the projection rather than the file's own column of
    /// that name.
    #[test]
    fn a_bucket_column_steps_aside_for_a_column_that_already_has_its_name() {
        let dash = of(&[
            stamped("t", "2026-01-01 00:00:00", "2026-04-01 00:00:00", 900),
            column("t by day", "VARCHAR", 4),
        ]);
        assert_eq!(dash.tiles()[0].drawn_column(), "t by day 2");
        let source = dash.to_spec();
        assert!(source.contains("AS \"t by day 2\""), "{source}");
    }

    /// A label still decides what a timestamp is *for*, and still cannot take
    /// its time order away — the rule `a_dated_column_labelled_a_category…`
    /// holds for a stored date, reaching a timestamp through the bucket column.
    #[test]
    fn a_timestamp_labelled_a_category_is_still_counted_in_time_order() {
        let mut profile = stamped("seen", "2026-01-01 00:00:00", "2026-04-01 00:00:00", 900);
        profile.semantic = labelled("seen", "TIMESTAMP", 900, "datetime.timestamp.iso").semantic;
        let dash = of(&[profile.clone()]);
        let tile = dash.sole_tile().expect("a tile");
        assert_eq!(tile.kind(), chart_kinds::COUNTS_OVER_TIME);
        assert_eq!(tile.resampled(), Some(Step::Day));
        // And a label that refuses the column outright still refuses it.
        profile.semantic = labelled("seen", "TIMESTAMP", 900, "technology.internet.url").semantic;
        let refused = of(&[profile]);
        assert!(refused.tiles().is_empty(), "{refused:?}");
    }

    /// A measure the storage cannot bin keeps the answer its type gives: the
    /// bin scheme is arithmetic and a `VARCHAR` has none, so `'$1,200.00'` is
    /// ranked rather than binned.
    #[test]
    fn a_measure_stored_as_text_is_not_binned() {
        let dash = of(&[labelled(
            "price",
            "VARCHAR",
            9,
            "finance.currency.amount_comma",
        )]);
        assert_eq!(dash.tiles()[0].kind(), crate::ranked_bars::KIND_ID);
    }

    /// **A label the column's own values contradict is not believed.** An
    /// `Unusable` verdict falls back to the storage type rather than acting on
    /// the label, so a `DOUBLE` mislabelled an email address is still binned.
    #[test]
    fn a_label_the_values_contradict_falls_back_to_the_storage_type() {
        let mut mislabelled = column("amount", "DOUBLE", 900);
        mislabelled.semantic = SemanticType::Unusable {
            label: "identity.person.email".to_string(),
            confidence: 0.98,
            checked: 100,
            failed: 100,
            first_failure: None,
        };
        let dash = of(&[mislabelled]);
        assert_eq!(dash.tiles()[0].kind(), chart_kinds::BINNED_HISTOGRAM);
        assert!(matches!(
            dash.tiles()[0].chosen_by(),
            ChosenBy::Storage { .. }
        ));
    }

    /// **The rule, arm by arm.** One representative label per branch of
    /// [`role_of_label`], so a re-write of the match that moved a family
    /// reddens here.
    #[test]
    fn the_rule_answers_these_labels_these_ways() {
        for (label, role) in [
            ("identity.person.height", ColumnRole::Measure),
            ("identity.person.gender", ColumnRole::Category),
            ("identity.person.email", ColumnRole::Neither),
            ("identity.government.ssn", ColumnRole::Neither),
            ("finance.currency.amount", ColumnRole::Measure),
            ("finance.currency.amount_comma", ColumnRole::Measure),
            ("finance.currency.currency_code", ColumnRole::Category),
            ("finance.rate.yield", ColumnRole::Measure),
            ("finance.securities.isin", ColumnRole::Neither),
            ("finance.banking.iban", ColumnRole::Neither),
            ("geography.coordinate.latitude", ColumnRole::Measure),
            ("geography.coordinate.geohash", ColumnRole::Neither),
            ("geography.location.country", ColumnRole::Category),
            ("geography.address.postal_code", ColumnRole::Category),
            ("datetime.date.iso", ColumnRole::Category),
            ("datetime.period.quarter", ColumnRole::Category),
            ("representation.numeric.percentage", ColumnRole::Measure),
            ("representation.file.file_size", ColumnRole::Measure),
            ("representation.file.mime_type", ColumnRole::Category),
            ("representation.boolean.terms", ColumnRole::Category),
            ("representation.discrete.ordinal", ColumnRole::Category),
            ("representation.text.word", ColumnRole::Category),
            ("representation.text.plain_text", ColumnRole::Neither),
            ("representation.identifier.uuid", ColumnRole::Neither),
            ("technology.internet.http_method", ColumnRole::Category),
            ("technology.internet.url", ColumnRole::Neither),
            ("technology.cryptographic.hash", ColumnRole::Neither),
            ("container.object.json", ColumnRole::Neither),
        ] {
            assert_eq!(role_of_label(label), Some(role), "{label}");
        }
        // A namespace this build has no rule for answers nothing, which leaves
        // the storage type in charge rather than guessing.
        assert_eq!(role_of_label("astronomy.star.magnitude"), None);
        assert_eq!(role_of_label("unqualified"), None);
    }

    /// **A column that would draw badly is left out, with its reason.** One
    /// distinct value, no values, a name that cannot be written, and a
    /// free-text column too wide to read as a category.
    #[test]
    fn a_column_that_would_draw_badly_is_omitted_with_a_reason() {
        let mut empty = column("spare", "VARCHAR", 4);
        empty.non_null = 0;
        empty.nulls = 100;
        let dash = of(&[
            column("version", "BIGINT", 1),
            empty,
            column("we\"ird", "DOUBLE", 900),
            column("notes", "VARCHAR", 900),
            column("amount", "DOUBLE", 900),
        ]);
        assert_eq!(
            dash.tiles().iter().map(Tile::column).collect::<Vec<_>>(),
            vec!["amount"]
        );
        let left: Vec<(&str, &Omission)> = dash
            .omitted()
            .iter()
            .map(|o| (o.column.as_str(), &o.because))
            .collect();
        assert_eq!(
            left,
            vec![
                ("version", &Omission::OneValue),
                ("spare", &Omission::NoValues),
                ("we\"ird", &Omission::NoPicture),
                ("notes", &Omission::NoPicture),
            ]
        );
    }

    /// An integer column of `rows` values from `min` to `max`, `distinct` of
    /// them different.
    fn whole(name: &str, rows: u64, distinct: u64, min: i64, max: i64) -> ColumnProfile {
        ColumnProfile {
            non_null: rows,
            min: Some(min.to_string()),
            max: Some(max.to_string()),
            ..column(name, "BIGINT", distinct)
        }
    }

    /// **A column that numbers the rows gets no tile**: 891 whole numbers from
    /// 1 to 891, one to a row. Its histogram is a flat block. The label
    /// FineType gives such a column says it is an integer, which makes it a
    /// measure, so the rule is asked whichever door chose the field.
    #[test]
    fn a_column_that_numbers_the_rows_is_omitted_with_a_reason() {
        let mut labelled_id = labelled(
            "PassengerId",
            "BIGINT",
            891,
            "representation.numeric.integer_number",
        );
        labelled_id.non_null = 891;
        labelled_id.min = Some("1".to_string());
        labelled_id.max = Some("891".to_string());
        let dash = of(&[
            labelled_id,
            // The approximate distinct count reads a little under the rows.
            whole("row", 891, 868, 0, 890),
            column("fare", "DOUBLE", 248),
        ]);
        assert_eq!(
            dash.tiles().iter().map(Tile::column).collect::<Vec<_>>(),
            vec!["fare"]
        );
        let left: Vec<(&str, &Omission)> = dash
            .omitted()
            .iter()
            .map(|o| (o.column.as_str(), &o.because))
            .collect();
        assert_eq!(
            left,
            vec![
                ("PassengerId", &Omission::NumbersRows),
                ("row", &Omission::NumbersRows),
            ]
        );
        assert!(
            dash.to_spec().contains("PassengerId: it numbers the rows"),
            "the written spec says why the column has no tile:\n{}",
            dash.to_spec()
        );
    }

    /// **A measure is not taken for a row number.** Each of these is an
    /// integer column that fails one part of the rule and keeps its histogram:
    /// a run with gaps, a range as long as the rows whose values repeat, a run
    /// shorter than the rows, a run of whole numbers stored as `DOUBLE`, a
    /// column with no measured ends, and one whose ends are a `HUGEINT`'s.
    #[test]
    fn an_integer_measure_keeps_its_histogram() {
        let mut stored_as_double = whole("score", 100, 100, 1, 100);
        stored_as_double.type_name = "DOUBLE".to_string();
        let mut ends_of_a_hugeint = whole("wide", 100, 100, 0, 0);
        ends_of_a_hugeint.type_name = "HUGEINT".to_string();
        ends_of_a_hugeint.min = Some(i128::MIN.to_string());
        ends_of_a_hugeint.max = Some(i128::MAX.to_string());
        let dash = of(&[
            whole("gapped", 100, 100, 1, 250),
            whole("repeating", 100, 60, 1, 100),
            whole("age", 891, 88, 0, 80),
            stored_as_double,
            column("unmeasured", "BIGINT", 100),
            ends_of_a_hugeint,
        ]);
        assert_eq!(
            dash.tiles().iter().map(Tile::column).collect::<Vec<_>>(),
            vec!["gapped", "repeating", "age", "score", "unmeasured", "wide"]
        );
        assert!(dash.omitted().is_empty(), "{:?}", dash.omitted());
    }

    /// Every column ends in exactly one of the two lists, so a reader counting
    /// tiles and omissions accounts for the whole table.
    #[test]
    fn every_column_is_either_a_tile_or_an_omission() {
        let columns = [
            column("amount", "DOUBLE", 900),
            column("version", "BIGINT", 1),
            column("region", "VARCHAR", 4),
            labelled("id", "VARCHAR", 900, "representation.identifier.uuid"),
            // A resampled column is named by the table's spelling here, not by
            // the bucket column's: the ledger accounts for the file's columns.
            stamped(
                "observed",
                "2026-01-01 00:00:00",
                "2026-04-01 00:00:00",
                900,
            ),
        ];
        let dash = of(&columns);
        assert_eq!(dash.tiles().len() + dash.omitted().len(), columns.len());
        let named: Vec<&str> = dash
            .tiles()
            .iter()
            .map(Tile::column)
            .chain(dash.omitted().iter().map(|o| o.column.as_str()))
            .collect();
        for c in &columns {
            assert!(named.contains(&c.name.as_str()), "{} vanished", c.name);
        }
    }

    /// **The generated spec parses, and every key it writes has a reader.**
    ///
    /// Not "it parses" — a spec full of options nothing reads also parses.
    /// `Unconsumed…` names a key that reaches no lowerer and no renderer, and a
    /// generator emitting one ships a chart that silently ignores half its own
    /// instructions.
    #[test]
    fn every_key_the_generated_spec_writes_has_a_reader() {
        let dash = of(&[
            column("amount", "DOUBLE", 900),
            column("region", "VARCHAR", 4),
            column("day", "DATE", 30),
            column("tier", "VARCHAR", 3),
            stamped(
                "observed",
                "2026-01-01 00:00:00",
                "2026-04-01 00:00:00",
                900,
            ),
        ]);
        let source = dash.to_spec();
        let parsed = parse_spec(&source, Format::Yaml)
            .unwrap_or_else(|e| panic!("the generated spec does not parse: {e}\n{source}"));
        let warnings: Vec<String> = parsed.warnings.iter().map(|w| format!("{w:?}")).collect();
        assert!(
            warnings.is_empty(),
            "the generated spec warns: {warnings:?}\n{source}"
        );
    }

    /// Every plot rect the emitted spec lays out into a box of `width` by
    /// `height`, in the order the composition places them.
    ///
    /// The spec's own layout engine rather than a second copy of its rules,
    /// which is the whole point: a claim about where the hero lands is a claim
    /// about what `brightfield_spec::layout` does with these weights.
    fn plot_rects(source: &str, width: f64, height: f64) -> Vec<brightfield_spec::layout::Rect> {
        use brightfield_spec::layout::{compute_layout, LayoutNode, Rect};
        let parsed = parse_spec(source, Format::Yaml)
            .unwrap_or_else(|e| panic!("the generated spec does not parse: {e}\n{source}"));
        let tree = compute_layout(&parsed.spec, Rect::new(0.0, 0.0, width, height));
        fn walk(node: &LayoutNode, out: &mut Vec<Rect>) {
            match node {
                LayoutNode::Plot { rect, .. } => out.push(*rect),
                LayoutNode::HConcat { children, .. } | LayoutNode::VConcat { children, .. } => {
                    for child in children {
                        walk(child, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        if let Some(root) = &tree {
            walk(root, &mut out);
        }
        out
    }

    /// **The hero takes the larger share of the page and the rest stack beside
    /// it** — read off the layout the emitted spec produces, not off the
    /// weights it declares.
    ///
    /// The two claims a picture cannot make, and this test walks both: the
    /// hero's width is [`HERO_SHARE`] of what the gutter leaves, and each
    /// stacked tile stands at one width and one height in one column to its
    /// right.
    #[test]
    fn the_hero_takes_the_larger_share_of_the_page() {
        let many: Vec<ColumnProfile> = (0..8)
            .map(|i| column(&format!("m{i}"), "DOUBLE", 900))
            .collect();
        let source = of(&many).to_spec();
        let (w, h) = (1000.0_f64, 700.0_f64);
        let rects = plot_rects(&source, w, h);
        assert_eq!(rects.len(), 8, "eight columns, eight plots:\n{source}");

        let gutter = f64::from(HERO_GUTTER);
        let residual = w - gutter;
        let hero = rects[0];
        assert!(
            (hero.width - f64::from(HERO_SHARE) * residual).abs() < 0.5,
            "the hero is {} wide of a {residual} residual, which is {:.4} of it \
             rather than the declared {HERO_SHARE}:\n{source}",
            hero.width,
            hero.width / residual
        );
        assert!(
            (hero.x - 0.0).abs() < 0.5 && (hero.height - h).abs() < 0.5,
            "the hero does not fill its column: {hero:?}"
        );

        let stacked = &rects[1..];
        let left = hero.x + hero.width + gutter;
        for (i, tile) in stacked.iter().enumerate() {
            assert!(
                (tile.x - left).abs() < 0.5,
                "tile {i} starts at {} rather than beside the hero at {left}",
                tile.x
            );
            assert!(
                (tile.width - stacked[0].width).abs() < 0.5
                    && (tile.height - stacked[0].height).abs() < 0.5,
                "tile {i} is {:?} where the first is {:?} — the column's tiles \
                 stand at one size",
                tile,
                stacked[0]
            );
        }
        let spanned: f64 = stacked.iter().map(|r| r.height).sum();
        assert!(
            (spanned - h).abs() < 0.5,
            "the seven tiles span {spanned} of the {h} their column offers"
        );
    }

    /// **The map's tile is the hero, wherever the file puts its coordinates**,
    /// and the plot order leads with it while the tile list stays in file
    /// order.
    #[test]
    fn the_plot_order_leads_with_the_hero() {
        let dash = of(&[
            column("amount", "DOUBLE", 900),
            column("weight", "DOUBLE", 900),
            column("latitude", "DOUBLE", 900),
            column("longitude", "DOUBLE", 900),
        ]);
        let filed: Vec<&str> = dash.tiles().iter().map(Tile::column).collect();
        assert_eq!(
            filed,
            vec!["amount", "weight", "longitude", "latitude", "longitude"],
            "the tile list stays in the file's own order, the pair's joint tile \
             where its first column sits and each coordinate's own after it"
        );
        assert_eq!(dash.hero_index(), Some(2));
        let drawn: Vec<&str> = dash.plot_order().iter().map(|t| t.column()).collect();
        assert_eq!(
            drawn,
            vec!["longitude", "amount", "weight", "latitude", "longitude"],
            "the composition places the hero first"
        );
        let stacked: Vec<&str> = dash.column_tiles().iter().map(|t| t.column()).collect();
        assert_eq!(stacked, vec!["amount", "weight", "latitude", "longitude"]);
    }

    /// **A table with no coordinate pair still opens as a hero beside a
    /// column**, and the hero is the generator's first tile.
    ///
    /// The fallback is decided rather than inherited from the tile order by
    /// accident, so it is asserted rather than left to
    /// `the_plot_order_leads_with_the_hero` to imply.
    #[test]
    fn a_table_with_no_coordinate_pair_makes_its_first_tile_the_hero() {
        let dash = of(&[
            column("sensor", "VARCHAR", 1),
            column("amount", "DOUBLE", 900),
            column("region", "VARCHAR", 4),
        ]);
        // `sensor` earns no tile at all, so the first *tile* and the first
        // column are deliberately different here.
        assert_eq!(dash.hero_index(), Some(0));
        assert_eq!(dash.plot_order()[0].column(), "amount");
    }

    /// **A dashboard of one tile has no column to stand a hero beside**, and
    /// is written the way it always was.
    #[test]
    fn a_single_tile_dashboard_is_not_a_pane_group() {
        let dash = of(&[column("amount", "DOUBLE", 900)]);
        assert_eq!(dash.hero_index(), None);
        assert!(dash.column_tiles().is_empty());
        let source = dash.to_spec();
        assert!(
            source.contains("vconcat:") && !source.contains("hspace"),
            "one tile is one row, with no gutter to leave:\n{source}"
        );
    }

    /// **[`HERO_GUTTER`] carries what two pane frames would have carried**,
    /// and it is derived from the chrome rather than tuned by eye.
    ///
    /// A pane takes `pane_content_inset` out of its own rect at both sides and
    /// stands a pane gap from the next, so two panes put
    /// `2 · pane_content_inset + pane_gap` between their content rects. The
    /// emitted source has no panes: it is one page whose hero takes
    /// `HERO_SHARE` of what the gutter leaves, so the gutter that reproduces
    /// that separation at that split is the line below. Move either chrome
    /// measurement and this reddens rather than the emitted source quietly
    /// crowding its column against its hero.
    #[test]
    fn the_gutter_carries_what_two_pane_frames_would_have() {
        let inset = brightfield_workbench::chrome::pane_content_inset();
        let gap = brightfield_workbench::behavior::TILE_GAP;
        let derived = (2.0 * HERO_SHARE * inset + gap) / (1.0 - HERO_SHARE);
        let declared = HERO_GUTTER as f32;
        assert!(
            (derived - declared).abs() < 0.5,
            "the declared gutter is {declared} where the chrome asks for \
             {derived:.2}: a pane inset of {inset} and a pane gap of {gap}"
        );
    }

    /// **One selection, declared once, driven and read by every tile.** This is
    /// the crossfilter wiring, asserted on the emitted source because that is
    /// where it would be missing.
    #[test]
    fn every_tile_drives_and_reads_the_one_shared_selection() {
        let dash = of(&[
            column("amount", "DOUBLE", 900),
            column("region", "VARCHAR", 4),
        ]);
        let source = dash.to_spec();
        assert_eq!(
            source
                .matches(&format!("{SELECTION}: {{ select: crossfilter }}"))
                .count(),
            1,
            "the selection is declared exactly once:\n{source}"
        );
        // Each tile publishes into it…
        assert_eq!(
            source.matches(&format!("as: ${SELECTION}")).count(),
            2,
            "every tile has to drive the selection:\n{source}"
        );
        // …and each consumes it, in the form its own kind consumes it in: the
        // histogram narrows, the ranking highlights (see `ranked_bars`).
        assert!(
            source.contains(&format!("filterBy: ${SELECTION}")),
            "{source}"
        );
        assert!(source.contains(&format!("by: ${SELECTION}")), "{source}");
    }

    /// **The denominator stays on the page, and the frame of reference with
    /// it.** A histogram tile is two layers: a ghost that never narrows and a
    /// subset read through the selection, over a pinned bin domain.
    ///
    /// Asserted on the emitted source because that is where the mistake is
    /// made — a `filterBy:` on the ghost, or a missing `xDomain`, both draw a
    /// perfectly good chart that has quietly rescaled itself. The raster
    /// arithmetic for the same device is
    /// `a_two_layer_spec_draws_the_filtered_subset_over_the_unfiltered_total`
    /// in `tests/ghosted_histogram.rs`.
    #[test]
    fn a_histogram_tile_keeps_the_total_behind_the_subset() {
        let source = of(&[column("amount", "DOUBLE", 900)]).to_spec();
        assert_eq!(
            source.matches("mark: rectY").count(),
            2,
            "one layer cannot show a subset AS a fraction of a total:\n{source}"
        );
        assert_eq!(
            source.matches("filterBy:").count(),
            1,
            "exactly one of the two layers narrows — the ghost is the whole \
             table or it is not a denominator:\n{source}"
        );
        // The ghost is the FIRST layer, so the subset is drawn over it.
        let ghost = source
            .find("mark: rectY")
            .expect("a layer to look at in the source above");
        let filtered = source.find("filterBy:").expect("the subset layer");
        assert!(ghost < filtered, "the subset must be drawn last:\n{source}");
        // Its ink is the design system's, not a literal — a palette
        // regeneration has to move it.
        assert!(
            source.contains(&format!("fill: \"{}\"", GHOST_INK.hex())),
            "{source}"
        );
        assert_eq!(
            GHOST_INK,
            meridian_design::scales::GRAY_LIGHT[7],
            "the ghost's ink is a scale step, so it cannot be typed by hand"
        );
        assert!(source.contains("xDomain: Fixed"), "{source}");
    }

    /// A number column whose profile carries `min` and `skew`.
    fn tailed(name: &str, min: f64, skew: f64) -> ColumnProfile {
        ColumnProfile {
            moments: Some(brightfield_engine::ColumnMoments {
                mean: 10.0,
                median: 5.0,
                upper_quartile: Some(15.0),
                p5: Some(min),
                lower_quartile: Some(2.0),
                p95: Some(50.0),
                skew: Some(skew),
                sd: Some(12.0),
                distinct: 900,
                min,
                max: 9_000.0,
                distribution: brightfield_engine::Distribution::Values(vec![(min, 1)]),
            }),
            ..column(name, "DOUBLE", 900)
        }
    }

    /// **A long right tail over positive values opens its histogram on a log
    /// axis, and the tile says so.** A column whose tail starts at zero, one
    /// with no long tail, one spanning less than a decade and one profiled
    /// with no moments each stay linear.
    #[test]
    fn a_long_tailed_histogram_opens_on_a_log_axis_and_says_why() {
        let log = of(&[tailed("amount", 1.0, 5.2)]).to_spec();
        assert_eq!(log.matches("xScale: log").count(), 1, "{log}");
        assert!(
            log.contains("→ binned-histogram; its long right tail chose a log axis"),
            "{log}"
        );
        let parsed = parse_spec(&log, Format::Yaml).expect("the generated spec parses");
        assert!(parsed.warnings.is_empty(), "{:?}\n{log}", parsed.warnings);

        for linear in [
            tailed("amount", 0.0, 5.2),
            tailed("amount", 1.0, 3.0),
            tailed("amount", 1_000.0, 5.2),
            column("amount", "DOUBLE", 900),
        ] {
            let spec = of(&[linear]).to_spec();
            assert!(spec.contains("mark: rectY"), "no histogram:\n{spec}");
            assert!(!spec.contains("xScale"), "{spec}");
            assert!(!spec.contains("log axis"), "{spec}");
        }
    }

    /// The compact preview asks a linear tile for three x ticks and a log tile
    /// for none: a log axis is ticked by decade, and the composition reports a
    /// count written on one as having no effect.
    #[test]
    fn a_preview_asks_no_tick_count_of_a_log_axis() {
        let spec = of(&[
            column("hero", "DOUBLE", 900),
            tailed("tailed", 1.0, 5.2),
            tailed("even", 1.0, 0.2),
        ])
        .to_preview_spec(3);
        assert_eq!(spec.matches("xScale: log").count(), 1, "{spec}");
        assert_eq!(spec.matches("xTicks: 3").count(), 1, "{spec}");
    }

    /// **The spec says why each tile is the tile it is**, and what it left out.
    /// The rule is checkable by a reader holding the artefact, not only by one
    /// holding this file.
    #[test]
    fn the_spec_states_the_rule_it_was_generated_by() {
        let dash = of(&[
            labelled("amount", "BIGINT", 900, "finance.currency.amount"),
            labelled("lei", "VARCHAR", 900, "finance.securities.lei"),
            column("region", "VARCHAR", 4),
        ]);
        let source = dash.to_spec();
        assert!(
            source.contains("# amount: finance.currency.amount is a measure → binned-histogram"),
            "{source}"
        );
        assert!(
            source.contains("# region: no trusted label, and DuckDB stored it as VARCHAR → ranked-category-bars"),
            "{source}"
        );
        assert!(
            source.contains("lei: finance.securities.lei — it identifies rather than describes"),
            "the omission and its reason belong in the spec the reader opens:\n{source}"
        );
    }

    /// **A year column counts per year in time order, whatever the category
    /// ceiling says**, and lists its run of years as its domain while the run is
    /// no longer than [`YEAR_RUN_CEILING`].
    #[test]
    fn a_year_counts_in_time_order_and_lists_a_short_run() {
        let year = |min: &str, max: &str, distinct: u64| ColumnProfile {
            min: Some(min.to_string()),
            max: Some(max.to_string()),
            ..labelled("year", "SMALLINT", distinct, YEAR_LABEL)
        };
        for distinct in [23, 400] {
            let dash = of(&[year("2001", "2024", distinct)]);
            assert_eq!(dash.tiles()[0].kind(), chart_kinds::COUNTS_OVER_TIME);
        }
        assert_eq!(
            year_run(&year("2001", "2003", 3)),
            Some(vec![2001, 2002, 2003])
        );
        assert_eq!(
            year_run(&year("1601", "1720", 120)).map(|r| r.len()),
            Some(120)
        );
        assert_eq!(year_run(&year("1601", "1721", 121)), None);
        assert_eq!(year_run(&year("2001.5", "2003", 3)), None);
        let source = of(&[year("2001", "2003", 3)]).to_spec();
        assert!(source.contains("xDomain: [2001, 2002, 2003]\n"), "{source}");
        assert!(source.contains("xTickFormat: \"d\"\n"), "{source}");
        assert!(parse_spec(&source, Format::Yaml).is_ok(), "{source}");
    }

    /// **A resampled timestamp writes no format and claims none**: its tile is
    /// drawn through the bucket column, which its label's format does not
    /// describe.
    #[test]
    fn a_resampled_timestamp_writes_no_format() {
        let at = ColumnProfile {
            semantic: labelled("at", "TIMESTAMP", 900, "datetime.timestamp.ctime").semantic,
            ..stamped("at", "2020-01-01 00:00:00", "2020-06-01 00:00:00", 900)
        };
        let dash = of(&[at]);
        assert!(
            dash.tiles()[0].resampled().is_some(),
            "fixture check: resampled"
        );
        assert!(
            dash.representation("at").tick_format.is_some(),
            "fixture check: a format"
        );
        let source = dash.to_spec();
        assert!(!source.contains("TickFormat"), "{source}");
        assert!(!source.contains("chose its format"), "{source}");
    }

    /// **A year stored as text lists no domain.** Its band is of words, and
    /// another Mosaic tool matches a listed domain by value, so the number
    /// 2001 would match no bar; the run is left to the data.
    #[test]
    fn a_year_stored_as_text_lists_no_domain() {
        let text_year = ColumnProfile {
            min: Some("2001".to_string()),
            max: Some("2003".to_string()),
            ..labelled("year", "VARCHAR", 3, YEAR_LABEL)
        };
        assert_eq!(year_run(&text_year), None);
        let dash = of(&[text_year]);
        assert_eq!(dash.tiles()[0].kind(), chart_kinds::COUNTS_OVER_TIME);
        let source = dash.to_spec();
        assert!(!source.contains("xDomain: ["), "{source}");
    }

    /// **A recorded preference is credited only when it chose the format.** One
    /// the rule passed over (it does not parse, or it is a date format on a
    /// number column) leaves the label credited.
    #[test]
    fn a_preference_is_credited_only_when_it_is_used() {
        let amount = ColumnProfile {
            min: Some("10".to_string()),
            max: Some("900".to_string()),
            ..labelled("amount", "DOUBLE", 900, "finance.currency.amount")
        };
        let comment = |prefer: crate::column_record::Prefer| {
            let fields = BTreeMap::from([(
                "amount".to_string(),
                FieldRecord {
                    prefer,
                    ..FieldRecord::default()
                },
            )]);
            let dash = of(std::slice::from_ref(&amount)).with_records(fields, false);
            let source = dash.to_spec();
            source
                .lines()
                .find(|l| l.contains("# amount:"))
                .unwrap_or_default()
                .to_string()
        };
        let used = comment(crate::column_record::Prefer {
            number_format: Some(",.0f".to_string()),
            ..Default::default()
        });
        assert!(
            used.contains("its recorded preference chose its format"),
            "{used}"
        );
        for prefer in [
            crate::column_record::Prefer {
                number_format: Some("not a format {".to_string()),
                ..Default::default()
            },
            crate::column_record::Prefer {
                date_format: Some("%Y".to_string()),
                ..Default::default()
            },
        ] {
            let passed_over = comment(prefer);
            assert!(
                passed_over.contains("finance.currency.amount chose its format"),
                "{passed_over}"
            );
        }
    }

    /// **A ranked category's title carries its unit** when the rule gives one.
    #[test]
    fn a_ranked_tile_titles_its_category_with_its_unit() {
        let dash = of(&[column("region", "VARCHAR", 4)]);
        let tile = &dash.tiles()[0];
        assert_eq!(tile.kind(), crate::ranked_bars::KIND_ID);
        let look = Look {
            title: Some("region (£)".to_string()),
            ..Look::default()
        };
        let yaml = tile_yaml(tile, &look, 4, TILE_WIDTH, TILE_HEIGHT);
        assert!(yaml.contains("      yLabel: \"region (£)\"\n"), "{yaml}");
        let plain = tile_yaml(tile, &Look::default(), 4, TILE_WIDTH, TILE_HEIGHT);
        assert!(plain.contains("      yLabel: \"region\"\n"), "{plain}");
    }

    /// **A tick format is written quoted, so YAML reads it back as the string
    /// it is**, whatever it looks like: a number, a word YAML reads as a
    /// boolean or a null, or a specifier that starts with an indicator.
    #[test]
    fn a_format_reads_back_as_written() {
        for format in [
            "d", ".1f", ",~f", "(,~f", "$,.2f", "%Y-%m-%d", ".0%", "~s", "y", "10", "True", "NULL",
        ] {
            let yaml = format!("k: {}", yaml_string(format));
            let back: std::collections::BTreeMap<String, String> =
                serde_yaml::from_str(&yaml).expect("the scalar parses");
            assert_eq!(back["k"], format, "{yaml}");
        }
        assert_eq!(divisor_text(1e9), "1e9");
        assert_eq!(divisor_text(1_048_576.0), "1048576");
    }

    /// A column name YAML would read as something other than a string survives
    /// into the spec, and the spec still parses.
    #[test]
    fn a_column_name_yaml_would_misread_survives() {
        for name in ["y", "on", "no", "12:00", "1.5", "null"] {
            let source = of(&[column(name, "DOUBLE", 900), column("tag", "VARCHAR", 4)]).to_spec();
            assert!(
                source.contains(&format!("bin: \"{name}\"")),
                "{name} was written bare:\n{source}"
            );
            assert!(
                parse_spec(&source, Format::Yaml).is_ok(),
                "{name} does not parse:\n{source}"
            );
        }
    }

    /// A path or a title carrying an apostrophe survives into the spec, and
    /// round-trips to the bytes it started as.
    #[test]
    fn an_apostrophe_in_the_path_survives_into_the_spec() {
        let dash = Dashboard::of(
            Path::new("/Users/hugh/Hugh's data.csv"),
            &[column("it's", "DOUBLE", 900)],
        );
        let source = dash.to_spec();
        let parsed = parse_spec(&source, Format::Yaml).expect("the generated spec parses");
        let declared = parsed
            .spec
            .data
            .get(SOURCE)
            .expect("the file is declared under the fixed key");
        assert_eq!(
            declared.kind,
            brightfield_spec::ast::DataSourceKind::File("/Users/hugh/Hugh's data.csv".to_string())
        );
        assert_eq!(
            parsed.spec.meta.and_then(|m| m.title),
            Some("Hugh's data.csv".to_string())
        );
    }

    /// A table with nothing drawable in it is a dashboard with no tiles — and
    /// it still knows why, which is what the caller turns into a sentence.
    #[test]
    fn a_table_with_nothing_drawable_has_no_tiles_and_says_why() {
        let dash = of(&[column("version", "BIGINT", 1), column("id", "VARCHAR", 900)]);
        assert!(dash.tiles().is_empty());
        assert_eq!(dash.omitted().len(), 2);
        assert!(dash.sole_tile().is_none());
        assert!(Dashboard::of(Path::new("/tmp/t.csv"), &[])
            .tiles()
            .is_empty());
    }

    /// The single-tile dashboard is the one the chart pane can host through a
    /// kind's module, and the block it carries is the kind's own — what that
    /// module rebuilds and compares against.
    #[test]
    fn a_one_column_table_carries_the_kinds_own_block() {
        let dash = of(&[column("amount", "DOUBLE", 900)]);
        let tile = dash.sole_tile().expect("one usable column is one tile");
        let kind = chart_kinds::find(tile.kind()).expect("the kind is in the registry");
        let binding = kind
            .bind(std::slice::from_ref(tile.field()))
            .expect("the field binds");
        assert_eq!(
            tile.block(),
            kind.spec(&binding, &kind.options()).expect("builds"),
            "the recorded block has to be the one the module rebuilds, or the \
             pane draws nothing"
        );
        // Two tiles is not one picture, so there is no sole tile to host.
        assert!(of(&[
            column("amount", "DOUBLE", 900),
            column("region", "VARCHAR", 4)
        ])
        .sole_tile()
        .is_none());
    }

    /// **A timestamp's tile draws bars, counted in pixels** — and the same bars
    /// the dates draw.
    ///
    /// The reason this is a raster reading and not a structural one is the
    /// whole card: a `TIMESTAMP` bound to a band axis produced a spec that
    /// parsed, lowered, executed and exited 0 with **no** bars on it. Every
    /// check short of the pixels passed on it.
    ///
    /// The comparison is against a `DATE` column over the same six days rather
    /// than against a number. Both dashboards draw six bands of the same
    /// counts, so the mark ink is the same ink — and a figure written into this
    /// comment would go stale the first time a bar's corner radius moved.
    #[test]
    fn a_resampled_timestamp_draws_the_bars_a_date_draws() {
        let dir = std::env::temp_dir().join(format!("bf-dashboard-ink-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory to write the fixtures into");
        let days = [
            "2020-01-01",
            "2020-01-01",
            "2020-01-02",
            "2020-01-03",
            "2020-01-03",
            "2020-01-06",
        ];
        let dates = dashboard_mark_ink(&dir, "DATE", &days.map(str::to_string));
        assert!(
            dates > 1_000,
            "the harness draws nothing at all, so nothing below is evidence"
        );
        let instants = days.map(|d| format!("{d} 00:00:00"));
        let stamps = dashboard_mark_ink(&dir, "TIMESTAMP", &instants);
        assert_eq!(
            stamps, dates,
            "a resampled timestamp draws bars a date does not, or none at all"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Pixels of default mark ink in the dashboard a one-column table of
    /// `values` opens as, with the column cast to `type_name`.
    ///
    /// Written out as a CSV and read back by the engine, so what is measured is
    /// the artefact [`Dashboard::to_spec`] emits — its `data:` block included,
    /// which is where the bucket column is declared and therefore where a
    /// resampled tile would fail to find its band.
    fn dashboard_mark_ink(dir: &Path, type_name: &str, values: &[String]) -> u64 {
        let csv = dir.join(format!("{type_name}.csv"));
        std::fs::write(&csv, format!("t\n{}\n", values.join("\n"))).expect("write the fixture");
        let profile = ColumnProfile {
            name: "t".to_string(),
            type_name: type_name.to_string(),
            non_null: values.len() as u64,
            nulls: 0,
            distinct: values.len() as u64,
            min: values.first().cloned(),
            max: values.last().cloned(),
            semantic: SemanticType::NotAsked,
            temporal: None,
            top: None,
            example: None,
            moments: None,
            distinct_approximate: false,
            top_values: Vec::new(),
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        };
        let source = Dashboard::of(&csv, std::slice::from_ref(&profile)).to_spec();
        let composed = crate::pipeline::compose_spec_str(&source, None)
            .unwrap_or_else(|e| panic!("{type_name}: {e}\n{source}"));
        let png = dir.join(format!("{type_name}.png"));
        crate::capture::capture_vello_only(composed, 1.0, &png).expect("export");
        let want = meridian_design::viz::MARK_DEFAULT_LIGHT;
        let want = [
            (want.r * 255.0).round() as i32,
            (want.g * 255.0).round() as i32,
            (want.b * 255.0).round() as i32,
        ];
        let img = image::open(&png).expect("open png").to_rgba8();
        img.pixels()
            .filter(|p| (0..3).all(|c| (i32::from(p.0[c]) - want[c]).abs() <= 20))
            .count() as u64
    }

    /// Auto-generated geographic point maps pick up to three inferred identity
    /// columns, preferring semantic name/label, city, and country fields before
    /// high-cardinality plain text, and emit them under `channels:` with zero
    /// parse warnings.
    #[test]
    fn point_map_tooltip_columns_prefers_semantic_identity_fields_before_plain_text() {
        let airports = vec![
            labelled(
                "id",
                "BIGINT",
                100,
                "representation.identifier.numeric_code",
            ),
            labelled("name", "VARCHAR", 100, "representation.text.plain_text"),
            labelled("city", "VARCHAR", 80, "geography.location.city"),
            labelled("country", "VARCHAR", 35, "geography.location.country"),
            column("iata", "VARCHAR", 90),
            labelled("icao", "VARCHAR", 98, "geography.transportation.icao_code"),
            labelled("latitude", "DOUBLE", 100, "geography.coordinate.latitude"),
            labelled("longitude", "DOUBLE", 100, "geography.coordinate.longitude"),
            column("altitude", "BIGINT", 90),
            column("dst", "VARCHAR", 7),
            column("type", "VARCHAR", 1),
            column("source", "VARCHAR", 1),
            column("__source_file", "VARCHAR", 2),
        ];
        assert_eq!(
            point_map_tooltip_columns(&airports, "longitude", "latitude"),
            vec!["name", "city", "country"]
        );

        let dash = of(&airports);
        let spec = dash.to_spec();
        let parsed = brightfield_spec::parse_spec(&spec, brightfield_spec::Format::Yaml)
            .expect("emitted point-map spec parses");
        assert!(
            parsed.warnings.is_empty(),
            "generated point map with tooltip channels must emit zero warnings: {:?}\n{spec}",
            parsed.warnings
        );
        assert!(
            spec.contains("channels:") && spec.contains("'name': 'name'"),
            "emitted spec carries inferred tooltip channels:\n{spec}"
        );

        // Semantic FineType labels outrank column order and high-cardinality
        // plain text even when the column names themselves are opaque.
        let semantic_only = vec![
            labelled("c_notes", "VARCHAR", 100, "representation.text.plain_text"),
            labelled("c_country", "VARCHAR", 30, "geography.location.country"),
            labelled("c_city", "VARCHAR", 70, "geography.location.city"),
            labelled("c_entity", "VARCHAR", 95, "representation.text.entity_name"),
            labelled("lon", "DOUBLE", 100, "geography.coordinate.longitude"),
            labelled("lat", "DOUBLE", 100, "geography.coordinate.latitude"),
        ];
        assert_eq!(
            point_map_tooltip_columns(&semantic_only, "lon", "lat"),
            vec!["c_entity", "c_city", "c_country"]
        );

        // High-cardinality plain text fills remaining slots (up to 3) after
        // semantic identity fields, while low-cardinality non-identity columns
        // and reserved lift keys (`param`, `selection`) are skipped.
        let with_fallback = vec![
            column("lon", "DOUBLE", 100),
            column("lat", "DOUBLE", 100),
            column("kind", "VARCHAR", 3),
            column("param", "VARCHAR", 99),
            column("selection", "VARCHAR", 99),
            column("notes", "VARCHAR", 90),
            column("country", "VARCHAR", 15),
            column("label", "VARCHAR", 100),
        ];
        assert_eq!(
            point_map_tooltip_columns(&with_fallback, "lon", "lat"),
            vec!["label", "country", "notes"]
        );

        // Short-text columns labelled `representation.text.word` still match
        // name-based tiers, while technical/code labels remain excluded.
        let with_word_label = vec![
            labelled("uuid", "VARCHAR", 100, "representation.identifier.uuid"),
            labelled(
                "country_code",
                "VARCHAR",
                35,
                "geography.location.country_code",
            ),
            labelled("name", "VARCHAR", 100, "representation.text.word"),
            labelled("city", "VARCHAR", 80, "representation.text.word"),
            labelled("lon", "DOUBLE", 100, "geography.coordinate.longitude"),
            labelled("lat", "DOUBLE", 100, "geography.coordinate.latitude"),
        ];
        assert_eq!(
            point_map_tooltip_columns(&with_word_label, "lon", "lat"),
            vec!["name", "city"]
        );

        // Numeric-only geographic tables emit no extra tooltip channels.
        let numeric_only = vec![
            column("longitude", "DOUBLE", 100),
            column("latitude", "DOUBLE", 100),
            column("reading", "DOUBLE", 80),
        ];
        assert!(point_map_tooltip_columns(&numeric_only, "longitude", "latitude").is_empty());
    }
}
