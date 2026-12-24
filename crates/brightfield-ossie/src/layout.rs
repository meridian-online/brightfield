//! Role-banded layout of a model: events on the left, entities on the right,
//! snapshots, bridges, references and unclear tables in a row below.
//!
//! No text measurement and no UI framework: card sizes are fixed or derived from
//! line counts, coordinates are whole pixels, and every tie breaks by name, so the
//! same model always yields the same layout whatever order its datasets came in.

use std::collections::{BTreeMap, BTreeSet};

use meridian_design::spacing;

use crate::model::{Dataset, DecidedBy, Field, Grade, Model, Relationship, Role, Verified};

/// Which region of the canvas a card sits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Band {
    Events,
    Entities,
    Below,
}

/// One column shown in a card's compact preview on the model diagram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardColumn {
    pub name: String,
    pub finetype: Option<String>,
    pub is_join_key: bool,
    pub is_primary_key: bool,
}

/// A placed dataset, whole pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub dataset: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub band: Band,
    /// Up to four prioritised columns shown in the card preview.
    pub columns: Vec<CardColumn>,
    /// Number of dataset fields omitted from `columns`.
    pub more_columns: usize,
    /// Top Y coordinate (whole layout pixels) of the `Open grid` footer row, when shown.
    pub open_grid_y: Option<f64>,
}

/// A drawn join: its text and a chain of cubic Beziers, each `[control1, control2, end]`
/// after the first point (four points, or seven when it turns in the lane below the bands).
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeLabel {
    pub relationship: String,
    pub text: String,
    pub grade: Grade,
    /// Whether the join is a proposal still waiting on the analyst ([`is_proposal`]), drawn as one.
    pub proposal: bool,
    pub cardinality: String,
    pub match_pct: Option<f64>,
    pub warning_count: u64,
    pub has_fanout: bool,
    pub points: Vec<(f64, f64)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelLayout {
    pub width: f64,
    pub height: f64,
    pub cards: Vec<Card>,
    pub edges: Vec<EdgeLabel>,
}

/// One row of the list view.
#[derive(Debug, Clone, PartialEq)]
pub enum ListRow {
    /// A possible join between placed tables, waiting on the analyst.
    Review {
        relationship: String,
        edge_text: String,
    },
    /// A placed table. Its folded tables follow it as [`ListRow::Folded`] rows.
    Table {
        role: Role,
        /// Whether discovery called the role by little ([`Dataset::role_is_marginal`]).
        marginal: bool,
        name: String,
        /// The tables this one is combined from.
        parts: Vec<String>,
        /// The combined table this one is a part of.
        combined_into: Option<String>,
        rows: Option<u64>,
        key: Vec<String>,
        fields: usize,
        /// Datasets folded into this one.
        folded: Vec<String>,
        /// Names of the joins this table takes part in.
        joins: Vec<String>,
    },
    /// A table folded into another, listed under its host's row.
    Folded { name: String, into: String },
    /// A table left out of the model, in a group of its own at the end of the list.
    LeftOut { name: String, role: Role },
}

/// Whether `r` is a proposal waiting on the analyst: a possible join that discovery decided. A
/// possible join the analyst kept stays graded possible, as evidence, but is no longer one.
#[must_use]
pub fn is_proposal(r: &Relationship) -> bool {
    r.meta.grade == Grade::Possible && r.meta.decided_by == DecidedBy::Dovetail
}

const MARGIN: f64 = spacing::SPACE_8 as f64;
const CARD_WIDTH: f64 = 236.0;
const HEADER_HEIGHT: f64 = 32.0;
const LINE_HEIGHT: f64 = spacing::ROW_DENSE as f64;
const CARD_PAD: f64 = spacing::SPACE_5 as f64;
const MAX_CARD_COLUMNS: usize = 4;
const ROW_GAP: f64 = spacing::SPACE_6 as f64;
/// Space between the two upper bands: wider than the widest join label drawn on it
/// (a self-explaining join pill with keys, cardinality, match rate, and proposal status),
/// so a label never covers a card. Layout cannot measure text, so this is an estimate
/// with room to spare.
const BAND_GAP: f64 = 300.0;
/// Inset of the first and last edge port from a card's side.
const PORT_INSET: f64 = 8.0;
/// How far an edge to the row below runs sideways before turning down.
const TURN: f64 = 60.0;
/// How far an edge to the row below keeps heading down as it leaves and enters the lane.
const LANE_DIP: f64 = 12.0;
/// Clearance of the first and last lane from the upper cards and from the row.
const LANE_INSET: f64 = 8.0;
/// Space between the upper bands and the row below.
const ROW_BAND_GAP: f64 = spacing::SPACE_9 as f64;
/// How far a same-band edge swings out beyond its cards.
const SWING: f64 = spacing::SPACE_9 as f64;

fn placed(d: &Dataset) -> bool {
    !d.meta.excluded && d.meta.folded_into.is_none()
}

fn band_of(role: Role) -> Band {
    match role {
        Role::Event => Band::Events,
        Role::Entity => Band::Entities,
        Role::Snapshot | Role::Bridge | Role::Reference | Role::Unclear => Band::Below,
    }
}

fn folded_into<'a>(model: &'a Model, host: &str) -> Vec<&'a str> {
    let mut v: Vec<&str> = model
        .datasets
        .iter()
        .filter(|d| !d.meta.excluded && d.meta.folded_into.as_deref() == Some(host))
        .map(|d| d.name.as_str())
        .collect();
    v.sort_unstable();
    v
}

/// Joins whose two ends are both placed and distinct.
fn drawn_joins<'a>(model: &'a Model, names: &BTreeSet<&str>) -> Vec<&'a Relationship> {
    let mut v: Vec<&Relationship> = model
        .relationships
        .iter()
        .filter(|r| {
            r.from != r.to && names.contains(r.from.as_str()) && names.contains(r.to.as_str())
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

fn placed_names(model: &Model) -> BTreeSet<&str> {
    model
        .datasets
        .iter()
        .filter(|d| placed(d))
        .map(|d| d.name.as_str())
        .collect()
}

/// `customer_id = customer_id  N:1`; composite keys join their columns with `, `.
pub fn edge_text(r: &Relationship) -> String {
    format!(
        "{} = {}  {}",
        r.from_columns.join(", "),
        r.to_columns.join(", "),
        r.meta.cardinality
    )
}

/// `7 tables · 6 joins · 1 possible · 1 unclear`, counted among placed tables.
pub fn summary(model: &Model) -> String {
    let names = placed_names(model);
    let joins = drawn_joins(model, &names);
    // Counted as the review queue counts them, so a kept possible join leaves the count.
    let possible = joins.iter().filter(|r| is_proposal(r)).count();
    let unclear = model
        .datasets
        .iter()
        .filter(|d| placed(d) && d.meta.role == Role::Unclear)
        .count();
    format!(
        "{} {} · {} {} · {possible} possible · {unclear} unclear",
        names.len(),
        if names.len() == 1 { "table" } else { "tables" },
        joins.len(),
        if joins.len() == 1 { "join" } else { "joins" },
    )
}

const ROLE_ORDER: [Role; 6] = [
    Role::Entity,
    Role::Event,
    Role::Snapshot,
    Role::Bridge,
    Role::Reference,
    Role::Unclear,
];

/// Review rows for the proposals ([`is_proposal`]) first, then tables grouped by role, by name
/// within a role, each followed by the tables folded into it, then the tables left out.
pub fn list_rows(model: &Model) -> Vec<ListRow> {
    let names = placed_names(model);
    let joins = drawn_joins(model, &names);
    let mut rows: Vec<ListRow> = joins
        .iter()
        .filter(|r| is_proposal(r))
        .map(|r| ListRow::Review {
            relationship: r.name.clone(),
            edge_text: edge_text(r),
        })
        .collect();
    for role in ROLE_ORDER {
        let mut group: Vec<&Dataset> = model
            .datasets
            .iter()
            .filter(|d| placed(d) && d.meta.role == role)
            .collect();
        group.sort_by(|a, b| a.name.cmp(&b.name));
        for d in group {
            rows.push(ListRow::Table {
                role,
                marginal: d.role_is_marginal(),
                name: d.name.clone(),
                parts: d
                    .meta
                    .combination
                    .as_ref()
                    .map(|c| c.parts.clone())
                    .unwrap_or_default(),
                combined_into: d.meta.combined_into.clone(),
                rows: d.meta.rows,
                key: d.primary_key.clone(),
                fields: d.fields.len(),
                folded: folded_into(model, &d.name)
                    .into_iter()
                    .map(String::from)
                    .collect(),
                joins: joins
                    .iter()
                    .filter(|r| r.from == d.name || r.to == d.name)
                    .map(|r| r.name.clone())
                    .collect(),
            });
            for folded in folded_into(model, &d.name) {
                rows.push(ListRow::Folded {
                    name: folded.to_string(),
                    into: d.name.clone(),
                });
            }
        }
    }
    // A table folded into one that is not placed has no host row to stand under.
    let mut orphans: Vec<&Dataset> = model
        .datasets
        .iter()
        .filter(|d| {
            !d.meta.excluded
                && d.meta
                    .folded_into
                    .as_deref()
                    .is_some_and(|host| !names.contains(host))
        })
        .collect();
    orphans.sort_by(|a, b| a.name.cmp(&b.name));
    for d in orphans {
        rows.push(ListRow::Folded {
            name: d.name.clone(),
            into: d.meta.folded_into.clone().unwrap_or_default(),
        });
    }
    let mut left_out: Vec<&Dataset> = model.datasets.iter().filter(|d| d.meta.excluded).collect();
    left_out.sort_by(|a, b| a.name.cmp(&b.name));
    for d in left_out {
        rows.push(ListRow::LeftOut {
            name: d.name.clone(),
            role: d.meta.role,
        });
    }
    rows
}

/// Whether `label` names a non-generic semantic FineType type rather than a
/// plain storage representation (text, numeric, or boolean).
fn is_semantic_finetype(label: &str) -> bool {
    let trimmed = label.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("representation.text.")
        || lower.starts_with("representation.numeric.")
        || lower.starts_with("representation.boolean.")
    {
        return false;
    }
    let leaf = lower.rsplit('.').next().unwrap_or(&lower);
    !matches!(
        leaf,
        "plain_text"
            | "string"
            | "text"
            | "word"
            | "integer"
            | "integer_number"
            | "decimal"
            | "decimal_number"
            | "float"
            | "boolean"
            | "binary"
    )
}

/// Select up to [`MAX_CARD_COLUMNS`] preview columns for `d` in deterministic
/// priority order: active/proposed join keys, then primary keys, then non-generic
/// FineType semantic columns, then remaining columns in field order.
fn card_columns<'a>(model: &'a Model, d: &'a Dataset) -> (Vec<CardColumn>, usize) {
    let mut touching: Vec<&Relationship> = model
        .relationships
        .iter()
        .filter(|r| r.from == d.name || r.to == d.name)
        .collect();
    touching.sort_by(|a, b| a.name.cmp(&b.name));

    let mut join_key_order: Vec<&str> = Vec::new();
    let mut join_key_set: BTreeSet<&str> = BTreeSet::new();
    for r in touching {
        let cols: Vec<&str> = if r.from == d.name && r.to == d.name {
            r.from_columns
                .iter()
                .chain(r.to_columns.iter())
                .map(String::as_str)
                .collect()
        } else if r.from == d.name {
            r.from_columns.iter().map(String::as_str).collect()
        } else {
            r.to_columns.iter().map(String::as_str).collect()
        };
        for col in cols {
            if join_key_set.insert(col) {
                join_key_order.push(col);
            }
        }
    }

    let pk_set: BTreeSet<&str> = d.primary_key.iter().map(String::as_str).collect();
    let field_by_name =
        |name: &str| -> Option<&'a Field> { d.fields.iter().find(|f| f.name == name) };

    let mut columns = Vec::with_capacity(MAX_CARD_COLUMNS.min(d.fields.len()));
    let mut seen: BTreeSet<&'a str> = BTreeSet::new();
    let mut push_field = |f: &'a Field| {
        if columns.len() >= MAX_CARD_COLUMNS || !seen.insert(f.name.as_str()) {
            return;
        }
        columns.push(CardColumn {
            name: f.name.clone(),
            finetype: f.meta.finetype.clone(),
            is_join_key: join_key_set.contains(f.name.as_str()),
            is_primary_key: pk_set.contains(f.name.as_str()),
        });
    };

    for name in join_key_order {
        if let Some(f) = field_by_name(name) {
            push_field(f);
        }
    }
    for name in &d.primary_key {
        if let Some(f) = field_by_name(name) {
            push_field(f);
        }
    }
    for f in &d.fields {
        if f.meta.finetype.as_deref().is_some_and(is_semantic_finetype) {
            push_field(f);
        }
    }
    for f in &d.fields {
        push_field(f);
    }

    let more_columns = d.fields.len().saturating_sub(columns.len());
    (columns, more_columns)
}

fn format_match_pct(pct: f64, complete: bool) -> String {
    let clamped = if complete {
        pct.clamp(0.0, 100.0)
    } else {
        pct.clamp(0.0, 99.9)
    };
    let rounded = if complete {
        (clamped * 10.0).round() / 10.0
    } else {
        ((clamped * 10.0).round() / 10.0).min(99.9)
    };
    if (rounded - rounded.round()).abs() < 0.05 {
        format!("{rounded:.0}%")
    } else {
        format!("{rounded:.1}%")
    }
}

fn edge_pill_text(r: &Relationship, match_pct: Option<f64>) -> String {
    let left = r.from_columns.join(", ");
    let right = r.to_columns.join(", ");
    let complete = r.meta.evidence.value_overlap >= 1.0 && r.meta.evidence.orphans == 0;
    match match_pct {
        Some(pct) => format!(
            "{left} = {right} \u{b7} {} \u{b7} {}",
            r.meta.cardinality,
            format_match_pct(pct, complete)
        ),
        None => format!("{left} = {right} \u{b7} {}", r.meta.cardinality),
    }
}

fn build_card(model: &Model, d: &Dataset, x: f64, y: f64, band: Band) -> Card {
    let (columns, more_columns) = card_columns(model, d);
    let folded_line = usize::from(!folded_into(model, &d.name).is_empty());
    let has_open_grid = d.has_own_table();
    let has_footer = has_open_grid || more_columns > 0;
    let footer_y = y + HEADER_HEIGHT + LINE_HEIGHT * (1 + columns.len() + folded_line) as f64;
    let lines = 1 + columns.len() + folded_line + usize::from(has_footer);
    let height = HEADER_HEIGHT + LINE_HEIGHT * lines as f64 + CARD_PAD;
    Card {
        dataset: d.name.clone(),
        x,
        y,
        width: CARD_WIDTH,
        height,
        band,
        columns,
        more_columns,
        open_grid_y: has_open_grid.then_some(footer_y),
    }
}

fn rank(b: Band) -> u8 {
    match b {
        Band::Events => 0,
        Band::Entities => 1,
        Band::Below => 2,
    }
}

pub fn layout(model: &Model) -> ModelLayout {
    let names = placed_names(model);
    let joins = drawn_joins(model, &names);
    let mut degree: BTreeMap<&str, usize> = BTreeMap::new();
    for r in &joins {
        *degree.entry(r.from.as_str()).or_default() += 1;
        *degree.entry(r.to.as_str()).or_default() += 1;
    }

    let mut by_band: BTreeMap<u8, Vec<&Dataset>> = BTreeMap::new();
    for d in model.datasets.iter().filter(|d| placed(d)) {
        by_band
            .entry(rank(band_of(d.meta.role)))
            .or_default()
            .push(d);
    }
    for v in by_band.values_mut() {
        v.sort_by(|a, b| {
            let da = degree.get(a.name.as_str()).copied().unwrap_or(0);
            let db = degree.get(b.name.as_str()).copied().unwrap_or(0);
            db.cmp(&da).then_with(|| a.name.cmp(&b.name))
        });
    }

    let mut cards = Vec::new();
    let mut top_bottom = MARGIN;
    let mut right = MARGIN;
    for (band, x) in [
        (Band::Events, MARGIN),
        (Band::Entities, MARGIN + CARD_WIDTH + BAND_GAP),
    ] {
        let mut y = MARGIN;
        for d in by_band.get(&rank(band)).into_iter().flatten() {
            let card = build_card(model, d, x, y, band);
            let height = card.height;
            cards.push(card);
            y += height + ROW_GAP;
        }
        if y > MARGIN {
            top_bottom = top_bottom.max(y - ROW_GAP);
            right = right.max(x + CARD_WIDTH);
        }
    }
    let below = by_band.get(&2).map(Vec::as_slice).unwrap_or_default();
    let below_y = if top_bottom > MARGIN {
        top_bottom + ROW_BAND_GAP
    } else {
        MARGIN
    };
    let mut x = MARGIN;
    let mut bottom = top_bottom.max(MARGIN);
    for d in below {
        let card = build_card(model, d, x, below_y, Band::Below);
        let height = card.height;
        cards.push(card);
        bottom = bottom.max(below_y + height);
        x += CARD_WIDTH + ROW_GAP;
        right = right.max(x - ROW_GAP);
    }

    let at = |name: &str| cards.iter().find(|c| c.dataset == name).unwrap();
    // Each join leaves one card and enters another by a side chosen from their bands.
    struct Join<'a> {
        r: &'a Relationship,
        s: &'a Card,
        e: &'a Card,
        sides: (Side, Side),
    }
    let planned: Vec<Join> = joins
        .iter()
        .map(|r| {
            let (a, b) = (at(&r.from), at(&r.to));
            // The card in the earlier band starts the edge; within a band, the many side.
            let (s, e) = if rank(a.band) <= rank(b.band) {
                (a, b)
            } else {
                (b, a)
            };
            let sides = match (s.band, e.band) {
                (Band::Events, Band::Events) => (Side::Left, Side::Left),
                (Band::Entities, Band::Entities) => (Side::Right, Side::Right),
                (Band::Below, Band::Below) => (Side::Bottom, Side::Bottom),
                (Band::Events, Band::Entities) => (Side::Right, Side::Left),
                // To the row below: leave by the side facing the gap between the bands.
                (Band::Events, Band::Below) => (Side::Right, Side::Top),
                (_, Band::Below) => (Side::Left, Side::Top),
                _ => (Side::Left, Side::Right),
            };
            Join { r, s, e, sides }
        })
        .collect();
    // Every edge on a card side gets its own port, in the order of where the other end
    // lies, so edges fan out instead of converging on one point and their labels part.
    let ports = |card: &Card, side: Side| -> Vec<usize> {
        let mut on: Vec<(usize, f64)> = planned
            .iter()
            .enumerate()
            .filter_map(|(i, j)| {
                let other = if j.s.dataset == card.dataset && j.sides.0 == side {
                    j.e
                } else if j.e.dataset == card.dataset && j.sides.1 == side {
                    j.s
                } else {
                    return None;
                };
                let along = match side {
                    Side::Left | Side::Right => other.y + other.height / 2.0,
                    Side::Top | Side::Bottom => other.x + other.width / 2.0,
                };
                Some((i, along))
            })
            .collect();
        on.sort_by(|a, b| {
            a.1.total_cmp(&b.1)
                .then_with(|| planned[a.0].r.name.cmp(&planned[b.0].r.name))
        });
        on.into_iter().map(|(i, _)| i).collect()
    };
    let port = |card: &Card, side: Side, edge: usize| -> (f64, f64) {
        let on = ports(card, side);
        let k = on.iter().position(|&i| i == edge).unwrap() as f64;
        let frac = (k + 1.0) / (on.len() as f64 + 1.0);
        match side {
            Side::Left | Side::Right => {
                let x = if side == Side::Left {
                    card.x
                } else {
                    card.x + card.width
                };
                (
                    x,
                    card.y + PORT_INSET + ((card.height - 2.0 * PORT_INSET) * frac).round(),
                )
            }
            Side::Top | Side::Bottom => {
                let y = if side == Side::Top {
                    card.y
                } else {
                    card.y + card.height
                };
                (card.x + (card.width * frac).round(), y)
            }
        }
    };
    // Joins to the row below each get their own run down the gap and their own lane,
    // in the order of where they land, so no two share a segment.
    let mut to_row: Vec<(usize, f64)> = planned
        .iter()
        .enumerate()
        .filter(|(_, j)| j.sides.1 == Side::Top)
        .map(|(i, j)| (i, port(j.e, Side::Top, i).0))
        .collect();
    to_row.sort_by(|a, b| {
        a.1.total_cmp(&b.1)
            .then_with(|| planned[a.0].r.name.cmp(&planned[b.0].r.name))
    });
    let edges = planned
        .iter()
        .enumerate()
        .map(|(i, j)| {
            let measured =
                j.r.meta.verified != Verified::Unmeasured || j.r.meta.evidence.child_rows > 0;
            let match_pct =
                measured.then(|| (j.r.meta.evidence.value_overlap * 100.0).clamp(0.0, 100.0));
            let has_fanout = j.r.meta.evidence.parent_duplicates > 0
                || matches!(j.r.meta.cardinality.as_str(), "N:M" | "M:N" | "1:N");
            let raw_warnings =
                j.r.meta
                    .evidence
                    .orphans
                    .saturating_add(j.r.meta.evidence.parent_duplicates);
            let warning_count = if j.r.meta.warning.is_some() {
                raw_warnings.max(1)
            } else {
                raw_warnings
            };
            EdgeLabel {
                relationship: j.r.name.clone(),
                text: edge_pill_text(j.r, match_pct),
                grade: j.r.meta.grade,
                proposal: is_proposal(j.r),
                cardinality: j.r.meta.cardinality.clone(),
                match_pct,
                warning_count,
                has_fanout,
                points: route(
                    (port(j.s, j.sides.0, i), j.sides.0),
                    (port(j.e, j.sides.1, i), j.sides.1),
                    (
                        to_row.iter().position(|&(k, _)| k == i).unwrap_or(0),
                        to_row.len(),
                    ),
                ),
            }
        })
        .collect();

    ModelLayout {
        width: right + MARGIN,
        height: bottom + MARGIN,
        cards,
        edges,
    }
}

/// Which side of a card an edge meets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

/// `[start, control1, control2, end]` between two ports (a join to the row below is
/// two such curves end to end, seven points), each leaving its card square to
/// the side it sits on.
fn route(
    from: ((f64, f64), Side),
    to: ((f64, f64), Side),
    slot: (usize, usize),
) -> Vec<(f64, f64)> {
    let ((a, sa), (b, sb)) = (from, to);
    match (sa, sb) {
        // Round the band's outer side, or under the row below.
        (Side::Left, Side::Left) => vec![a, (a.0 - SWING, a.1), (b.0 - SWING, b.1), b],
        (Side::Right, Side::Right) => vec![a, (a.0 + SWING, a.1), (b.0 + SWING, b.1), b],
        (Side::Bottom, Side::Bottom) => vec![a, (a.0, a.1 + SWING), (b.0, b.1 + SWING), b],
        // Across the gap between the two upper bands.
        (Side::Right, Side::Left) => {
            let dx = ((b.0 - a.0) / 2.0).round();
            vec![a, (a.0 + dx, a.1), (b.0 - dx, b.1), b]
        }
        // Out into the gap, down it to the lane between the upper bands and the row,
        // then along the lane and into the top of a card in the row. Two curves
        // joined at the lane, so the sweep sideways happens below every upper card
        // and cannot cut across the stacked cards of either column.
        (Side::Right, Side::Top) => down_the_gap(a, b, Side::Right, slot),
        _ => down_the_gap(a, b, Side::Left, slot),
    }
}

/// Two joined cubics, seven points, from a port out into the gap, down it, along a
/// lane and into `b`, the top of a card in the row below. `slot` is this join's place
/// `(k, n)` among the `n` joins to the row: the k-th takes the k-th of `n` evenly
/// spaced runs down the gap and the k-th of `n` lanes between the upper bands' lowest
/// cards and the row, as ports are spaced on a card side.
fn down_the_gap(
    a: (f64, f64),
    b: (f64, f64),
    leaving: Side,
    slot: (usize, usize),
) -> Vec<(f64, f64)> {
    let frac = (slot.0 as f64 + 1.0) / (slot.1 as f64 + 1.0);
    let (gap_left, sign) = if leaving == Side::Right {
        (a.0, 1.0)
    } else {
        (a.0 - BAND_GAP, -1.0)
    };
    let q = (
        gap_left + (BAND_GAP * frac).round(),
        b.1 - ROW_BAND_GAP + LANE_INSET + ((ROW_BAND_GAP - 2.0 * LANE_INSET) * frac).round(),
    );
    let out = TURN.min((q.0 - a.0).abs());
    let dip = ((b.1 - q.1) / 2.0).round().min(LANE_DIP);
    vec![
        a,
        (a.0 + sign * out, a.1),
        (q.0, q.1 - TURN),
        q,
        (q.0, q.1 + dip),
        (b.0, b.1 - dip),
        b,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        DatasetMeta, Evidence, Field, FieldMeta, ModelMeta, RelationshipMeta, Verified,
    };

    fn field(name: &str, finetype: Option<&str>) -> Field {
        Field {
            name: name.to_string(),
            expression_sql: name.to_string(),
            dialects: Vec::new(),
            dialects_only: false,
            extras: BTreeMap::new(),
            datatype: None,
            meta: FieldMeta {
                finetype: finetype.map(str::to_string),
                decided_by: DecidedBy::Dovetail,
                other: serde_json::Map::new(),
            },
            other_extensions: Vec::new(),
        }
    }

    fn dataset(name: &str, role: Role, primary_key: Vec<&str>, fields: Vec<Field>) -> Dataset {
        Dataset {
            name: name.to_string(),
            description: None,
            metrics: Vec::new(),
            extras: BTreeMap::new(),
            source: format!("{name}.csv"),
            primary_key: primary_key.into_iter().map(str::to_string).collect(),
            fields,
            meta: DatasetMeta {
                role,
                role_evidence: Vec::new(),
                role_scores: None,
                folded_into: None,
                fold_column: None,
                combined_into: None,
                combination: None,
                excluded: false,
                decided_by: DecidedBy::Dovetail,
                source_file: format!("{name}.csv"),
                source_part: None,
                rows: Some(33_237),
                other: serde_json::Map::new(),
            },
            other_extensions: Vec::new(),
        }
    }

    fn base_model(datasets: Vec<Dataset>, relationships: Vec<Relationship>) -> Model {
        Model {
            name: "test".to_string(),
            description: None,
            metrics: Vec::new(),
            extras: BTreeMap::new(),
            datasets,
            relationships,
            meta: ModelMeta {
                generator: "test".to_string(),
                pass: Some("full".to_string()),
                typing: None,
                sample_rows: None,
                rejected: Vec::new(),
                skipped_sources: Vec::new(),
                other: serde_json::Map::new(),
            },
            other_extensions: Vec::new(),
        }
    }

    #[test]
    fn card_columns_order_join_keys_then_pk_then_finetype_then_remaining_capped_at_four() {
        let orders = dataset(
            "orders",
            Role::Event,
            vec!["id"],
            vec![
                field("notes", Some("representation.text.plain_text")),
                field("country", Some("geography.location.country")),
                field("id", Some("representation.numeric.integer_number")),
                field("country_code", Some("representation.text.word")),
                field("alpha", None),
                field("beta", None),
                field("gamma", None),
            ],
        );
        let countries = dataset(
            "countries",
            Role::Entity,
            vec!["code"],
            vec![field("code", None)],
        );
        let rel = Relationship {
            name: "orders_countries".to_string(),
            from: "orders".to_string(),
            to: "countries".to_string(),
            from_columns: vec!["country_code".to_string()],
            to_columns: vec!["code".to_string()],
            meta: RelationshipMeta {
                grade: Grade::Likely,
                evidence: Evidence {
                    value_overlap: 1.0,
                    orphans: 0,
                    child_rows: 100,
                    child_type: None,
                    parent_type: None,
                    types_agree: true,
                    name_similarity: 0.9,
                    parent_duplicates: 0,
                    other: serde_json::Map::new(),
                },
                cardinality: "N:1".to_string(),
                verified: Verified::Full,
                decided_by: DecidedBy::Dovetail,
                warning: None,
                materialised_step: None,
                join_kind: None,
                prefix: None,
                left_clean_step: None,
                right_clean_step: None,
                key_cleaning: None,
                other: serde_json::Map::new(),
            },
            extras: BTreeMap::new(),
            other_extensions: Vec::new(),
        };

        let model = base_model(vec![orders, countries], vec![rel]);
        let laid = layout(&model);
        let card = laid
            .cards
            .iter()
            .find(|c| c.dataset == "orders")
            .expect("orders card");

        assert_eq!(card.columns.len(), 4);
        assert_eq!(card.more_columns, 3);
        assert!(card.open_grid_y.is_some());
        assert_eq!(
            card.columns,
            vec![
                CardColumn {
                    name: "country_code".to_string(),
                    finetype: Some("representation.text.word".to_string()),
                    is_join_key: true,
                    is_primary_key: false,
                },
                CardColumn {
                    name: "id".to_string(),
                    finetype: Some("representation.numeric.integer_number".to_string()),
                    is_join_key: false,
                    is_primary_key: true,
                },
                CardColumn {
                    name: "country".to_string(),
                    finetype: Some("geography.location.country".to_string()),
                    is_join_key: false,
                    is_primary_key: false,
                },
                CardColumn {
                    name: "notes".to_string(),
                    finetype: Some("representation.text.plain_text".to_string()),
                    is_join_key: false,
                    is_primary_key: false,
                },
            ]
        );
    }

    #[test]
    fn edge_label_carries_keys_cardinality_match_pct_and_warning_count() {
        let orders = dataset(
            "orders",
            Role::Event,
            vec!["id"],
            vec![field("id", None), field("customer_id", None)],
        );
        let customers = dataset(
            "customers",
            Role::Entity,
            vec!["id"],
            vec![field("id", None)],
        );
        let rel = Relationship {
            name: "orders_customers".to_string(),
            from: "orders".to_string(),
            to: "customers".to_string(),
            from_columns: vec!["customer_id".to_string()],
            to_columns: vec!["id".to_string()],
            meta: RelationshipMeta {
                grade: Grade::Likely,
                evidence: Evidence {
                    value_overlap: 0.935,
                    orphans: 13,
                    child_rows: 200,
                    child_type: None,
                    parent_type: None,
                    types_agree: true,
                    name_similarity: 0.9,
                    parent_duplicates: 2,
                    other: serde_json::Map::new(),
                },
                cardinality: "N:1".to_string(),
                verified: Verified::Full,
                decided_by: DecidedBy::Dovetail,
                warning: Some("13 orders rows now point at no customers row".to_string()),
                materialised_step: None,
                join_kind: None,
                prefix: None,
                left_clean_step: None,
                right_clean_step: None,
                key_cleaning: None,
                other: serde_json::Map::new(),
            },
            extras: BTreeMap::new(),
            other_extensions: Vec::new(),
        };
        let unmeasured = Relationship {
            name: "orders_customers_unmeasured".to_string(),
            meta: RelationshipMeta {
                evidence: Evidence {
                    value_overlap: 0.0,
                    orphans: 0,
                    child_rows: 0,
                    parent_duplicates: 0,
                    ..rel.meta.evidence.clone()
                },
                verified: Verified::Unmeasured,
                warning: None,
                ..rel.meta.clone()
            },
            ..rel.clone()
        };

        let model = base_model(vec![orders, customers], vec![rel, unmeasured]);
        let laid = layout(&model);

        let measured_edge = laid
            .edges
            .iter()
            .find(|e| e.relationship == "orders_customers")
            .expect("measured edge");
        assert_eq!(
            measured_edge.text,
            "customer_id = id \u{b7} N:1 \u{b7} 93.5%"
        );
        assert_eq!(measured_edge.cardinality, "N:1");
        assert_eq!(measured_edge.match_pct, Some(93.5));
        assert_eq!(measured_edge.warning_count, 15);
        assert!(measured_edge.has_fanout);

        let unmeasured_edge = laid
            .edges
            .iter()
            .find(|e| e.relationship == "orders_customers_unmeasured")
            .expect("unmeasured edge");
        assert_eq!(unmeasured_edge.text, "customer_id = id \u{b7} N:1");
        assert_eq!(unmeasured_edge.match_pct, None);
        assert_eq!(unmeasured_edge.warning_count, 0);
        assert!(!unmeasured_edge.has_fanout);

        // Near-complete overlap or positive orphan count must never round up to 100%.
        assert_eq!(format_match_pct(100.0, true), "100%");
        assert_eq!(format_match_pct(99.97, false), "99.9%");
        assert_eq!(format_match_pct(100.0, false), "99.9%");
    }
}
