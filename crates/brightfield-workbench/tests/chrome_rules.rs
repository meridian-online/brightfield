//! The drawing rules, asserted without a GPU.
//!
//! `egui::Context` is CPU-only — it lays out, hit-tests and produces shapes
//! with no adapter anywhere near it — so everything a chrome rule is *about*
//! can be checked by running real frames and reading real rects back. Only
//! the final rasterisation needs hardware, and the rules here are not about
//! rasterisation.

use brightfield_keys::BindingContext;
use brightfield_workbench::arrangement::RegionFrame;
use brightfield_workbench::chrome;
use brightfield_workbench::{
    HideAffordance, Icon, Mode, StatusEntry, StatusSide, Subject, Tone, ToolbarEntry,
    ToolbarLocation, Verb,
};
use meridian_design::{control, focus, spacing};

const PANE: egui::Rect = egui::Rect {
    min: egui::pos2(0.0, 0.0),
    max: egui::pos2(400.0, 300.0),
};

fn subject() -> Subject {
    Subject::new("Rows", Icon("list"), BindingContext::Workspace)
}

/// Run one frame over a fixed screen and hand back whatever the body
/// produced.
fn frame<R>(body: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let ctx = egui::Context::default();
    let mut out = None;
    let mut body = Some(body);
    let input = egui::RawInput {
        screen_rect: Some(PANE),
        ..Default::default()
    };
    let _ = ctx.run_ui(input, |ui| {
        if let Some(body) = body.take() {
            out = Some(body(ui));
        }
    });
    out.expect("the frame body always runs")
}

/// Run one frame and **tessellate** it, so an assertion can be about the
/// triangles that would reach the GPU rather than about an intermediate that
/// something downstream might still discard.
fn frame_pixels<R>(body: impl FnOnce(&mut egui::Ui) -> R) -> (R, Vec<egui::ClippedPrimitive>) {
    let ctx = egui::Context::default();
    let mut out = None;
    let mut body = Some(body);
    let input = egui::RawInput {
        screen_rect: Some(PANE),
        ..Default::default()
    };
    let full = ctx.run_ui(input, |ui| {
        if let Some(body) = body.take() {
            out = Some(body(ui));
        }
    });
    let primitives = ctx.tessellate(full.shapes, full.pixels_per_point);
    (out.expect("the frame body always runs"), primitives)
}

/// The bounding rect of every vertex painted in exactly `ink`, or `None` if
/// nothing in the frame was.
///
/// Painting in a colour nothing else uses is what makes "did this reach the
/// screen" answerable without a GPU: a clipped shape contributes no vertices
/// at all, so absence is the assertion.
fn painted(primitives: &[egui::ClippedPrimitive], ink: egui::Color32) -> Option<egui::Rect> {
    let mut found: Option<egui::Rect> = None;
    for primitive in primitives {
        let egui::epaint::Primitive::Mesh(mesh) = &primitive.primitive else {
            continue;
        };
        for vertex in mesh.vertices.iter().filter(|v| v.color == ink) {
            let point = egui::Rect::from_min_max(vertex.pos, vertex.pos);
            found = Some(found.map_or(point, |r| r.union(point)));
        }
    }
    found
}

/// Every vertex of every mesh in the frame.
fn vertices(
    primitives: &[egui::ClippedPrimitive],
) -> impl Iterator<Item = &egui::epaint::Vertex> + '_ {
    primitives
        .iter()
        .filter_map(|p| match &p.primitive {
            egui::epaint::Primitive::Mesh(mesh) => Some(mesh),
            egui::epaint::Primitive::Callback(_) => None,
        })
        .flat_map(|mesh| mesh.vertices.iter())
}

// ---------------------------------------------------------------------------
// A pane has no surface to draw a header on
// ---------------------------------------------------------------------------

/// Half the enforcement, measured: the `Ui` an item is handed *lays out*
/// below the header band.
///
/// On its own this proves less than it looks. `max_rect` only seeds the
/// `Placer`, so it constrains widgets an item adds and says nothing about
/// what it paints directly — see the clip test below, which is the other and
/// larger half.
#[test]
fn an_item_is_handed_a_ui_that_starts_below_the_header_band() {
    let content = frame(|ui| {
        let child = chrome::pane_frame(ui, &subject(), true, Mode::Light);
        child.max_rect()
    });
    let band = control::binding(spacing::ROW_GRID).row;
    assert!(
        content.top() >= PANE.top() + band,
        "content starts at {} but the header band ends at {}",
        content.top(),
        PANE.top() + band
    );
}

/// The half that `max_rect` does not give you: a pane that reaches for
/// `ui.painter()` and draws its own header band anyway gets clipped.
///
/// `Ui::new_child` clones the parent's painter and leaves its clip rect
/// alone, so before [`chrome::pane_frame`] called `shrink_clip_rect` the
/// child `Ui`'s clip rect was the whole pane and this paint landed — while
/// five doc comments said it could not. Delete the `shrink_clip_rect` call
/// and this test goes red.
///
/// What it does **not** claim: the clip does not reach `egui::Area` or
/// `ctx.layer_painter`, which take a fresh layer from the `Context`. Against
/// those the rule is a review rule, and both `pane_frame` and `Item::ui` now
/// say so.
#[test]
fn a_pane_that_paints_its_own_header_through_its_ui_is_clipped_away() {
    // Two colours nothing else in the frame uses, so presence and absence are
    // both unambiguous.
    const HEADER_INTRUDER: egui::Color32 = egui::Color32::from_rgb(255, 0, 255);
    const HONEST_CONTENT: egui::Color32 = egui::Color32::from_rgb(0, 255, 0);

    let band = control::binding(spacing::ROW_GRID).row;
    let ((), primitives) = frame_pixels(|ui| {
        let child = chrome::pane_frame(ui, &subject(), true, Mode::Light);
        // A pane drawing a header of its own, precisely over the shell's.
        child.painter().rect_filled(
            egui::Rect::from_min_max(egui::pos2(4.0, 4.0), egui::pos2(160.0, 16.0)),
            0.0,
            HEADER_INTRUDER,
        );
        // …and something a pane is entitled to draw, so a frame that painted
        // nothing at all — or a clip that swallowed everything — cannot pass
        // this test by accident.
        child.painter().rect_filled(
            egui::Rect::from_min_max(egui::pos2(40.0, 120.0), egui::pos2(160.0, 160.0)),
            0.0,
            HONEST_CONTENT,
        );
    });

    assert!(
        painted(&primitives, HONEST_CONTENT).is_some(),
        "the positive control never reached the frame, so the negative below proves nothing"
    );
    assert_eq!(
        painted(&primitives, HEADER_INTRUDER),
        None,
        "a pane painted into the header band (y 0..{band}) through its own Ui"
    );
}

/// The de-duplication rule's other half. A pane inside a tab strip already
/// has its name drawn directly above it, so it gets no band — and the space
/// the band would have taken goes back to the content rather than being left
/// blank.
#[test]
fn a_tabbed_pane_gets_no_header_band_and_keeps_the_space() {
    let (with_header, without) = frame(|ui| {
        let a = chrome::pane_frame(ui, &subject(), true, Mode::Light)
            .max_rect()
            .height();
        let b = chrome::pane_frame(ui, &subject(), false, Mode::Light)
            .max_rect()
            .height();
        (a, b)
    });
    let band = control::binding(spacing::ROW_GRID).row;
    assert!((without - with_header - band).abs() < 0.5);
}

/// The focus ring is painted inside the pane, so the pane frame reserves its
/// bleed. Without this the ring is drawn and then clipped away at exactly the
/// moment it is meant to be telling the user where they are.
///
/// Asserted as an equality against `PANEL_PADDING.max(RING_BLEED)` rather
/// than as `>= RING_BLEED`, which was theatre: the padding exceeds the
/// bleed, so `>= RING_BLEED` holds however the inset is computed and the
/// assertion could not fail. This pins the inset exactly, so any change to
/// how it is derived — `.min` for `.max`, a different token, an arithmetic
/// slip — reddens it.
///
/// Stated plainly, because the reviewer asked for a mutation this test
/// catches and one of them it cannot: **deleting `.max(focus::RING_BLEED)`
/// alone is not detectable by any test**, at these token values. The max is a
/// no-op while `PANEL_PADDING` exceeds `RING_BLEED`; the call
/// documents which of the two constraints is binding and keeps the frame
/// correct if the padding ever shrinks, and no assertion can distinguish it
/// from its own result today.
#[test]
fn the_pane_frame_reserves_room_for_a_focus_ring() {
    let content = frame(|ui| chrome::pane_frame(ui, &subject(), false, Mode::Light).max_rect());
    let inset = spacing::PANEL_PADDING.max(focus::RING_BLEED);
    for (edge, got) in [
        ("left", content.left() - PANE.left()),
        ("right", PANE.right() - content.right()),
        ("top", content.top() - PANE.top()),
        ("bottom", PANE.bottom() - content.bottom()),
    ] {
        assert!(
            (got - inset).abs() < 0.5,
            "the {edge} inset is {got}, not the reserved {inset}"
        );
    }
}

// ---------------------------------------------------------------------------
// The toolbar row
// ---------------------------------------------------------------------------

fn verb() -> Verb {
    Verb::new("reload-spec")
}

/// The point of [`ToolbarLocation::Hidden`]: the control stays declared — one
/// `Subject` still tells you the whole vocabulary of the surface — but the
/// row does not draw it and therefore does not reflow as it comes and goes.
#[test]
fn a_hidden_toolbar_entry_is_declared_but_never_drawn() {
    let entries = vec![
        ToolbarEntry::button("shown", "Reload", verb()),
        ToolbarEntry::button("withheld", "Not now", verb()).at(ToolbarLocation::Hidden),
        ToolbarEntry::button("later", "Overflow", verb()).at(ToolbarLocation::Overflow),
        ToolbarEntry::button("right", "Flow", verb()).at(ToolbarLocation::Trailing),
    ];
    let drawn = frame(|ui| chrome::toolbar_row(ui, &entries, Mode::Light).drawn);
    assert_eq!(drawn, vec!["shown", "right"]);
}

/// A toggle that is on *and* disabled must still read as unavailable.
///
/// The bug this pins: `add_enabled(false, …)` greys the button, and the
/// on-state overlay then painted the selection wash and re-painted the label
/// at full primary ink over the top — which is precisely what an *enabled*
/// toggle looks like. A pane could reach it from its own plain data with
/// `.toggle(true).enabled(false)`, so nothing stood between it and a control
/// that invites a click it will refuse.
#[test]
fn a_disabled_toggle_does_not_paint_itself_back_to_looking_enabled() {
    let sem = meridian_design::semantic(Mode::Light.is_dark());
    let wash = chrome::colour(sem.rows.selected_background);
    let live_ink = chrome::colour(sem.text.primary);
    let dead_ink = chrome::colour(sem.text.disabled);

    let row = |enabled: bool| {
        vec![ToolbarEntry::button("grid", "Grid", verb())
            .toggle(true)
            .enabled(enabled)]
    };

    let (_, live) = frame_pixels(|ui| chrome::toolbar_row(ui, &row(true), Mode::Light));
    assert!(
        painted(&live, wash).is_some(),
        "an enabled toggle wears the selection wash, so the absence below means something"
    );
    assert!(
        painted(&live, live_ink).is_some(),
        "an enabled toggle's label is primary ink"
    );

    let (_, dead) = frame_pixels(|ui| chrome::toolbar_row(ui, &row(false), Mode::Light));
    assert_eq!(
        painted(&dead, wash),
        None,
        "a disabled toggle painted the selection wash over its own greyed button"
    );
    assert_eq!(
        painted(&dead, live_ink),
        None,
        "a disabled toggle re-painted its label at full primary ink"
    );
    assert!(
        painted(&dead, dead_ink).is_some(),
        "a disabled toggle's label takes the disabled ink"
    );
}

#[test]
fn nothing_is_activated_without_a_click() {
    let entries = vec![ToolbarEntry::button("shown", "Reload", verb())];
    let out = frame(|ui| chrome::toolbar_row(ui, &entries, Mode::Light));
    assert!(out.activated.is_empty());
}

// ---------------------------------------------------------------------------
// The status rail
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// The region frames
// ---------------------------------------------------------------------------

/// A band, a rail and the canvas each fill with the frame tone, in both
/// modes. A band is inset on the spacing ladder, and a rail and the canvas
/// leave half the gap round the sheet they hold, so two neighbours stand the
/// whole gap apart.
///
/// The fill is the frame tone and not the theme's panel fill, which stays the
/// page tone: the guard below holds the two apart, so a frame that went back
/// to the panel fill reddens here.
#[test]
fn a_band_a_rail_and_the_canvas_fill_with_the_frame_tone() {
    for mode in [Mode::Light, Mode::Dark] {
        let sem = meridian_design::semantic(mode.is_dark());
        let tone = chrome::colour(sem.surfaces.frame);
        assert_ne!(
            tone,
            chrome::colour(sem.surfaces.raised),
            "the frame and a sheet are one tone in {mode:?}, so nothing \
             separates two regions"
        );
        let band = chrome::band_frame(mode);
        assert_eq!(
            band.inner_margin,
            egui::Margin::symmetric(spacing::SPACE_4 as i8, spacing::SPACE_1 as i8),
            "a band's padding is a box-model measure and comes off the ladder"
        );
        assert_eq!(band.fill, tone, "a band is the frame tone in {mode:?}");
        assert_eq!(band.stroke.width, 0.0, "a band draws no outline");

        let half = (chrome::region_gap() / 2.0) as i8;
        for (name, frame) in [
            ("rail", chrome::rail_frame(mode)),
            ("canvas", chrome::canvas_frame(mode)),
        ] {
            assert_eq!(
                frame.fill, tone,
                "the {name}'s ground is the frame tone in {mode:?}"
            );
            assert_eq!(
                frame.inner_margin,
                egui::Margin::same(half),
                "the {name} leaves half the gap round its sheet, so two \
                 neighbours stand {} apart",
                chrome::region_gap()
            );
            assert_eq!(frame.stroke.width, 0.0, "the {name} draws no outline");
        }
    }
    let light = chrome::band_frame(Mode::Light).fill;
    let panel_fill = frame(|ui| ui.visuals().panel_fill);
    assert_ne!(
        light, panel_fill,
        "the frame tone and the theme's panel fill are one colour here, so the \
         fills above could not tell the frame tone from egui's default"
    );
    assert_ne!(
        light,
        chrome::band_frame(Mode::Dark).fill,
        "one fill for both modes: the frame is not reading the mode"
    );
}

/// A sheet on the window's own edge stands the whole gap in from it, and half
/// the gap from a neighbour, and every measure is derived from the one gap.
#[test]
fn a_sheet_stands_a_whole_gap_in_from_the_windows_edge() {
    let gap = chrome::region_gap() as i8;
    let half = chrome::sheet_inset() as i8;
    assert_eq!(f32::from(half) * 2.0, chrome::region_gap());
    let inner = chrome::sheet_margin(chrome::WindowSides::NONE);
    assert_eq!(inner, egui::Margin::same(half));
    let left = chrome::sheet_margin(chrome::WindowSides::LEFT);
    assert_eq!((left.left, left.right), (gap, half));
    let right = chrome::sheet_margin(chrome::WindowSides::RIGHT);
    assert_eq!((right.left, right.right), (half, gap));
    let both = chrome::sheet_margin(chrome::WindowSides::BOTH);
    assert_eq!((both.left, both.right), (gap, gap));
    for margin in [inner, left, right, both] {
        assert_eq!(
            (margin.top, margin.bottom),
            (half, half),
            "a band runs above and below, so no sheet meets the window there"
        );
    }
    // The front door draws no band below its regions, so their sheets meet the
    // window's foot and stand the whole gap in from it.
    let foot = chrome::sheet_margin(chrome::WindowSides::RIGHT.at_the_foot());
    assert_eq!(
        (foot.left, foot.right, foot.top, foot.bottom),
        (half, gap, half, gap)
    );
}

/// A pane's frame is a sheet: the raised tone over the whole of its
/// rectangle, rounded at each corner, with no outline round it.
///
/// Read on tessellated vertices. The raised tone's bound reaches each edge of
/// the rectangle, so the fill is there. No vertex of it lies within a point of
/// a geometric corner, which a square fill's does, so the corner is rounded
/// and shows the frame through it. And no vertex anywhere carries
/// `borders.subtle`, the ink the outline was drawn in.
#[test]
fn a_panes_frame_is_a_rounded_sheet_with_no_outline() {
    for mode in [Mode::Light, Mode::Dark] {
        let sem = meridian_design::semantic(mode.is_dark());
        let raised = chrome::colour(sem.surfaces.raised);
        let outline = chrome::colour(sem.borders.subtle);
        assert_ne!(raised, outline);
        let (_, primitives) = frame_pixels(|ui| {
            let _ = chrome::pane_frame(ui, &subject(), true, mode);
        });
        let filled = painted(&primitives, raised).expect("the pane painted no sheet");
        assert!(
            filled.contains_rect(PANE.shrink(1.0)),
            "the sheet reached {filled:?} of the pane's {PANE:?}"
        );
        for corner in [
            PANE.left_top(),
            PANE.right_top(),
            PANE.left_bottom(),
            PANE.right_bottom(),
        ] {
            let nearest = vertices(&primitives)
                .filter(|v| v.color == raised)
                .map(|v| (v.pos - corner).length())
                .fold(f32::INFINITY, f32::min);
            assert!(
                nearest > 1.0,
                "a sheet vertex {nearest}pt from {corner:?} in {mode:?}: the \
                 pane's corner is square"
            );
        }
        assert_eq!(
            painted(&primitives, outline),
            None,
            "the pane drew in the outline's ink in {mode:?}"
        );
    }
}

/// A band drawn as the head of the sheet a pane carries on under it: rounded
/// at its own two upper corners, and filled a corner's depth below either end
/// of its foot, where the pane's own rounded corners would show the frame.
#[test]
fn a_band_over_a_pane_is_the_head_of_its_sheet() {
    let band = egui::Rect::from_min_size(PANE.min, egui::vec2(PANE.width(), 28.0));
    for mode in [Mode::Light, Mode::Dark] {
        let sem = meridian_design::semantic(mode.is_dark());
        let raised = chrome::colour(sem.surfaces.raised);
        let (_, primitives) = frame_pixels(|ui| {
            chrome::sheet_head(ui.painter(), band, mode);
        });
        let nearest = |corner: egui::Pos2| {
            vertices(&primitives)
                .filter(|v| v.color == raised)
                .map(|v| (v.pos - corner).length())
                .fold(f32::INFINITY, f32::min)
        };
        for corner in [band.left_top(), band.right_top()] {
            assert!(
                nearest(corner) > 1.0,
                "the band's head corner at {corner:?} is square in {mode:?}"
            );
        }
        // The pane's outer corners begin at the band's foot: the fill reaches
        // each, and a corner's depth below it.
        let depth = egui::vec2(0.0, meridian_design::radius::PANEL);
        for corner in [band.left_bottom(), band.right_bottom()] {
            for at in [corner, corner + depth] {
                assert!(
                    nearest(at) < 0.75,
                    "no fill reaches {at:?} under the band's foot in {mode:?}"
                );
            }
        }
    }
}

/// A pane under a strip carries on from it: its head is square, so no notch
/// of the frame tone shows between the strip and the pane, and its foot is
/// rounded as the sheet's is.
#[test]
fn a_pane_under_a_strip_is_square_at_its_head_and_rounded_at_its_foot() {
    let sem = meridian_design::semantic(Mode::Light.is_dark());
    let raised = chrome::colour(sem.surfaces.raised);
    let (_, primitives) = frame_pixels(|ui| {
        let _ = chrome::pane_frame(ui, &subject(), false, Mode::Light);
    });
    let nearest = |corner: egui::Pos2| {
        vertices(&primitives)
            .filter(|v| v.color == raised)
            .map(|v| (v.pos - corner).length())
            .fold(f32::INFINITY, f32::min)
    };
    for corner in [PANE.left_top(), PANE.right_top()] {
        assert!(
            nearest(corner) < 1.0,
            "the pane's head is rounded at {corner:?}, which leaves a notch \
             under the strip above it"
        );
    }
    for corner in [PANE.left_bottom(), PANE.right_bottom()] {
        assert!(
            nearest(corner) > 1.0,
            "the pane's foot is square at {corner:?}"
        );
    }
}

/// A collapsed bottom rail is one sheet over the whole of the rect it was
/// given, in the strip's own tone.
///
/// A rect taller than the strip is the case that matters: the region's frame
/// fills it with the frame tone first, so a strip that painted only its own
/// head would leave the rest showing the frame, a strip sitting on a slab.
///
/// Asserted on tessellated vertices rather than on the returned rect, because
/// the claim is about what reached the mesh. The guards are what stop it
/// passing vacuously: the sheet's tone differs from the frame's, the rect is
/// taller than the strip, and the strip stopped short of the rect's bottom
/// edge.
///
/// The strip keeps its rule collapsed, as it does open. It is the line-tab
/// strip's own underline, a rule inside the sheet, and it stops at the
/// strip's foot.
#[test]
fn a_collapsed_bottom_rail_is_one_sheet_over_the_whole_of_its_rect() {
    let sem = meridian_design::semantic(Mode::Light.is_dark());
    let sheet = chrome::colour(sem.surfaces.raised);
    let ground = chrome::colour(sem.surfaces.frame);
    let rule = chrome::colour(sem.borders.divider);
    assert_ne!(
        sheet, rule,
        "the rule and the sheet are one ink, so nothing below could find the rule"
    );
    assert_ne!(
        sheet, ground,
        "the sheet and the frame are one tone, so nothing below could tell a \
         covered rect from a bare one"
    );
    let height = chrome::rail_selector_height() + chrome::status_rail_height();
    let rect = egui::Rect::from_min_max(egui::pos2(PANE.left(), PANE.bottom() - height), PANE.max);
    assert!(
        height > chrome::rail_selector_height(),
        "a collapsed rect no taller than its strip has nothing under the strip"
    );

    let (drawn, primitives) = frame_pixels(|ui| {
        chrome::collapsed_rail(
            ui,
            rect,
            &["Steps", "Controls"],
            0,
            chrome::Collapse {
                caret: chrome::Caret::Up,
                hint: "Show the ledger",
            },
            chrome::Trailing::default(),
            Mode::Light,
        )
    });

    let filled =
        painted(&primitives, sheet).expect("nothing on the frame was painted in the sheet's tone");
    // The tessellator feathers an opaque fill: the ring of vertices carrying
    // the colour lands half a point inside the rect it was asked for.
    const FEATHER: f32 = 1.0;
    assert!(
        filled.contains_rect(rect.shrink(FEATHER)),
        "the sheet reached {filled:?} of the {rect:?} the collapsed rail was \
         given: the space below the strip is left in the frame tone"
    );
    assert!(
        drawn.rect.max.y < rect.max.y,
        "the strip drew over the whole collapsed rect ({:?}), so there is \
         nothing below it and the fill above proves nothing",
        drawn.rect
    );
    let ruled = painted(&primitives, rule)
        .expect("the collapsed strip drew no rule, so it no longer reads as tabs");
    assert!(
        ruled.max.y <= drawn.rect.max.y + FEATHER,
        "the strip's rule reached {ruled:?}, below the strip's own foot at {}",
        drawn.rect.max.y
    );
}

/// A collapsed side rail's stub stands on the frame: it paints the frame tone
/// and nothing in a sheet's.
#[test]
fn a_collapsed_side_rails_stub_stands_on_the_frame() {
    let sem = meridian_design::semantic(Mode::Light.is_dark());
    let rect = egui::Rect::from_min_size(
        PANE.min,
        egui::vec2(chrome::rail_selector_height(), PANE.height()),
    );
    let (_, primitives) = frame_pixels(|ui| {
        chrome::rail_stub(
            ui,
            rect,
            chrome::Collapse {
                caret: chrome::Caret::Left,
                hint: "Show the inspector",
            },
            Mode::Light,
            None,
        )
    });
    let filled = painted(&primitives, chrome::colour(sem.surfaces.frame))
        .expect("the stub painted nothing in the frame tone");
    assert!(filled.contains_rect(rect.shrink(1.0)), "{filled:?}");
    assert_eq!(
        painted(&primitives, chrome::colour(sem.surfaces.raised)),
        None,
        "the stub painted a sheet"
    );
}

/// A floating region is painted in something other than the panel fill, and
/// in a different something per theme.
///
/// An overlay takes no space from its siblings, so how it is painted is the
/// only thing that says it is a layer over the window rather than part of it.
/// Painted in the panel fill it would be an invisible band.
#[test]
fn an_overlay_is_not_painted_in_the_panel_fill() {
    let panel_fill = frame(|ui| ui.visuals().panel_fill);
    let light = chrome::overlay_frame(Mode::Light).fill;
    let dark = chrome::overlay_frame(Mode::Dark).fill;

    assert_ne!(
        light, panel_fill,
        "the status band is painted in the panel fill, so it reads as part of \
         the window rather than as a layer over it"
    );
    assert_ne!(
        light, dark,
        "one fill for both themes — the overlay is not reading the theme"
    );
}

/// **The status rail's band is not a control, and its dismissable line still
/// is** — named by its hover text, and taken by a click.
///
/// An anchored `egui::Area` registers a move widget over its whole rect, and
/// one that cannot move senses a click there to raise its layer — so without
/// a sense of its own the band read as one unnamed control the width of the
/// window. The first half holds that no widget on this frame senses a click
/// without also sensing a drag.
///
/// The second half holds that silencing the band left the line a control:
/// resting on it paints its hover text, which is its name, and a click on it
/// dismisses it. A fix that silenced the line with the band — a sense taken
/// off the label, or the rail drawn outside the hit test — reddens here.
///
/// It does not tell a hover sense on the Area from `interactable(false)`, and
/// that is measured rather than assumed: on egui 0.35 both hover and click go
/// through the widget hit test, which does not read the layer's flag, so the
/// line kept its tooltip and its click under either.
#[test]
fn the_status_rails_band_is_not_a_control_and_its_line_still_is() {
    let verb = Verb::new("clear-selection");
    let entries = vec![StatusEntry {
        id: "selection",
        side: StatusSide::Leading,
        text: "price > 200000".into(),
        tone: Tone::Neutral,
        hide: HideAffordance::Verb(verb),
    }];
    let ctx = egui::Context::default();
    ctx.all_styles_mut(|style| style.interaction.tooltip_delay = 0.0);
    let draw = |events: Vec<egui::Event>| {
        let mut out = chrome::StatusDrawn::default();
        let input = egui::RawInput {
            screen_rect: Some(PANE),
            events,
            ..Default::default()
        };
        let full = ctx.run_ui(input, |ui| {
            let drawn = egui::Panel::bottom("status-band")
                .resizable(false)
                .exact_size(chrome::status_rail_height())
                .frame(chrome::band_frame(Mode::Light))
                .show(ui, |ui| {
                    chrome::status_band(ui, &entries, chrome::StatusCentre::None, Mode::Light)
                });
            out = drawn.inner;
            out.rect = Some(drawn.response.rect);
        });
        (out, full.shapes)
    };

    draw(Vec::new());
    let (drawn, _) = draw(Vec::new());
    let band = drawn.rect.expect("a status band draws its band");
    let click_only: Vec<(egui::Id, egui::Rect)> = ctx.viewport(|vp| {
        vp.prev_pass
            .widgets
            .layers()
            .flat_map(|(_, rects)| rects.iter())
            .filter(|w| {
                w.enabled
                    && w.sense.senses_click()
                    && !w.sense.senses_drag()
                    && w.interact_rect.is_positive()
            })
            .map(|w| (w.id, w.interact_rect))
            .collect()
    });
    assert!(
        click_only.is_empty(),
        "the band at {band:?} registered click-only widgets {click_only:?}, which \
         read as controls with no name"
    );

    let line = drawn
        .controls
        .first()
        .expect("the dismissable line is recorded as a control")
        .clone();
    assert_eq!(line.by, chrome::NamedBy::Hover);
    assert!(line.name.starts_with("dismiss"), "{:?}", line.name);
    let at = line.rect.center();

    // Rest the pointer on the line until egui reads it as still, then read
    // the frame's galleys for the line's name.
    draw(vec![egui::Event::PointerMoved(at)]);
    let mut shapes = Vec::new();
    for _ in 0..8 {
        shapes = draw(Vec::new()).1;
    }
    let painted: Vec<String> = shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => Some(text.galley.text().to_string()),
            _ => None,
        })
        .collect();
    assert!(
        painted.contains(&line.name),
        "resting on the line at {at:?} painted no {:?}; it painted {painted:?}",
        line.name
    );

    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    // Press and release on separate frames: the line senses a drag as well,
    // and egui decides click-or-drag on the release.
    draw(vec![button(true)]);
    let (clicked, _) = draw(vec![button(false)]);
    assert_eq!(
        clicked.dismissed,
        vec![verb],
        "a click on the line at {at:?} did not dismiss it"
    );
}

/// The status band paints the frame its region declares, and that frame is
/// the frame tone, on a real tessellated frame rather than by agreeing with
/// itself.
///
/// `painted` reads the vertices that reached the mesh, so a fill that is
/// resolved and then goes unpainted, or is painted and then clipped, leaves
/// this frame with no vertex to find. The fill's bound is held to the band's
/// own rectangle, so the tone reaches each of its edges.
#[test]
fn the_status_band_paints_the_frame_its_region_declares() {
    let entries = vec![StatusEntry {
        id: "rows",
        side: StatusSide::Leading,
        text: "40 rows".into(),
        tone: Tone::Neutral,
        hide: HideAffordance::WithRail,
    }];
    let status = brightfield_workbench::arrangement::default_arrangement()
        .expect_region(brightfield_workbench::arrangement::STATUS_BAND);
    assert_eq!(status.frame, RegionFrame::Band);
    for mode in [Mode::Light, Mode::Dark] {
        let tone = chrome::colour(meridian_design::semantic(mode.is_dark()).surfaces.frame);
        let ((declared, band), primitives) = frame_pixels(|ui| {
            let frame = chrome::region_frame(status.frame, mode);
            let fill = frame.fill;
            let drawn = egui::Panel::bottom("status-band")
                .resizable(false)
                .show_separator_line(false)
                .exact_size(chrome::status_rail_height())
                .frame(frame)
                .show(ui, |ui| {
                    chrome::status_band(ui, &entries, chrome::StatusCentre::None, mode)
                });
            (fill, drawn.response.rect)
        });
        assert_eq!(declared, tone, "the status band declares the frame tone");
        let filled = painted(&primitives, declared).expect(
            "nothing on the frame was painted in the fill the status region's \
             own frame declares",
        );
        assert!(
            filled.contains_rect(band.shrink(1.0)),
            "the frame tone reached {filled:?} of the band's {band:?}"
        );
    }
}

/// A region with no frame paints nothing, which is what makes an unfinished
/// one read as unfinished rather than as a deliberate treatment.
#[test]
fn an_undeclared_frame_paints_nothing() {
    let frame = chrome::unstyled_frame();
    assert_eq!(
        frame.fill.a(),
        0,
        "a plausible-looking default hides the gap"
    );
    assert_eq!(frame.inner_margin, egui::Margin::ZERO);
    assert_eq!(frame.stroke.width, 0.0);
}

/// Each declared frame resolves to the function it names.
///
/// The dispatcher is where a `RegionFrame` becomes an `egui::Frame`, so two
/// arms crossed there would give a band a rail's box and a rail a band's,
/// while the rest of the tree went on agreeing with itself.
#[test]
fn each_region_frame_resolves_to_the_function_it_names() {
    for mode in [Mode::Light, Mode::Dark] {
        assert_eq!(
            chrome::region_frame(RegionFrame::Band, mode),
            chrome::band_frame(mode)
        );
        assert_eq!(
            chrome::region_frame(RegionFrame::Rail, mode),
            chrome::rail_frame(mode)
        );
        assert_eq!(
            chrome::region_frame(RegionFrame::Canvas, mode),
            chrome::canvas_frame(mode)
        );
        assert_eq!(
            chrome::region_frame(RegionFrame::Overlay, mode),
            chrome::overlay_frame(mode)
        );
        assert_eq!(
            chrome::region_frame(RegionFrame::Unstyled, mode),
            chrome::unstyled_frame()
        );
    }
    assert_ne!(
        chrome::region_frame(RegionFrame::Band, Mode::Light),
        chrome::region_frame(RegionFrame::Rail, Mode::Light),
        "a band and a rail resolve to one box, so crossed arms would not show"
    );
}

#[test]
fn the_status_rail_draws_both_sides() {
    let entries = vec![
        StatusEntry {
            id: "message",
            side: StatusSide::Leading,
            text: "Yanked".into(),
            tone: Tone::Good,
            hide: HideAffordance::Transient { ms: 1500 },
        },
        StatusEntry {
            id: "rows",
            side: StatusSide::Trailing,
            text: "40 rows".into(),
            tone: Tone::Neutral,
            hide: HideAffordance::WithRail,
        },
    ];
    let out =
        frame(|ui| chrome::status_band(ui, &entries, chrome::StatusCentre::None, Mode::Light));
    assert_eq!(out.drawn, vec!["message", "rows"]);
    assert!(out.dismissed.is_empty());
}

/// **An id is a name, not a slot.** Two entries sharing one id draw BOTH, in
/// the order they were handed over. Nothing in this tree dedups status entries
/// by id: `Subject::with_status` pushes onto a `Vec` and the band iterates it.
///
/// This is asserted because three separate comments claimed the opposite — that
/// an id "replaces an entry in place" — and one of them drew the consequence
/// backwards, saying a shared id would let the last write *silence* the other.
/// A reader reasoning from either would design against a mechanism that is not
/// here: they would reuse an id expecting a swap and get two lines, or avoid a
/// duplicate id to prevent a loss that cannot happen. The comments are gone; the
/// behaviour they were about now has a test, so restoring them would be
/// restoring a claim this file refutes by name.
#[test]
fn two_entries_sharing_an_id_both_draw() {
    let line = |text: &str| StatusEntry {
        id: "same",
        side: StatusSide::Trailing,
        text: text.into(),
        tone: Tone::Neutral,
        hide: HideAffordance::WithRail,
    };
    let entries = vec![line("first"), line("second")];
    let out =
        frame(|ui| chrome::status_band(ui, &entries, chrome::StatusCentre::None, Mode::Light));
    assert_eq!(
        out.drawn,
        vec!["same", "same"],
        "the rail draws every entry it is handed; an id does not replace one"
    );
}

#[test]
fn a_transient_entry_goes_when_its_time_is_up() {
    let entries = vec![StatusEntry {
        id: "yanked",
        side: StatusSide::Leading,
        text: "Yanked".into(),
        tone: Tone::Good,
        hide: HideAffordance::Transient { ms: 1500 },
    }];
    let ctx = egui::Context::default();
    let draw_at = |time: f64, list: &[StatusEntry]| {
        let mut out = chrome::StatusDrawn::default();
        let input = egui::RawInput {
            screen_rect: Some(PANE),
            time: Some(time),
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| {
            out = chrome::status_band(ui, list, chrome::StatusCentre::None, Mode::Light);
        });
        out
    };

    assert_eq!(
        draw_at(1.0, &entries).drawn,
        vec!["yanked"],
        "a transient entry draws when it first arrives"
    );
    assert_eq!(
        draw_at(2.0, &entries).drawn,
        vec!["yanked"],
        "a transient entry stays while time remains"
    );
    assert!(
        draw_at(2.6, &entries).drawn.is_empty(),
        "a transient entry goes once its lifetime has elapsed"
    );
    // Once removed and shown again later, it gets a fresh lifetime.
    assert!(draw_at(2.7, &[]).drawn.is_empty());
    assert_eq!(
        draw_at(3.0, &entries).drawn,
        vec!["yanked"],
        "a fresh appearance of the same transient entry draws again"
    );
    // Resetting the transient clock while the entry is still present restarts
    // its lifetime without requiring an absent frame in between.
    assert!(draw_at(4.6, &entries).drawn.is_empty());
    chrome::reset_status_transient(&ctx, "yanked");
    assert_eq!(
        draw_at(4.7, &entries).drawn,
        vec!["yanked"],
        "reset_status_transient restarts the lifetime for a repeated event"
    );
}

#[test]
fn a_narrow_status_band_keeps_its_trailing_entry_visible() {
    let entries = vec![
        StatusEntry {
            id: "lead",
            side: StatusSide::Leading,
            text: "a very long node name · Grid · column installs_30d_rolling_average".into(),
            tone: Tone::Neutral,
            hide: HideAffordance::WithRail,
        },
        StatusEntry {
            id: "state",
            side: StatusSide::Trailing,
            text: "240 rows · idle".into(),
            tone: Tone::Neutral,
            hide: HideAffordance::WithRail,
        },
    ];
    let narrow = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(180.0, chrome::status_rail_height()),
    );
    let ctx = egui::Context::default();
    let full = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(narrow),
            ..Default::default()
        },
        |ui| {
            let _ = chrome::status_band(ui, &entries, chrome::StatusCentre::None, Mode::Light);
        },
    );
    let trailing = full
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text() == "240 rows · idle" => Some((
                text.galley.rect.translate(text.pos.to_vec2()),
                clipped.clip_rect,
            )),
            _ => None,
        })
        .expect("the trailing entry drew");
    assert!(
        trailing.1.contains_rect(trailing.0.shrink(0.5)),
        "the trailing entry {:?} was clipped by {:?} in a narrow band",
        trailing.0,
        trailing.1
    );
}

/// **A long leading line gives way, with an ellipsis, before the trailing count.**
///
/// A map brush's condition can be wider than the band. Drawn whole, it ran to
/// the trailing count's edge and was cut there mid-character, so the selected
/// count after it read into the row count (`8 of 7,69 353 rows`). The widest
/// leading entry is now cut short first: every leading entry ends clear of the
/// trailing one, the short entries after the long one are drawn whole, and the
/// long one ends in an ellipsis.
#[test]
fn a_long_leading_line_gives_way_before_the_trailing_count() {
    let condition = "$brush = (\"longitude\" >= -122.4 AND \"longitude\" <= -71.1 \
                     AND \"latitude\" >= 25.2 AND \"latitude\" <= 49.8)";
    let entries = vec![
        StatusEntry {
            id: "lead",
            side: StatusSide::Leading,
            text: "airports · Grid".into(),
            tone: Tone::Neutral,
            hide: HideAffordance::WithRail,
        },
        StatusEntry {
            id: "condition",
            side: StatusSide::Leading,
            text: condition.into(),
            tone: Tone::Neutral,
            hide: HideAffordance::WithRail,
        },
        StatusEntry {
            id: "selected",
            side: StatusSide::Leading,
            text: "8 of 7,698 rows selected".into(),
            tone: Tone::Neutral,
            hide: HideAffordance::WithRail,
        },
        StatusEntry {
            id: "state",
            side: StatusSide::Trailing,
            text: "7,698 rows · idle".into(),
            tone: Tone::Neutral,
            hide: HideAffordance::WithRail,
        },
    ];
    let band = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(560.0, chrome::status_rail_height()),
    );
    let ctx = egui::Context::default();
    let mut drawn = None;
    let full = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(band),
            ..Default::default()
        },
        |ui| {
            drawn = Some(chrome::status_band(
                ui,
                &entries,
                chrome::StatusCentre::None,
                Mode::Light,
            ));
        },
    );
    let drawn = drawn.expect("the frame ran");
    let rect_of = |id: &str| {
        drawn
            .rects
            .iter()
            .find(|(drawn_id, _)| *drawn_id == id)
            .map(|(_, r)| *r)
            .unwrap_or_else(|| panic!("{id} drew"))
    };
    let trailing = rect_of("state");
    for id in ["lead", "condition", "selected"] {
        let r = rect_of(id);
        assert!(
            r.right() < trailing.left(),
            "{id} ({r:?}) runs into the trailing count ({trailing:?})"
        );
    }
    // Each drawn line, and whether its galley was cut short with an ellipsis.
    let texts: Vec<(String, bool)> = full
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => Some((text.galley.text().to_owned(), text.galley.elided)),
            _ => None,
        })
        .collect();
    let elided = |line: &str| {
        texts
            .iter()
            .find(|(t, _)| t == line)
            .map(|(_, e)| *e)
            .unwrap_or_else(|| panic!("{line} drew: {texts:?}"))
    };
    assert!(
        !elided("8 of 7,698 rows selected"),
        "the selected count after the condition is drawn whole"
    );
    assert!(!elided("airports · Grid"), "the short lead is drawn whole");
    assert!(
        elided(condition),
        "the condition is the line cut short, with an ellipsis"
    );
}

// ---------------------------------------------------------------------------
// The focus spike
// ---------------------------------------------------------------------------

/// **The question this step existed to answer.** `Subject` is meaningless
/// without a reliable answer to "which pane is focused", and `egui_tiles`
/// never reports focus, so the shell has to derive it. The candidate
/// mechanism is a pane-background rect sensed for clicks. The doubt was
/// whether a `ScrollArea` filling the pane swallows the click before the
/// background sees it.
///
/// Measured answer, and it is the one that makes the mechanism usable: the
/// background rect is interacted with *before* the scroll area is built, so
/// it is registered first and the scroll area sits above it — but egui's hit
/// test resolves to the background wherever the scroll area has no widget
/// under the pointer, because a `ScrollArea` that does not need to scroll
/// senses nothing. A click on empty space inside a scrolling pane therefore
/// focuses the pane.
///
/// The caveat, also measured below: a click that lands on a widget inside the
/// scroll area does *not* reach the background. That is correct behaviour —
/// the widget is what was clicked — which is why focus also has to be moved
/// by the pane-cycle verbs and by any pane that calls
/// `ItemCtx::take_focus()`, rather than by the background rect alone.
#[test]
fn clicking_a_panes_empty_background_focuses_it_even_under_a_scroll_area() {
    assert!(background_click_seen_at(egui::pos2(200.0, 250.0)));
}

#[test]
fn clicking_a_widget_inside_the_pane_does_not_also_hit_the_background() {
    // The button is at the very top-left of the scroll area's content.
    assert!(!background_click_seen_at(egui::pos2(20.0, 12.0)));
}

/// Draw a pane whose body is a `ScrollArea` with one widget in it, then click
/// at `click` on the next frame and report whether the pane background saw
/// the click.
fn background_click_seen_at(click: egui::Pos2) -> bool {
    let ctx = egui::Context::default();
    let mut saw = false;

    let draw = |input: egui::RawInput, saw: &mut bool| {
        let _ = ctx.run_ui(input, |ui| {
            let rect = ui.max_rect();
            let bg = ui.interact(rect, ui.id().with("pane-bg"), egui::Sense::click());
            if bg.clicked() {
                *saw = true;
            }
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            egui::ScrollArea::vertical().show(&mut child, |ui| {
                let _ = ui.button("a widget");
            });
        });
    };

    // Frame one registers the widget rects the next frame hit-tests against.
    draw(
        egui::RawInput {
            screen_rect: Some(PANE),
            ..Default::default()
        },
        &mut saw,
    );

    let modifiers = egui::Modifiers::default();
    draw(
        egui::RawInput {
            screen_rect: Some(PANE),
            events: vec![
                egui::Event::PointerMoved(click),
                egui::Event::PointerButton {
                    pos: click,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers,
                },
                egui::Event::PointerButton {
                    pos: click,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers,
                },
            ],
            ..Default::default()
        },
        &mut saw,
    );

    saw
}

// ---------------------------------------------------------------------------
// A rail's names are line tabs
// ---------------------------------------------------------------------------

const RAIL_NAMES: [&str; 3] = ["Steps", "Controls", "Notes"];

/// Where the fixture strip is drawn: the rail's own measure, across the pane.
fn strip_rect() -> egui::Rect {
    egui::Rect::from_min_size(
        egui::pos2(0.0, 50.0),
        egui::vec2(PANE.width(), chrome::rail_selector_height()),
    )
}

/// One frame of a rail's strip on a `Context` the caller keeps, so a press and
/// its release can be two frames of the same window.
fn strip_frame(
    ctx: &egui::Context,
    names: &[&str],
    active: usize,
    width: f32,
    events: Vec<egui::Event>,
) -> (chrome::StripDrawn, Vec<egui::Shape>) {
    // The theme the app installs, so `line_tabs` — which reads light or dark off
    // the `Ui`'s visuals — draws in the same mode the strip is asked to.
    meridian_egui::theme::apply(ctx, Mode::Light);
    let mut drawn = None;
    let full = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(PANE),
            events,
            ..Default::default()
        },
        |ui| {
            let rect = egui::Rect::from_min_size(
                strip_rect().min,
                egui::vec2(width, strip_rect().height()),
            );
            drawn = Some(chrome::rail_selector(
                ui,
                rect,
                names,
                active,
                Some(chrome::Collapse {
                    caret: chrome::Caret::Up,
                    hint: "Show the ledger",
                }),
                chrome::Trailing {
                    summary: Some("not run"),
                    keycap: None,
                    action: None,
                },
                Mode::Light,
            ));
        },
    );
    (
        drawn.expect("the frame body always runs"),
        flat(full.shapes),
    )
}

/// A frame's shapes with the nested ones taken out, so a test reads the rects
/// and text the frame asked to paint rather than the containers around them.
fn flat(shapes: Vec<egui::epaint::ClippedShape>) -> Vec<egui::Shape> {
    fn walk(shape: egui::Shape, out: &mut Vec<egui::Shape>) {
        match shape {
            egui::Shape::Vec(inner) => inner.into_iter().for_each(|s| walk(s, out)),
            other => out.push(other),
        }
    }
    let mut out = Vec::new();
    for clipped in shapes {
        walk(clipped.shape, &mut out);
    }
    out
}

/// Every rect the frame filled in exactly `ink`.
fn filled(shapes: &[egui::Shape], ink: egui::Color32) -> Vec<egui::Rect> {
    shapes
        .iter()
        .filter_map(|shape| match shape {
            egui::Shape::Rect(rect) if rect.fill == ink => Some(rect.rect),
            _ => None,
        })
        .collect()
}

/// The ink a frame set `word` in, read off the text shape that carries it.
fn ink_of(shapes: &[egui::Shape], word: &str) -> Option<egui::Color32> {
    shapes.iter().find_map(|shape| match shape {
        egui::Shape::Text(text) if text.galley.text() == word => {
            Some(text.galley.job.sections[0].format.color)
        }
        _ => None,
    })
}

/// A rail's names are `meridian-egui`'s line tabs: the open name in the text
/// ink over a bar `TAB_BAR_WIDTH` tall that stands on the strip's foot, the
/// others in the secondary ink, one rule under the whole strip — names, summary
/// and control alike — and no rect with an outline or a corner.
///
/// The bar's span is asserted against the rect the strip *reports* for the open
/// name. That rect is measured here from the words, and `line_tabs` lays the
/// same words out itself and reports no rect, so the two agreeing is what keeps
/// a click aimed at a reported rect landing on the word drawn there.
///
/// Watched failing: hand `line_tabs` an open index past the names and there is
/// no bar; delete the strip's trailing rule and the rule stops short of the
/// summary; add a pixel to `chrome::line_tab_width` and the bar no longer spans
/// the reported rect.
#[test]
fn a_rails_names_are_line_tabs_the_open_one_over_a_bar_and_one_rule_under_the_strip() {
    let sem = meridian_design::semantic(false);
    assert_eq!(
        control::TAB_BAR_WIDTH,
        2.0,
        "the bar under the open name is drawn 2px, and this asserts the token says so"
    );
    assert_ne!(
        sem.text.primary, sem.text.secondary,
        "the open and closed inks are one colour here, so the ink check below is empty"
    );

    let ctx = egui::Context::default();
    let (drawn, shapes) = strip_frame(&ctx, &RAIL_NAMES, 1, PANE.width(), Vec::new());
    let strip = drawn.rect;
    assert_eq!(
        drawn.names.len(),
        RAIL_NAMES.len(),
        "every name fits at this width"
    );

    let bars = filled(&shapes, chrome::colour(sem.tabs.active_bar));
    assert_eq!(bars.len(), 1, "one open name, one bar: {bars:?}");
    let bar = bars[0];
    assert!(
        (bar.height() - control::TAB_BAR_WIDTH).abs() < 0.01,
        "the bar is {} tall",
        bar.height()
    );
    assert!(
        (bar.bottom() - strip.bottom()).abs() < 0.01,
        "the bar stands on the strip's foot at {}, not at {}",
        strip.bottom(),
        bar.bottom()
    );
    assert!(
        (bar.left() - drawn.names[1].left()).abs() < 0.01
            && (bar.right() - drawn.names[1].right()).abs() < 0.01,
        "the bar spans {:?}, not the open name's reported rect {:?}",
        bar.x_range(),
        drawn.names[1].x_range()
    );

    let mut rules = filled(&shapes, chrome::colour(sem.borders.divider));
    rules.sort_by(|a, b| a.min.x.total_cmp(&b.min.x));
    let first = rules.first().expect("no rule under the strip");
    assert!(
        rules
            .iter()
            .all(|r| (r.bottom() - strip.bottom()).abs() < 0.01
                && (r.height() - first.height()).abs() < 0.01),
        "the rule is in pieces of different thickness or off the strip's foot: {rules:?}"
    );
    assert!(
        (first.left() - strip.left()).abs() < 0.01,
        "the rule starts at {}, not at the strip's left edge {}",
        first.left(),
        strip.left()
    );
    assert!(
        rules
            .windows(2)
            .all(|pair| pair[1].left() <= pair[0].right() + 0.01),
        "the rule has a gap in it: {rules:?}"
    );
    let reach = rules.iter().map(|r| r.right()).fold(f32::MIN, f32::max);
    assert!(
        (reach - strip.right()).abs() < 0.01,
        "the rule reaches {reach}, short of the strip's right edge {} where the \
         control is",
        strip.right()
    );

    // No name is boxed: no rect has an outline, and the one rect with a
    // corner is the strip's own fill, the head of the sheet it stands on,
    // rounded at its head and square at its foot.
    let outlined: Vec<_> = shapes
        .iter()
        .filter_map(|shape| match shape {
            egui::Shape::Rect(r) if r.stroke.width > 0.0 => Some(r.rect),
            _ => None,
        })
        .collect();
    assert!(
        outlined.is_empty(),
        "a rect with an outline was drawn: {outlined:?}"
    );
    let cornered: Vec<_> = shapes
        .iter()
        .filter_map(|shape| match shape {
            egui::Shape::Rect(r) if r.corner_radius != egui::CornerRadius::ZERO => Some(r),
            _ => None,
        })
        .collect();
    assert_eq!(
        cornered.len(),
        1,
        "a rect with a corner was drawn beside the strip's own fill"
    );
    let head = cornered[0];
    assert_eq!(head.rect, strip, "the rounded rect is not the strip's fill");
    assert_eq!(head.fill, chrome::colour(sem.surfaces.raised));
    assert!(
        head.corner_radius.nw > 0 && head.corner_radius.nw == head.corner_radius.ne,
        "the strip's head is not rounded as a sheet's is: {:?}",
        head.corner_radius
    );
    assert_eq!(
        (head.corner_radius.sw, head.corner_radius.se),
        (0, 0),
        "the strip's foot is rounded, which leaves a notch over the pane under it"
    );

    for (i, name) in RAIL_NAMES.iter().enumerate() {
        let want = if i == 1 {
            sem.text.primary
        } else {
            sem.text.secondary
        };
        assert_eq!(
            ink_of(&shapes, name),
            Some(chrome::colour(want)),
            "{name} is not in the {} ink",
            if i == 1 { "primary" } else { "secondary" }
        );
    }
}

/// A click on a name picks it — the open name as well as a closed one.
///
/// `line_tabs` reports a click on a closed tab and not on the open tab, because
/// the open tab is where its caller already is. A rail's caller is not there: a name picked in
/// a collapsed rail reopens it, and the name on show in a collapsed rail is the
/// open one.
///
/// Watched failing: drop the strip's own read of the open name and picking the
/// open name reports nothing; read only that and picking a closed name does.
#[test]
fn a_click_on_any_of_a_rails_names_is_a_pick_the_open_one_included() {
    let button = |at, pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    for (want, name) in RAIL_NAMES.iter().enumerate() {
        let ctx = egui::Context::default();
        let (drawn, _) = strip_frame(&ctx, &RAIL_NAMES, 1, PANE.width(), Vec::new());
        let at = drawn.names[want].center();
        strip_frame(
            &ctx,
            &RAIL_NAMES,
            1,
            PANE.width(),
            vec![egui::Event::PointerMoved(at)],
        );
        let (pressed, _) = strip_frame(&ctx, &RAIL_NAMES, 1, PANE.width(), vec![button(at, true)]);
        assert_eq!(pressed.picked, None, "a press alone picked a name");
        let (released, _) =
            strip_frame(&ctx, &RAIL_NAMES, 1, PANE.width(), vec![button(at, false)]);
        assert_eq!(
            released.picked,
            Some(want),
            "a click at {at:?}, on {}, did not pick it",
            name
        );
    }
}

/// A name that would reach under the collapse control or the summary is not
/// drawn: it would be a target the pointer cannot reach.
///
/// Measured against the strip's own trailing end rather than against a width
/// written here: the strip is drawn wide enough for all three names, then at the
/// width where the third would end under the summary.
///
/// Watched failing: delete the `break` in `chrome::strip`'s measuring loop and
/// the narrow strip reports the three names, one of them under the control.
#[test]
fn a_name_that_would_reach_under_the_control_is_dropped() {
    let ctx = egui::Context::default();
    let (wide, _) = strip_frame(&ctx, &RAIL_NAMES, 0, PANE.width(), Vec::new());
    assert_eq!(wide.names.len(), 3);
    let summary = wide.summary.expect("the fixture strip carries a summary");
    let last = wide.names[2];
    // Narrow the strip until the summary, which sits against its trailing end,
    // starts one point inside the third name — past the second's end.
    let narrow = PANE.width() - (summary.left() - last.right()) - 1.0;
    let (drawn, shapes) = strip_frame(&ctx, &RAIL_NAMES, 0, narrow, Vec::new());
    let summary = drawn
        .summary
        .expect("the narrow strip still carries its summary");
    assert_eq!(
        drawn.names.len(),
        2,
        "the third name ends at {} against a summary at {}",
        last.right() - (PANE.width() - narrow),
        summary.left()
    );
    assert!(drawn.names.iter().all(|n| n.right() <= summary.left()));
    assert!(
        ink_of(&shapes, RAIL_NAMES[2]).is_none(),
        "the dropped name was drawn anyway"
    );
}

/// **A strip's keycap sits between its summary and the collapse control it
/// stands for**, with every name left of all three: the key reads as the
/// control's, and the summary stays the line's own words.
///
/// Watched failing: drawing the keycap before the summary puts it left of the
/// summary, and drawing it without taking its room leaves the summary over it.
#[test]
fn a_strips_keycap_sits_between_its_summary_and_its_control() {
    let ctx = egui::Context::default();
    meridian_egui::theme::apply(&ctx, Mode::Light);
    let mut drawn = None;
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(PANE),
            ..Default::default()
        },
        |ui| {
            drawn = Some(chrome::rail_selector(
                ui,
                strip_rect(),
                &RAIL_NAMES,
                0,
                Some(chrome::Collapse {
                    caret: chrome::Caret::Down,
                    hint: "Hide the console",
                }),
                chrome::Trailing {
                    summary: Some("last run \u{b7} success"),
                    keycap: Some("\u{2318}J"),
                    action: None,
                },
                Mode::Light,
            ));
        },
    );
    let drawn = drawn.expect("the frame body always runs");
    let summary = drawn.summary.expect("the strip drew its summary");
    let keycap = drawn.keycap.expect("the strip drew its keycap");
    let control = drawn.control.expect("the strip drew its control");
    assert!(
        summary.right() <= keycap.left() && keycap.right() <= control.left(),
        "summary {summary:?}, keycap {keycap:?} and control {control:?} are not in that order"
    );
    assert_eq!(drawn.names.len(), RAIL_NAMES.len());
    assert!(drawn.names.iter().all(|n| n.right() <= summary.left()));
}

/// **The status band's Teaching centre draws the design system's teaching
/// message centred between the leading and trailing entries**: command name,
/// `" · next time, press"`, and keycap on one row.
#[test]
fn the_status_bands_teaching_centre_draws_the_teaching_message_centred() {
    let ctx = egui::Context::default();
    meridian_egui::theme::apply(&ctx, Mode::Light);
    let band_screen = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(720.0, chrome::status_rail_height()),
    );
    let entries = [
        StatusEntry {
            id: "lead",
            side: StatusSide::Leading,
            text: "table \u{b7} Grid".to_string(),
            tone: Tone::Neutral,
            hide: HideAffordance::WithRail,
        },
        StatusEntry {
            id: "trail",
            side: StatusSide::Trailing,
            text: "240 rows \u{b7} idle".to_string(),
            tone: Tone::Neutral,
            hide: HideAffordance::WithRail,
        },
    ];
    let mut shapes = Vec::new();
    for _ in 0..2 {
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(band_screen),
                ..Default::default()
            },
            |ui| {
                let _ = chrome::status_band(
                    ui,
                    &entries,
                    chrome::StatusCentre::Teaching {
                        command: "Filter rows",
                        keystroke: "W",
                    },
                    Mode::Light,
                );
            },
        );
        shapes = out.shapes;
    }

    fn collect_texts(shape: &egui::Shape, out: &mut Vec<(egui::Rect, String)>) {
        match shape {
            egui::Shape::Text(text) => {
                out.push((text.visual_bounding_rect(), text.galley.text().to_string()));
            }
            egui::Shape::Vec(children) => {
                for child in children {
                    collect_texts(child, out);
                }
            }
            _ => {}
        }
    }

    let mut texts = Vec::new();
    for clipped in &shapes {
        collect_texts(&clipped.shape, &mut texts);
    }
    let command = texts
        .iter()
        .find(|(_, t)| t == "Filter rows")
        .expect("the teaching command drew");
    let copy = texts
        .iter()
        .find(|(_, t)| t == " \u{b7} next time, press")
        .expect("the teaching copy drew");
    let key = texts
        .iter()
        .find(|(_, t)| t == "W")
        .expect("the teaching keycap drew");
    assert!(
        command.0.right() <= copy.0.left() + 1.0 && copy.0.right() <= key.0.left() + 1.0,
        "command {:?}, copy {:?}, and key {:?} are not left-to-right",
        command.0,
        copy.0,
        key.0
    );
    let span = command.0.union(copy.0).union(key.0);
    assert!(
        (span.center().x - band_screen.center().x).abs() < 4.0,
        "teaching span {span:?} is not centred on band {band_screen:?}"
    );
}
