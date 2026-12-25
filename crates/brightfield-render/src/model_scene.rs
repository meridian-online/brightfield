//! Ossie model scene — draws a [`brightfield_ossie::ModelLayout`] into a vello scene.
//!
//! Cards carry a role marker (outlined when the role is marginal), the table's name, its thousands-formatted row and field
//! counts, up to four prioritised column preview rows (join keys tinted with the
//! semantic source wash and compact FineType leaf tags on the right), an optional
//! `+ name` line when references are folded into it, and a footer row with
//! `+<N> more columns` and `Open grid`. Joins are cubic curves between cards with a
//! self-explaining label pill on the curve (`left = right · cardinality · match%`):
//! a likely join is solid, a possible one is dashed in the Neutral role's ink and says
//! so in its pill, a join with fan-out wears a Danger badge, and a join carrying an
//! unmatched-row warning wears a Warning badge.
//!
//! With a selection, everything not connected to it is flattened to the dimmed ink:
//! a card becomes a plate of it with its words knocked out, an edge and its pill the
//! same. [`hit_test`] and [`hit_test_detailed`] answer from the same geometry the
//! scene draws.

use brightfield_ossie::{Card, EdgeLabel, Grade, Model, ModelLayout, Role};
use kurbo::{
    Affine, BezPath, Circle, CubicBez, Line, ParamCurve, ParamCurveExtrema, Point, Rect, Stroke,
};
use meridian_design::{semantic, viz};
use peniko::{Color, Fill};
use vello::Scene;

use crate::ink::ink;
use crate::text::{
    draw_heading, draw_text, measure_heading_width, measure_width, TextAnchor, LABEL_SIZE,
};

/// What the analyst has picked on the canvas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    Dataset(String),
    Relationship(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelFocus {
    pub selected: Option<Selection>,
}

/// Which horizontal edge of a card or column preview row a `+` connector port sits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortSide {
    Left,
    Right,
}

/// Fine-grained hit target under a pointer coordinate on the model diagram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelHit {
    /// A join edge's label pill.
    Relationship(String),
    /// A card's `Open grid` footer action.
    CardOpenGrid(String),
    /// A `+` connector port on the left or right edge of a card or preview column.
    CardPort {
        dataset: String,
        column: Option<String>,
        side: PortSide,
    },
    /// One of a card's preview column rows.
    CardColumn { dataset: String, column: String },
    /// Anywhere else inside a dataset card.
    Dataset(String),
}

impl ModelHit {
    fn dataset_name(&self) -> Option<&str> {
        match self {
            ModelHit::Relationship(_) => None,
            ModelHit::CardOpenGrid(d)
            | ModelHit::CardPort { dataset: d, .. }
            | ModelHit::CardColumn { dataset: d, .. }
            | ModelHit::Dataset(d) => Some(d.as_str()),
        }
    }
}

/// Current hover target on the interactive model diagram.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelHover {
    pub hovered: Option<ModelHit>,
}

/// Active rubber-band drag wire while connecting two tables or columns to create a join.
#[derive(Debug, Clone, PartialEq)]
pub struct DragWire {
    pub from_dataset: String,
    pub from_column: Option<String>,
    pub from_pos: (f64, f64),
    pub cursor_pos: (f64, f64),
    pub hover_target: Option<(String, Option<String>)>,
}

const NAME_SIZE: f32 = 13.0;
const TAG_SIZE: f32 = 10.0;
const MARKER: f64 = 8.0;
/// The outline of a marginal role's marker.
const MARGINAL_STROKE: f64 = 2.0;
const PAD: f64 = 12.0;
const HEADER: f64 = 32.0;
const LINE: f64 = 20.0;
const PILL_HEIGHT: f64 = 20.0;
const PILL_PAD: f64 = 8.0;
const BADGE: f64 = 14.0;
const EDGE_WIDTH: f64 = 1.5;
/// The least space kept between a join's label or curve and the canvas's edge: room for the
/// badge on a label's corner and its rim.
const JOIN_CLEARANCE: f64 = 10.0;
const DASH: [f64; 2] = [6.0, 4.0];
const PORT_RADIUS: f64 = 7.0;
const PORT_HIT_RADIUS: f64 = 9.0;
const OPEN_GRID_LABEL: &str = "Open grid";

struct Palette {
    canvas: Color,
    fill: Color,
    border: Color,
    divider: Color,
    selected: Color,
    text: Color,
    quiet: Color,
    muted: Color,
    link: Color,
    link_hover: Color,
    on_solid: Color,
    proposal: Color,
    dimmed: Color,
    warning: Color,
    warning_glyph: Color,
    danger: Color,
    danger_glyph: Color,
    join_key_wash: Color,
    row_hover: Color,
    drop_target: Color,
    drag_border: Color,
    dark: bool,
}

impl Palette {
    fn new(dark: bool) -> Self {
        let sem = semantic(dark);
        Self {
            canvas: ink(sem.surfaces.app),
            fill: ink(sem.surfaces.raised),
            border: ink(sem.borders.default_),
            divider: ink(sem.borders.divider),
            selected: ink(sem.borders.focus),
            text: ink(sem.text.primary),
            quiet: ink(sem.text.secondary),
            muted: ink(sem.text.muted),
            link: ink(sem.text.link),
            link_hover: ink(sem.text.link_hover),
            on_solid: ink(sem.text.on_solid),
            proposal: ink(sem.role(meridian_design::Role::Neutral).foreground.base),
            dimmed: ink(sem.text.disabled),
            warning: ink(sem.role(meridian_design::Role::Warning).background.base),
            warning_glyph: ink(sem.role(meridian_design::Role::Warning).foreground.base),
            danger: ink(sem.role(meridian_design::Role::Danger).background.base),
            danger_glyph: ink(sem.role(meridian_design::Role::Danger).foreground.base),
            join_key_wash: ink(sem.column_shading.source_wash),
            row_hover: ink(sem.rows.hover_background),
            drop_target: ink(sem.drag_drop.drop_target),
            drag_border: ink(sem.drag_drop.drag_border),
            dark,
        }
    }

    fn role(&self, role: Role) -> Color {
        let set = if self.dark {
            &viz::CATEGORICAL_DARK
        } else {
            &viz::CATEGORICAL_LIGHT
        };
        match role {
            Role::Event => ink(set[0]),
            Role::Entity => ink(set[1]),
            Role::Reference => ink(set[2]),
            Role::Bridge => ink(set[3]),
            Role::Snapshot => ink(set[4]),
            Role::Unclear => self.quiet,
        }
    }
}

/// Interactive state passed to internal drawing helpers.
struct Interaction<'a> {
    sel: Option<&'a Selection>,
    hover: &'a ModelHover,
    drag: Option<&'a DragWire>,
}

/// Compact leaf suffix of a FineType label (`"geography.location.country"` -> `"country"`).
fn finetype_leaf(label: &str) -> &str {
    label.rsplit('.').next().unwrap_or(label)
}

/// Fit `text` into `width` pixels at `size`, ending in an ellipsis when it must be cut.
fn fit(text: &str, width: f64, heading: bool, size: f32) -> String {
    if width <= 0.0 {
        return String::new();
    }
    let measure = |s: &str| {
        if heading {
            measure_heading_width(s, size)
        } else {
            measure_width(s, size)
        }
    };
    if measure(text) <= width {
        return text.to_string();
    }
    let mut out: String = text.to_string();
    while !out.is_empty() && measure(&format!("{out}\u{2026}")) > width {
        out.pop();
    }
    out.push('\u{2026}');
    out
}

fn card_rect(c: &Card) -> Rect {
    Rect::new(c.x, c.y, c.x + c.width, c.y + c.height)
}

fn column_rect(c: &Card, idx: usize) -> Rect {
    let y0 = c.y + HEADER + LINE + LINE * idx as f64;
    Rect::new(c.x + 1.0, y0, c.x + c.width - 1.0, y0 + LINE)
}

fn open_grid_rect(c: &Card) -> Option<Rect> {
    let y0 = c.open_grid_y?;
    let text_w = measure_width(OPEN_GRID_LABEL, LABEL_SIZE);
    let x1 = c.x + c.width - PAD;
    let x0 = (x1 - text_w - 4.0).max(c.x + PAD);
    Some(Rect::new(x0, y0, x1, y0 + LINE))
}

/// Layout coordinates of a `+` connector port on `card`'s left or right edge:
/// aligned vertically with `column` when `column` is one of `card.columns`, or
/// with the card's header midpoint when `column` is `None`.
#[must_use]
pub fn card_port_point(card: &Card, column: Option<&str>, side: PortSide) -> (f64, f64) {
    let x = match side {
        PortSide::Left => card.x,
        PortSide::Right => card.x + card.width,
    };
    let y = match column.and_then(|name| card.columns.iter().position(|col| col.name == name)) {
        Some(idx) => card.y + HEADER + LINE + LINE * idx as f64 + LINE / 2.0,
        None => card.y + HEADER / 2.0,
    };
    (x, y)
}

/// The join's chain of cubics: the first four points, then three more for each further curve.
fn curves(e: &EdgeLabel) -> Vec<CubicBez> {
    let pt = |i: usize| Point::new(e.points[i].0, e.points[i].1);
    (0..e.points.len().saturating_sub(1) / 3)
        .map(|k| CubicBez::new(pt(3 * k), pt(3 * k + 1), pt(3 * k + 2), pt(3 * k + 3)))
        .collect()
}

/// The point a fraction `t` of the way along the chain, each curve taking an equal share.
fn point_at(e: &EdgeLabel, t: f64) -> Option<Point> {
    let chain = curves(e);
    let scaled = t.clamp(0.0, 1.0) * chain.len() as f64;
    let k = (scaled.floor() as usize).min(chain.len().checked_sub(1)?);
    Some(chain[k].eval(scaled - k as f64))
}

/// The pill's words: the join, and its grade when it is only a possible one.
fn pill_text(e: &EdgeLabel) -> String {
    match e.grade {
        Grade::Likely => e.text.clone(),
        Grade::Possible => format!("{} \u{b7} possible", e.text),
    }
}

fn has_warning(model: &Model, e: &EdgeLabel) -> bool {
    e.warning_count > 0
        || model
            .relationships
            .iter()
            .any(|r| r.name == e.relationship && r.meta.warning.is_some())
}

/// Where along its curve a pill may sit, best first: the middle, then alternately
/// either side of it.
const PILL_STOPS: [f64; 9] = [0.5, 0.4, 0.6, 0.3, 0.7, 0.2, 0.8, 0.1, 0.9];

fn pill_at(e: &EdgeLabel, t: f64) -> Option<Rect> {
    let mid = point_at(e, t)?;
    let width = measure_width(&pill_text(e), LABEL_SIZE) + 2.0 * PILL_PAD;
    let (x, y) = (mid.x.round() - (width / 2.0).round(), mid.y.round());
    Some(Rect::new(
        x,
        y - PILL_HEIGHT / 2.0,
        x + width,
        y + PILL_HEIGHT / 2.0,
    ))
}

fn overlap(a: Rect, b: Rect) -> f64 {
    let i = a.intersect(b);
    i.width().max(0.0) * i.height().max(0.0)
}

/// Each join's label pill, in edge order. A pill sits on its curve, at the stop
/// that covers least of the pills already placed (counted heavily, since they hide
/// each other's words) and of the cards (words under a pill stay readable at its
/// edges only); the middle wins ties. The same rectangles answer [`hit_test`] and
/// [`hit_test_detailed`].
fn pill_rects(layout: &ModelLayout) -> Vec<Option<Rect>> {
    let mut placed: Vec<Rect> = Vec::new();
    layout
        .edges
        .iter()
        .map(|e| {
            let best = PILL_STOPS
                .iter()
                .filter_map(|&t| pill_at(e, t))
                .map(|r| {
                    let pills: f64 = placed
                        .iter()
                        .map(|&p| overlap(r, p.inflate(3.0, 3.0)))
                        .sum();
                    let cards: f64 = layout.cards.iter().map(|c| overlap(r, card_rect(c))).sum();
                    (r, pills * 4.0 + cards)
                })
                .fold(None::<(Rect, f64)>, |best, cand| match best {
                    Some(b) if b.1 <= cand.1 => Some(b),
                    _ => Some(cand),
                })
                .map(|(r, _)| r);
            placed.extend(best);
            best
        })
        .collect()
}

/// Where each join's label is drawn, in edge order, in layout coordinates.
#[must_use]
pub fn label_rects(layout: &ModelLayout) -> Vec<Option<Rect>> {
    pill_rects(layout)
}

/// Lay `model` out for drawing: [`brightfield_ossie::layout`], with the canvas widened on each
/// side that a join's label or curve would run past.
///
/// That layout sizes the canvas to its cards, since it cannot measure text. A join between two
/// cards of one band swings outside the band, and its label, centred on the swing, reaches
/// further still. Cards and joins keep their places relative to each other.
#[must_use]
pub fn lay_out(model: &Model) -> ModelLayout {
    let mut layout = brightfield_ossie::layout(model);
    let labels = pill_rects(&layout).into_iter().flatten();
    let curves = layout
        .edges
        .iter()
        .flat_map(curves)
        .map(|c| c.bounding_box());
    let Some(reach) = labels.chain(curves).reduce(|a, b| a.union(b)) else {
        return layout;
    };
    // Whole pixels, so cards and labels stay on the grid they were laid out on.
    let past = |by: f64| (by + JOIN_CLEARANCE).ceil().max(0.0);
    let (left, top) = (past(-reach.x0), past(-reach.y0));
    let (right, foot) = (
        past(reach.x1 - layout.width),
        past(reach.y1 - layout.height),
    );
    for c in &mut layout.cards {
        c.x += left;
        c.y += top;
        c.open_grid_y = c.open_grid_y.map(|y| y + top);
    }
    for p in layout.edges.iter_mut().flat_map(|e| &mut e.points) {
        *p = (p.0 + left, p.1 + top);
    }
    layout.width += left + right;
    layout.height += top + foot;
    layout
}

/// Dataset names a relationship joins, by relationship name.
fn ends<'a>(model: &'a Model, relationship: &str) -> Option<(&'a str, &'a str)> {
    model
        .relationships
        .iter()
        .find(|r| r.name == relationship)
        .map(|r| (r.from.as_str(), r.to.as_str()))
}

/// Whether a selection leaves a card lit.
fn card_lit(model: &Model, sel: Option<&Selection>, dataset: &str) -> bool {
    match sel {
        None => true,
        Some(Selection::Dataset(d)) => {
            d == dataset
                || model
                    .relationships
                    .iter()
                    .any(|r| (r.from == *d && r.to == dataset) || (r.to == *d && r.from == dataset))
        }
        Some(Selection::Relationship(r)) => {
            ends(model, r).is_some_and(|(a, b)| a == dataset || b == dataset)
        }
    }
}

fn edge_lit(model: &Model, sel: Option<&Selection>, e: &EdgeLabel) -> bool {
    relationship_lit(model, sel, &e.relationship)
}

/// Whether a selection leaves a table lit: it is the selected table or joined to it, or one end
/// of the selected join. Everything is lit when nothing is selected.
#[must_use]
pub fn dataset_lit(model: &Model, sel: Option<&Selection>, dataset: &str) -> bool {
    card_lit(model, sel, dataset)
}

/// Whether a selection leaves a join lit: it is the selected join, or it touches the selected
/// table. Everything is lit when nothing is selected.
#[must_use]
pub fn relationship_lit(model: &Model, sel: Option<&Selection>, relationship: &str) -> bool {
    match sel {
        None => true,
        Some(Selection::Relationship(r)) => r == relationship,
        Some(Selection::Dataset(d)) => {
            ends(model, relationship).is_some_and(|(a, b)| a == d || b == d)
        }
    }
}

fn is_selected(sel: Option<&Selection>, s: &Selection) -> bool {
    sel == Some(s)
}

/// Draw the model's cards, joins and join labels without hover or drag overlays.
/// The caller supplies the canvas behind; this paints nothing across it.
pub fn render_model(
    scene: &mut Scene,
    model: &Model,
    layout: &ModelLayout,
    focus: &ModelFocus,
    dark: bool,
) {
    render_model_interactive(
        scene,
        model,
        layout,
        focus,
        &ModelHover::default(),
        None,
        dark,
    );
}

/// Draw the interactive model scene with hover ports, column highlights, drop-target
/// feedback, and an optional active rubber-band drag wire.
pub fn render_model_interactive(
    scene: &mut Scene,
    model: &Model,
    layout: &ModelLayout,
    focus: &ModelFocus,
    hover: &ModelHover,
    drag: Option<&DragWire>,
    dark: bool,
) {
    let pal = Palette::new(dark);
    let interaction = Interaction {
        sel: focus.selected.as_ref(),
        hover,
        drag,
    };

    for e in &layout.edges {
        draw_edge(scene, model, e, interaction.sel, &pal);
    }
    for c in &layout.cards {
        draw_card(scene, model, c, &interaction, &pal);
    }
    for (e, rect) in layout.edges.iter().zip(pill_rects(layout)) {
        if let Some(rect) = rect {
            draw_pill(scene, model, e, rect, interaction.sel, &pal);
        }
    }
    if let Some(wire) = drag {
        draw_drag_wire(scene, wire, &pal);
    }
}

fn draw_edge(
    scene: &mut Scene,
    model: &Model,
    e: &EdgeLabel,
    sel: Option<&Selection>,
    pal: &Palette,
) {
    let chain = curves(e);
    let lit = edge_lit(model, sel, e);
    let chosen = is_selected(sel, &Selection::Relationship(e.relationship.clone()));
    let colour = if !lit {
        pal.dimmed
    } else if chosen {
        pal.selected
    } else if e.proposal {
        pal.proposal
    } else {
        pal.border
    };
    let mut stroke = Stroke::new(if chosen { EDGE_WIDTH * 1.5 } else { EDGE_WIDTH });
    if e.proposal {
        stroke = stroke.with_dashes(0.0, DASH);
    }
    let mut path = BezPath::new();
    if let Some(first) = chain.first() {
        path.move_to(first.p0);
    }
    for c in &chain {
        path.curve_to(c.p1, c.p2, c.p3);
    }
    scene.stroke(&stroke, Affine::IDENTITY, colour, None, &path);
}

fn draw_pill(
    scene: &mut Scene,
    model: &Model,
    e: &EdgeLabel,
    rect: Rect,
    sel: Option<&Selection>,
    pal: &Palette,
) {
    let fanout = e.has_fanout;
    let warned = has_warning(model, e);
    let lit = edge_lit(model, sel, e);
    let chosen = is_selected(sel, &Selection::Relationship(e.relationship.clone()));
    let rim = if !lit {
        pal.dimmed
    } else if chosen {
        pal.selected
    } else if e.proposal {
        pal.proposal
    } else {
        pal.border
    };
    let (fill, words) = if lit {
        (pal.fill, pal.text)
    } else {
        (pal.dimmed, pal.canvas)
    };
    scene.fill(Fill::NonZero, Affine::IDENTITY, fill, None, &rect);
    let mut pill_stroke = Stroke::new(1.0);
    if e.proposal {
        pill_stroke = pill_stroke.with_dashes(0.0, DASH);
    }
    scene.stroke(&pill_stroke, Affine::IDENTITY, rim, None, &rect);
    draw_text(
        scene,
        &pill_text(e),
        rect.x0 + PILL_PAD,
        rect.y0 + 14.0,
        LABEL_SIZE,
        words,
        TextAnchor::Start,
    );
    if fanout || warned {
        let (cx, cy) = (rect.x1, rect.y0);
        let (colour, glyph) = if !lit {
            (pal.canvas, pal.dimmed)
        } else if fanout {
            (pal.danger, pal.danger_glyph)
        } else {
            (pal.warning, pal.warning_glyph)
        };
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            colour,
            None,
            &Circle::new((cx, cy), BADGE / 2.0),
        );
        draw_text(
            scene,
            "!",
            cx,
            cy + 4.0,
            LABEL_SIZE,
            glyph,
            TextAnchor::Middle,
        );
    }
}

fn draw_port(scene: &mut Scene, pos: (f64, f64), active: bool, pal: &Palette) {
    let (fill, rim, plus_ink) = if active {
        (pal.selected, pal.selected, pal.on_solid)
    } else {
        (pal.fill, pal.drag_border, pal.selected)
    };
    let circle = Circle::new(pos, PORT_RADIUS);
    scene.fill(Fill::NonZero, Affine::IDENTITY, fill, None, &circle);
    scene.stroke(&Stroke::new(1.5), Affine::IDENTITY, rim, None, &circle);
    let arm = 3.0;
    let h = Line::new((pos.0 - arm, pos.1), (pos.0 + arm, pos.1));
    let v = Line::new((pos.0, pos.1 - arm), (pos.0, pos.1 + arm));
    let glyph_stroke = Stroke::new(1.5);
    scene.stroke(&glyph_stroke, Affine::IDENTITY, plus_ink, None, &h);
    scene.stroke(&glyph_stroke, Affine::IDENTITY, plus_ink, None, &v);
}

fn draw_drag_wire(scene: &mut Scene, wire: &DragWire, pal: &Palette) {
    let a = Point::new(wire.from_pos.0, wire.from_pos.1);
    let b = Point::new(wire.cursor_pos.0, wire.cursor_pos.1);
    let pull = ((b.x - a.x).abs() / 2.0).max(40.0);
    let dir = if b.x >= a.x { 1.0 } else { -1.0 };
    let mut path = BezPath::new();
    path.move_to(a);
    path.curve_to(
        Point::new(a.x + dir * pull, a.y),
        Point::new(b.x - dir * pull, b.y),
        b,
    );
    let colour = if wire.hover_target.is_some() {
        pal.selected
    } else {
        pal.drag_border
    };
    let stroke = Stroke::new(2.0).with_dashes(0.0, DASH);
    scene.stroke(&stroke, Affine::IDENTITY, colour, None, &path);
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        colour,
        None,
        &Circle::new(a, 4.0),
    );
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        colour,
        None,
        &Circle::new(b, 4.0),
    );
}

fn draw_card(
    scene: &mut Scene,
    model: &Model,
    c: &Card,
    interaction: &Interaction<'_>,
    pal: &Palette,
) {
    let Some(d) = model.datasets.iter().find(|d| d.name == c.dataset) else {
        return;
    };
    let rect = card_rect(c);
    let lit = card_is_lit(model, interaction, &c.dataset);
    let chosen = is_selected(interaction.sel, &Selection::Dataset(c.dataset.clone()));
    let card_is_drop_target = interaction.drag.is_some_and(|w| {
        w.hover_target
            .as_ref()
            .is_some_and(|(ds, _)| ds == &c.dataset)
    });
    let (fill, rim, name_ink, line_ink, muted_ink) = if lit {
        (
            pal.fill,
            if card_is_drop_target {
                pal.drag_border
            } else if chosen {
                pal.selected
            } else {
                pal.border
            },
            pal.text,
            pal.quiet,
            pal.muted,
        )
    } else {
        (pal.dimmed, pal.dimmed, pal.canvas, pal.canvas, pal.canvas)
    };
    scene.fill(Fill::NonZero, Affine::IDENTITY, fill, None, &rect);
    if lit && card_is_drop_target {
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            pal.drop_target,
            None,
            &rect,
        );
    }

    // Column preview row fills sit inside the card border, drawn before the outer border.
    if lit {
        for (idx, col) in c.columns.iter().enumerate() {
            let row_rect = column_rect(c, idx);
            let col_is_drop_target = interaction.drag.is_some_and(|w| {
                w.hover_target.as_ref().is_some_and(|(ds, col_opt)| {
                    ds == &c.dataset && col_opt.as_deref() == Some(col.name.as_str())
                })
            });
            let col_hovered = matches!(
                interaction.hover.hovered.as_ref(),
                Some(
                    ModelHit::CardColumn { dataset, column }
                        | ModelHit::CardPort {
                            dataset,
                            column: Some(column),
                            ..
                        }
                ) if dataset == &c.dataset && column == &col.name
            );
            if col_is_drop_target {
                scene.fill(
                    Fill::NonZero,
                    Affine::IDENTITY,
                    pal.drop_target,
                    None,
                    &row_rect,
                );
                scene.stroke(
                    &Stroke::new(1.5),
                    Affine::IDENTITY,
                    pal.drag_border,
                    None,
                    &row_rect,
                );
            } else if col_hovered {
                scene.fill(
                    Fill::NonZero,
                    Affine::IDENTITY,
                    pal.row_hover,
                    None,
                    &row_rect,
                );
            } else if col.is_join_key {
                scene.fill(
                    Fill::NonZero,
                    Affine::IDENTITY,
                    pal.join_key_wash,
                    None,
                    &row_rect,
                );
            }
        }
    }

    scene.stroke(
        &Stroke::new(if chosen || card_is_drop_target {
            2.0
        } else {
            1.0
        }),
        Affine::IDENTITY,
        rim,
        None,
        &rect,
    );

    // Header: role marker + table name.
    let marker = if lit {
        pal.role(d.meta.role)
    } else {
        pal.canvas
    };
    let top = Rect::new(
        c.x + PAD,
        c.y + 12.0,
        c.x + PAD + MARKER,
        c.y + 12.0 + MARKER,
    );
    if lit && d.role_is_marginal() {
        // Outlined rather than filled: a role discovery called by little, as a possible join is
        // dashed where a likely one is solid.
        let inner = top.inset(-MARGINAL_STROKE / 2.0);
        scene.stroke(
            &Stroke::new(MARGINAL_STROKE),
            Affine::IDENTITY,
            marker,
            None,
            &inner,
        );
    } else {
        scene.fill(Fill::NonZero, Affine::IDENTITY, marker, None, &top);
    }
    let name_x = c.x + PAD + MARKER + 8.0;
    let name = fit(&d.name, c.x + c.width - PAD - name_x, true, NAME_SIZE);
    draw_heading(scene, &name, name_x, c.y + 21.0, NAME_SIZE, name_ink);

    // Row and field counts with thousands separators.
    let fields = d.fields.len();
    let counts = counts_line(d.meta.rows, fields);
    let counts_text = fit(&counts, c.width - 2.0 * PAD, false, LABEL_SIZE);
    draw_text(
        scene,
        &counts_text,
        c.x + PAD,
        c.y + HEADER + 14.0,
        LABEL_SIZE,
        line_ink,
        TextAnchor::Start,
    );

    // Subtle hairline above preview columns on lit cards.
    if lit && !c.columns.is_empty() {
        let sep_y = c.y + HEADER + LINE;
        scene.stroke(
            &Stroke::new(1.0),
            Affine::IDENTITY,
            pal.divider,
            None,
            &Line::new((c.x + 1.0, sep_y), (c.x + c.width - 1.0, sep_y)),
        );
    }

    // Column preview rows.
    for (idx, col) in c.columns.iter().enumerate() {
        let row_y = c.y + HEADER + LINE + LINE * idx as f64;
        let baseline = row_y + 14.0;
        let inner_w = c.width - 2.0 * PAD;
        let tag = col
            .finetype
            .as_deref()
            .map(|label| fit(finetype_leaf(label), 84.0, false, TAG_SIZE));
        let tag_w = tag
            .as_deref()
            .map_or(0.0, |t| measure_width(t, TAG_SIZE) + 8.0);
        let col_name = fit(&col.name, inner_w - tag_w, false, LABEL_SIZE);
        let col_ink = if col.is_join_key || col.is_primary_key {
            name_ink
        } else {
            line_ink
        };
        draw_text(
            scene,
            &col_name,
            c.x + PAD,
            baseline,
            LABEL_SIZE,
            col_ink,
            TextAnchor::Start,
        );
        if let Some(tag) = tag {
            draw_text(
                scene,
                &tag,
                c.x + c.width - PAD,
                baseline,
                TAG_SIZE,
                muted_ink,
                TextAnchor::End,
            );
        }
    }

    // Optional folded tables line.
    let mut folded: Vec<&str> = model
        .datasets
        .iter()
        .filter(|f| !f.meta.excluded && f.meta.folded_into.as_deref() == Some(c.dataset.as_str()))
        .map(|f| f.name.as_str())
        .collect();
    folded.sort_unstable();
    let folded_line = usize::from(!folded.is_empty());
    if !folded.is_empty() {
        let folded_y = c.y + HEADER + LINE * (1 + c.columns.len()) as f64;
        let text = fit(
            &format!("+ {}", folded.join(", ")),
            c.width - 2.0 * PAD,
            false,
            LABEL_SIZE,
        );
        draw_text(
            scene,
            &text,
            c.x + PAD,
            folded_y + 14.0,
            LABEL_SIZE,
            line_ink,
            TextAnchor::Start,
        );
    }

    // Footer row: `+<N> more columns` on the left, `Open grid` on the right.
    let has_footer = c.open_grid_y.is_some() || c.more_columns > 0;
    if has_footer {
        let footer_y = c
            .open_grid_y
            .unwrap_or_else(|| c.y + HEADER + LINE * (1 + c.columns.len() + folded_line) as f64);
        if lit {
            scene.stroke(
                &Stroke::new(1.0),
                Affine::IDENTITY,
                pal.divider,
                None,
                &Line::new((c.x + 1.0, footer_y), (c.x + c.width - 1.0, footer_y)),
            );
        }
        let open_grid_w = if c.open_grid_y.is_some() {
            measure_width(OPEN_GRID_LABEL, LABEL_SIZE) + 8.0
        } else {
            0.0
        };
        if c.more_columns > 0 {
            let more = format!(
                "+{} more {}",
                c.more_columns,
                if c.more_columns == 1 {
                    "column"
                } else {
                    "columns"
                }
            );
            let more_text = fit(&more, c.width - 2.0 * PAD - open_grid_w, false, LABEL_SIZE);
            draw_text(
                scene,
                &more_text,
                c.x + PAD,
                footer_y + 14.0,
                LABEL_SIZE,
                line_ink,
                TextAnchor::Start,
            );
        }
        if c.open_grid_y.is_some() {
            let hovered_open = matches!(
                interaction.hover.hovered.as_ref(),
                Some(ModelHit::CardOpenGrid(ds)) if ds == &c.dataset
            );
            let link_ink = if !lit {
                pal.canvas
            } else if hovered_open {
                pal.link_hover
            } else {
                pal.link
            };
            draw_text(
                scene,
                OPEN_GRID_LABEL,
                c.x + c.width - PAD,
                footer_y + 14.0,
                LABEL_SIZE,
                link_ink,
                TextAnchor::End,
            );
        }
    }

    // Interactive `+` connector ports on hovered, selected, or drag-involved cards.
    draw_card_ports(scene, model, c, interaction, pal);
}

/// Whether `dataset` is lit during rendering: during an active drag every card stays
/// lit so unconnected drop targets remain legible and show drop feedback and ports.
fn card_is_lit(model: &Model, interaction: &Interaction<'_>, dataset: &str) -> bool {
    interaction.drag.is_some() || card_lit(model, interaction.sel, dataset)
}

/// Whether `c`'s header `+` ports are visible under `interaction`. Shared between
/// [`draw_card_ports`] and [`hit_test_detailed`] so hidden ports are not hit-tested
/// (`hit_test_detailed_resolves_column_port_open_grid_pill_and_dataset` in `tests/model_scene.rs`).
fn header_ports_visible(model: &Model, c: &Card, interaction: &Interaction<'_>) -> bool {
    if !card_is_lit(model, interaction, &c.dataset) {
        return false;
    }
    let card_hovered = interaction
        .hover
        .hovered
        .as_ref()
        .and_then(ModelHit::dataset_name)
        == Some(c.dataset.as_str());
    let chosen = is_selected(interaction.sel, &Selection::Dataset(c.dataset.clone()));
    card_hovered || chosen || interaction.drag.is_some()
}

/// Whether preview column `col_name` on `c` shows `+` ports under `interaction`.
/// Shared between [`draw_card_ports`] and [`hit_test_detailed`].
fn column_ports_visible(
    model: &Model,
    c: &Card,
    col_name: &str,
    interaction: &Interaction<'_>,
) -> bool {
    if !header_ports_visible(model, c, interaction) {
        return false;
    }
    let hovered_column = match interaction.hover.hovered.as_ref() {
        Some(
            ModelHit::CardColumn { dataset, column }
            | ModelHit::CardPort {
                dataset,
                column: Some(column),
                ..
            },
        ) if dataset == &c.dataset => Some(column.as_str()),
        _ => None,
    };
    let source_column = interaction
        .drag
        .filter(|w| w.from_dataset == c.dataset)
        .and_then(|w| w.from_column.as_deref());
    let is_drag_target = interaction.drag.is_some_and(|w| {
        w.hover_target
            .as_ref()
            .is_some_and(|(ds, _)| ds == &c.dataset)
    });
    hovered_column == Some(col_name) || source_column == Some(col_name) || is_drag_target
}

fn draw_card_ports(
    scene: &mut Scene,
    model: &Model,
    c: &Card,
    interaction: &Interaction<'_>,
    pal: &Palette,
) {
    if !header_ports_visible(model, c, interaction) {
        return;
    }
    let is_drag_source = interaction
        .drag
        .is_some_and(|w| w.from_dataset == c.dataset);
    let is_drag_target = interaction.drag.is_some_and(|w| {
        w.hover_target
            .as_ref()
            .is_some_and(|(ds, _)| ds == &c.dataset)
    });

    let is_port_active = |column: Option<&str>, side: PortSide| -> bool {
        let hovered_port = matches!(
            interaction.hover.hovered.as_ref(),
            Some(ModelHit::CardPort {
                dataset,
                column: hit_col,
                side: hit_side,
            }) if dataset == &c.dataset && hit_col.as_deref() == column && *hit_side == side
        );
        let drag_origin = is_drag_source
            && interaction
                .drag
                .is_some_and(|w| w.from_column.as_deref() == column);
        let drag_target = is_drag_target
            && interaction.drag.is_some_and(|w| {
                w.hover_target
                    .as_ref()
                    .is_some_and(|(_, col)| col.as_deref() == column)
            });
        hovered_port || drag_origin || drag_target
    };

    // Header-level left and right `+` ports.
    for side in [PortSide::Left, PortSide::Right] {
        let pos = card_port_point(c, None, side);
        draw_port(scene, pos, is_port_active(None, side), pal);
    }

    // Column-level `+` ports for a hovered column, active drag source column, or drop-target card.
    for col in &c.columns {
        if column_ports_visible(model, c, &col.name, interaction) {
            for side in [PortSide::Left, PortSide::Right] {
                let pos = card_port_point(c, Some(&col.name), side);
                draw_port(scene, pos, is_port_active(Some(&col.name), side), pal);
            }
        }
    }
}

/// What lies under the point `(x, y)` in layout coordinates: a join's label pill
/// first, since pills sit over cards, then a card.
#[must_use]
pub fn hit_test(layout: &ModelLayout, x: f64, y: f64) -> Option<Selection> {
    let at = Point::new(x, y);
    // Later pills are drawn over earlier ones, so the last to contain the point wins.
    layout
        .edges
        .iter()
        .zip(pill_rects(layout))
        .rev()
        .find(|(_, r)| r.is_some_and(|r| r.contains(at)))
        .map(|(e, _)| Selection::Relationship(e.relationship.clone()))
        .or_else(|| {
            layout
                .cards
                .iter()
                .find(|c| card_rect(c).contains(at))
                .map(|c| Selection::Dataset(c.dataset.clone()))
        })
}

/// Fine-grained hit test under `(x, y)` in layout coordinates:
/// 1. Join label pills (reverse draw order, since pills sit over cards),
/// 2. Visible `+` connector ports on card headers and preview column rows (matching
///    [`render_model_interactive`]'s visibility predicate so hidden ports do not match,
///    checked by `hit_test_detailed_resolves_column_port_open_grid_pill_and_dataset` in
///    `tests/model_scene.rs`),
/// 3. Card `Open grid` footer links,
/// 4. Card preview column rows,
/// 5. Card bodies.
#[must_use]
pub fn hit_test_detailed(
    model: &Model,
    layout: &ModelLayout,
    focus: &ModelFocus,
    hover: &ModelHover,
    drag: Option<&DragWire>,
    x: f64,
    y: f64,
) -> Option<ModelHit> {
    let at = Point::new(x, y);
    if let Some((e, _)) = layout
        .edges
        .iter()
        .zip(pill_rects(layout))
        .rev()
        .find(|(_, r)| r.is_some_and(|r| r.contains(at)))
    {
        return Some(ModelHit::Relationship(e.relationship.clone()));
    }

    let interaction = Interaction {
        sel: focus.selected.as_ref(),
        hover,
        drag,
    };
    let in_port = |pos: (f64, f64)| -> bool {
        let dx = x - pos.0;
        let dy = y - pos.1;
        dx * dx + dy * dy <= PORT_HIT_RADIUS * PORT_HIT_RADIUS
    };

    for c in &layout.cards {
        if !header_ports_visible(model, c, &interaction) {
            continue;
        }
        for side in [PortSide::Left, PortSide::Right] {
            if in_port(card_port_point(c, None, side)) {
                return Some(ModelHit::CardPort {
                    dataset: c.dataset.clone(),
                    column: None,
                    side,
                });
            }
            for col in &c.columns {
                if column_ports_visible(model, c, &col.name, &interaction)
                    && in_port(card_port_point(c, Some(&col.name), side))
                {
                    return Some(ModelHit::CardPort {
                        dataset: c.dataset.clone(),
                        column: Some(col.name.clone()),
                        side,
                    });
                }
            }
        }
    }

    for c in &layout.cards {
        if open_grid_rect(c).is_some_and(|r| r.contains(at)) {
            return Some(ModelHit::CardOpenGrid(c.dataset.clone()));
        }
        for (idx, col) in c.columns.iter().enumerate() {
            if column_rect(c, idx).contains(at) {
                return Some(ModelHit::CardColumn {
                    dataset: c.dataset.clone(),
                    column: col.name.clone(),
                });
            }
        }
        if card_rect(c).contains(at) {
            return Some(ModelHit::Dataset(c.dataset.clone()));
        }
    }

    None
}

/// A dataset card's first line: its rows, grouped in thousands as the spine
/// prints them, and its fields.
fn counts_line(rows: Option<u64>, fields: usize) -> String {
    let fields = format!("{fields} {}", if fields == 1 { "field" } else { "fields" });
    match rows {
        Some(rows) => format!(
            "{} {} \u{b7} {fields}",
            crate::sample_notice::thousands(rows),
            if rows == 1 { "row" } else { "rows" }
        ),
        None => fields,
    }
}

#[cfg(test)]
mod counts_tests {
    use super::counts_line;

    #[test]
    fn a_cards_row_count_is_grouped_in_thousands() {
        assert_eq!(counts_line(Some(33_237), 4), "33,237 rows \u{b7} 4 fields");
        assert_eq!(counts_line(Some(12), 1), "12 rows \u{b7} 1 field");
        assert_eq!(counts_line(Some(1), 1), "1 row \u{b7} 1 field");
        assert_eq!(counts_line(None, 3), "3 fields");
    }
}
