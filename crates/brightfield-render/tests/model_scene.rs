//! The Ossie model scene, driven through a real GPU.
//!
//! The retail fixture is drawn in both modes and compared with a committed PNG;
//! the selection and hit-test checks read pixels and geometry directly. Needs a GPU
//! adapter, as the other render suites do. Baselines are written only when
//! `UPDATE_SNAPSHOTS=1` is set.

use std::path::PathBuf;

use brightfield_ossie::{layout, read, Model, ModelLayout, Role};
use brightfield_render::ink::ink;
use brightfield_render::model_scene::{
    card_port_point, hit_test, hit_test_detailed, label_rects, lay_out, render_model,
    render_model_interactive, DragWire, ModelFocus, ModelHit, ModelHover, PortSide, Selection,
};
use brightfield_render::vello_renderer::VelloRenderer;
use vello::Scene;

fn retail() -> Model {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../brightfield-ossie/fixtures/retail_extract/model.ossie.yaml");
    read(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn size(l: &ModelLayout) -> (u32, u32) {
    (l.width.ceil() as u32, l.height.ceil() as u32)
}

fn render(model: &Model, l: &ModelLayout, focus: &ModelFocus, dark: bool) -> Vec<u8> {
    let mut scene = Scene::new();
    render_model(&mut scene, model, l, focus, dark);
    let (w, h) = size(l);
    let canvas = ink(meridian_design::semantic(dark).surfaces.app);
    VelloRenderer::new()
        .lock()
        .unwrap()
        .render_to_pixels_with_base(&scene, w, h, canvas)
}

fn snapshot_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots")
        .join(format!("{name}.png"))
}

/// The adapter name the hosted macOS runner's paravirtual GPU reports.
const HOSTED_RUNNER: &str = "Apple Paravirtual device";

/// Whether this process renders on the hosted macOS runner's paravirtual GPU,
/// where pixel baseline comparisons against the reference Mac's PNGs are
/// skipped.
fn is_hosted_runner() -> bool {
    static HOSTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HOSTED.get_or_init(|| {
        brightfield_render::screen_lock::require_unlocked("model_scene::is_hosted_runner");
        let instance = vello::wgpu::Instance::default();
        pollster::block_on(instance.request_adapter(&vello::wgpu::RequestAdapterOptions::default()))
            .is_ok_and(|adapter| adapter.get_info().name == HOSTED_RUNNER)
    })
}

/// Compare with the committed PNG. A GPU and its driver may differ in the last bits of
/// antialiasing, so a pixel only counts as different past a few levels, and the frame
/// fails when more than half a percent of its pixels do. Pixel comparison is skipped
/// on the hosted macOS runner's paravirtual GPU after checking the rendered buffer.
fn assert_snapshot(name: &str, pixels: &[u8], (w, h): (u32, u32)) {
    assert!(
        w > 0 && h > 0 && pixels.len() == (w as usize) * (h as usize) * 4,
        "{name}: invalid rendered buffer ({w}x{h}, {} bytes)",
        pixels.len()
    );
    if is_hosted_runner() {
        return;
    }
    let path = snapshot_path(name);
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        image::save_buffer(&path, pixels, w, h, image::ColorType::Rgba8).unwrap();
        return;
    }
    let want = image::open(&path)
        .unwrap_or_else(|e| {
            panic!(
                "no baseline at {}: {e}; run with UPDATE_SNAPSHOTS=1 to write it",
                path.display()
            )
        })
        .to_rgba8();
    assert_eq!(
        (want.width(), want.height()),
        (w, h),
        "{name}: size changed"
    );
    let differing = want
        .as_raw()
        .chunks_exact(4)
        .zip(pixels.chunks_exact(4))
        .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 6))
        .count();
    let limit = (w as usize * h as usize) / 200;
    assert!(
        differing <= limit,
        "{name}: {differing} pixels differ (limit {limit})"
    );
}

#[test]
fn retail_baseline_light() {
    let (model, none) = (retail(), ModelFocus::default());
    let l = layout(&model);
    assert_snapshot(
        "model_retail_light",
        &render(&model, &l, &none, false),
        size(&l),
    );
}

#[test]
fn retail_baseline_dark() {
    let (model, none) = (retail(), ModelFocus::default());
    let l = layout(&model);
    assert_snapshot(
        "model_retail_dark",
        &render(&model, &l, &none, true),
        size(&l),
    );
}

fn pixel(pixels: &[u8], width: u32, x: f64, y: f64) -> [u8; 4] {
    let i = (y as usize * width as usize + x as usize) * 4;
    pixels[i..i + 4].try_into().unwrap()
}

#[test]
fn selection_dims_unconnected() {
    let model = retail();
    let l = layout(&model);
    let focus = ModelFocus {
        selected: Some(Selection::Relationship("transactions_products".into())),
    };
    let (w, _) = size(&l);
    for dark in [false, true] {
        let pixels = render(&model, &l, &focus, dark);
        let dimmed = ink(meridian_design::semantic(dark).text.disabled)
            .to_rgba8()
            .to_u8_array();
        let centre = |name: &str| {
            let c = l.cards.iter().find(|c| c.dataset == name).unwrap();
            pixel(&pixels, w, c.x + c.width / 2.0, c.y + c.height / 2.0)
        };
        // Loyalty visits joins neither end of the selected join.
        assert_eq!(centre("loyalty_visits"), dimmed, "dark={dark}");
        // Transactions is one end of it and keeps its own fill.
        assert_ne!(centre("transactions"), dimmed, "dark={dark}");
    }
}

#[test]
fn hit_test_finds_card_and_edge_label() {
    let model = retail();
    let l = layout(&model);
    let c = l.cards.iter().find(|c| c.dataset == "stores").unwrap();
    assert_eq!(
        hit_test(&l, c.x + c.width / 2.0, c.y + 4.0),
        Some(Selection::Dataset("stores".into()))
    );
    // Every join's label can be picked somewhere on the canvas.
    for e in &l.edges {
        let want = Selection::Relationship(e.relationship.clone());
        // Stepped finer than a pill is tall, so a visible pill cannot be skipped.
        let found = (0..l.height as i32 / 6)
            .flat_map(|y| (0..l.width as i32 / 6).map(move |x| (x * 6, y * 6)))
            .any(|(x, y)| hit_test(&l, f64::from(x), f64::from(y)).as_ref() == Some(&want));
        assert!(found, "no point selects {}", e.relationship);
    }
    assert_eq!(hit_test(&l, -5.0, -5.0), None);
}

/// How many pixels are drawn in exactly `colour`.
fn count_of(pixels: &[u8], colour: [u8; 4]) -> usize {
    pixels.chunks_exact(4).filter(|p| *p == colour).count()
}

#[test]
fn a_kept_possible_join_draws_solid_not_as_a_proposal() {
    let proposed = retail();
    let mut kept = proposed.clone();
    let join = kept
        .relationships
        .iter_mut()
        .find(|r| r.meta.grade == brightfield_ossie::Grade::Possible)
        .expect("the fixture has a possible join");
    join.meta.decided_by = brightfield_ossie::DecidedBy::Analyst;
    let none = ModelFocus::default();
    for dark in [false, true] {
        let proposal = ink(meridian_design::semantic(dark)
            .role(meridian_design::Role::Neutral)
            .foreground
            .base)
        .to_rgba8()
        .to_u8_array();
        // The proposal ink is the Neutral role's, which other marks may share, so the pixels it
        // covers are compared rather than counted from nothing.
        let l = layout(&proposed);
        let proposed_ink = count_of(&render(&proposed, &l, &none, dark), proposal);
        let l = layout(&kept);
        assert!(!l.edges.iter().any(|e| e.proposal));
        let kept_ink = count_of(&render(&kept, &l, &none, dark), proposal);
        // Once the analyst keeps it, its line and pill rim leave the proposal ink.
        assert!(
            kept_ink < proposed_ink,
            "dark={dark}: {kept_ink} proposal-ink pixels kept, {proposed_ink} proposed"
        );
    }
}

#[test]
fn hit_test_detailed_resolves_column_port_open_grid_pill_and_dataset() {
    let model = retail();
    let l = layout(&model);
    let card = l
        .cards
        .iter()
        .find(|c| c.dataset == "transactions")
        .expect("transactions card");
    assert!(
        !card.columns.is_empty(),
        "transactions card has preview columns"
    );

    let none_focus = ModelFocus::default();
    let none_hover = ModelHover::default();

    // Header midpoint hits the dataset card itself.
    assert_eq!(
        hit_test_detailed(
            &model,
            &l,
            &none_focus,
            &none_hover,
            None,
            card.x + card.width / 2.0,
            card.y + 10.0,
        ),
        Some(ModelHit::Dataset("transactions".into()))
    );

    // Column preview row midpoint hits CardColumn.
    let first_col = &card.columns[0].name;
    let (px, py) = card_port_point(card, Some(first_col), PortSide::Right);
    assert_eq!(
        hit_test_detailed(
            &model,
            &l,
            &none_focus,
            &none_hover,
            None,
            card.x + card.width / 2.0,
            py,
        ),
        Some(ModelHit::CardColumn {
            dataset: "transactions".into(),
            column: first_col.clone(),
        })
    );

    // When ports are hidden (unselected, unhovered, no drag), port points do not report CardPort.
    let (hx, hy) = card_port_point(card, None, PortSide::Left);
    assert_eq!(
        hit_test_detailed(&model, &l, &none_focus, &none_hover, None, hx - 2.0, hy),
        None
    );
    assert_eq!(
        hit_test_detailed(&model, &l, &none_focus, &none_hover, None, px - 2.0, py),
        Some(ModelHit::CardColumn {
            dataset: "transactions".into(),
            column: first_col.clone(),
        })
    );

    // Once the column is hovered, its right port is visible and hits CardPort.
    let col_hover = ModelHover {
        hovered: Some(ModelHit::CardColumn {
            dataset: "transactions".into(),
            column: first_col.clone(),
        }),
    };
    assert_eq!(
        hit_test_detailed(&model, &l, &none_focus, &col_hover, None, px, py),
        Some(ModelHit::CardPort {
            dataset: "transactions".into(),
            column: Some(first_col.clone()),
            side: PortSide::Right,
        })
    );

    // Once the card is selected, its left header port is visible and hits CardPort.
    let card_focus = ModelFocus {
        selected: Some(Selection::Dataset("transactions".into())),
    };
    assert_eq!(
        hit_test_detailed(&model, &l, &card_focus, &none_hover, None, hx, hy),
        Some(ModelHit::CardPort {
            dataset: "transactions".into(),
            column: None,
            side: PortSide::Left,
        })
    );

    // Open grid footer link hits CardOpenGrid.
    let open_y = card.open_grid_y.expect("open_grid_y on materialised card");
    assert_eq!(
        hit_test_detailed(
            &model,
            &l,
            &none_focus,
            &none_hover,
            None,
            card.x + card.width - 20.0,
            open_y + 10.0,
        ),
        Some(ModelHit::CardOpenGrid("transactions".into()))
    );

    // At least one relationship pill is hit as ModelHit::Relationship.
    let rel = &l.edges[0].relationship;
    let found_rel = (0..l.height as i32 / 6)
        .flat_map(|y| (0..l.width as i32 / 6).map(move |x| (x * 6, y * 6)))
        .any(|(x, y)| {
            hit_test_detailed(
                &model,
                &l,
                &none_focus,
                &none_hover,
                None,
                f64::from(x),
                f64::from(y),
            ) == Some(ModelHit::Relationship(rel.clone()))
        });
    assert!(found_rel, "no point hit relationship {rel}");
}

#[test]
fn active_drag_lights_unconnected_target_card_and_shows_drop_highlight_and_ports() {
    let model = retail();
    let l = layout(&model);
    // `promo_codes` has no relationship with `transactions`, so selecting `transactions`
    // normally dims `promo_codes`.
    let focus = ModelFocus {
        selected: Some(Selection::Dataset("transactions".into())),
    };
    let tx = l
        .cards
        .iter()
        .find(|c| c.dataset == "transactions")
        .unwrap();
    let promo = l.cards.iter().find(|c| c.dataset == "promo_codes").unwrap();
    let target_col = promo.columns[0].name.clone();
    let from_pos = card_port_point(tx, None, PortSide::Right);
    let to_pos = card_port_point(promo, Some(&target_col), PortSide::Left);
    let drag = DragWire {
        from_dataset: "transactions".into(),
        from_column: None,
        from_pos,
        cursor_pos: to_pos,
        hover_target: Some(("promo_codes".into(), Some(target_col.clone()))),
    };

    // During drag, the unconnected target card's column port is visible and hit-testable.
    assert_eq!(
        hit_test_detailed(
            &model,
            &l,
            &focus,
            &ModelHover::default(),
            Some(&drag),
            to_pos.0,
            to_pos.1,
        ),
        Some(ModelHit::CardPort {
            dataset: "promo_codes".into(),
            column: Some(target_col),
            side: PortSide::Left,
        })
    );

    let (w, h) = size(&l);
    for dark in [false, true] {
        let dimmed = ink(meridian_design::semantic(dark).text.disabled)
            .to_rgba8()
            .to_u8_array();
        let drag_border = ink(meridian_design::semantic(dark).drag_drop.drag_border)
            .to_rgba8()
            .to_u8_array();

        let mut scene = Scene::new();
        render_model_interactive(
            &mut scene,
            &model,
            &l,
            &focus,
            &ModelHover::default(),
            Some(&drag),
            dark,
        );
        let canvas = ink(meridian_design::semantic(dark).surfaces.app);
        let pixels = VelloRenderer::new()
            .lock()
            .unwrap()
            .render_to_pixels_with_base(&scene, w, h, canvas);

        // `promo_codes` is no longer flattened to the dimmed plate while dragging.
        let body_pixel = pixel(&pixels, w, promo.x + promo.width / 2.0, promo.y + 4.0);
        assert_ne!(
            body_pixel, dimmed,
            "dark={dark}: unconnected drop target must stay lit during drag"
        );
        // The drop-target border colour appears along the target card's top edge.
        let border_pixel = pixel(&pixels, w, promo.x + promo.width / 2.0, promo.y);
        assert_eq!(
            border_pixel, drag_border,
            "dark={dark}: unconnected drop target must draw drag_border"
        );
    }
}

#[test]
fn render_model_interactive_draws_ports_drag_wire_and_badges_in_light_and_dark() {
    let mut model = retail();
    model
        .datasets
        .iter_mut()
        .find(|d| d.name == "transactions")
        .unwrap()
        .meta
        .rows = Some(33_237);
    model
        .relationships
        .iter_mut()
        .find(|r| r.name == "transactions_customers")
        .unwrap()
        .meta
        .evidence
        .parent_duplicates = 2;

    let l = layout(&model);
    let tx = l
        .cards
        .iter()
        .find(|c| c.dataset == "transactions")
        .unwrap();
    let cust = l.cards.iter().find(|c| c.dataset == "customers").unwrap();
    let col = tx.columns[0].name.clone();
    let from_pos = card_port_point(tx, Some(&col), PortSide::Right);
    let target_col = cust.columns[0].name.clone();
    let to_pos = card_port_point(cust, Some(&target_col), PortSide::Left);

    let hover = ModelHover {
        hovered: Some(ModelHit::CardPort {
            dataset: "transactions".into(),
            column: Some(col.clone()),
            side: PortSide::Right,
        }),
    };
    let drag = DragWire {
        from_dataset: "transactions".into(),
        from_column: Some(col),
        from_pos,
        cursor_pos: to_pos,
        hover_target: Some(("customers".into(), Some(target_col))),
    };

    let (w, h) = size(&l);
    for dark in [false, true] {
        let resting = render(&model, &l, &ModelFocus::default(), dark);
        let mut scene = Scene::new();
        render_model_interactive(
            &mut scene,
            &model,
            &l,
            &ModelFocus::default(),
            &hover,
            Some(&drag),
            dark,
        );
        let canvas = ink(meridian_design::semantic(dark).surfaces.app);
        let interactive = VelloRenderer::new()
            .lock()
            .unwrap()
            .render_to_pixels_with_base(&scene, w, h, canvas);

        assert_ne!(
            resting, interactive,
            "dark={dark}: hover ports and drag wire must change rendered pixels"
        );
        let danger = ink(meridian_design::semantic(dark)
            .role(meridian_design::Role::Danger)
            .background
            .base)
        .to_rgba8()
        .to_u8_array();
        assert!(
            count_of(&interactive, danger) > 0,
            "dark={dark}: fan-out join should draw a Danger badge"
        );
    }
}

/// A join between two cards of one band swings outside the band, where its label once ran past
/// the canvas: off the right for entities, off the left for events, off the foot for the row
/// below.
#[test]
fn every_join_label_and_curve_lies_inside_the_canvas_whatever_band_its_cards_share() {
    for role in [Role::Entity, Role::Event, Role::Reference] {
        let mut model = retail();
        for d in &mut model.datasets {
            d.meta.role = role;
        }
        let l = lay_out(&model);
        let labels: Vec<_> = label_rects(&l).into_iter().flatten().collect();
        assert!(!labels.is_empty(), "{role:?}: the joins are labelled");
        for r in &labels {
            assert!(
                r.x0 >= 0.0 && r.y0 >= 0.0 && r.x1 <= l.width && r.y1 <= l.height,
                "{role:?}: label {r:?} leaves the {} by {} canvas",
                l.width,
                l.height
            );
        }
        // The curves' own reach, read from the pixels: nothing is drawn on the canvas's rim.
        let (w, h) = size(&l);
        let pixels = render(&model, &l, &ModelFocus::default(), false);
        let empty = ink(meridian_design::semantic(false).surfaces.app)
            .to_rgba8()
            .to_u8_array();
        let rim = (0..w)
            .flat_map(|x| [(x, 0), (x, h - 1)])
            .chain((0..h).flat_map(|y| [(0, y), (w - 1, y)]));
        for (x, y) in rim {
            assert_eq!(
                pixel(&pixels, w, f64::from(x), f64::from(y)),
                empty,
                "{role:?}: something is cut off at ({x}, {y})"
            );
        }
        // A click on a label still finds its join.
        for (e, r) in l.edges.iter().zip(label_rects(&l)) {
            let c = r.expect("labelled").center();
            assert!(
                matches!(hit_test(&l, c.x, c.y), Some(Selection::Relationship(_))),
                "{role:?}: no join under {}'s label",
                e.relationship
            );
        }
    }
}

#[test]
fn a_model_whose_labels_already_fit_is_laid_out_unchanged() {
    let model = retail();
    assert_eq!(lay_out(&model), layout(&model));
}

#[test]
fn a_marginal_roles_marker_is_outlined_and_a_clear_ones_filled() {
    let centre = |entity: f64, event: f64| {
        let mut m = retail();
        let d = m.datasets.iter_mut().find(|d| d.name == "stores").unwrap();
        d.meta.role_scores = Some(brightfield_ossie::RoleScores {
            entity,
            event,
            reference: 0.0,
            bridge: 0.0,
            snapshot: 0.0,
            unclear: 0.0,
            other: serde_json::Map::new(),
        });
        let l = layout(&m);
        let pixels = render(&m, &l, &ModelFocus::default(), false);
        let card = l.cards.iter().find(|c| c.dataset == "stores").unwrap();
        // The marker is an 8 px square, 12 px in from the card's left and top.
        const PAD: f64 = 12.0;
        let (w, _) = size(&l);
        let edge = card.x + PAD + 1.0;
        (
            pixel(&pixels, w, card.x + PAD + 4.0, card.y + 16.0),
            pixel(&pixels, w, edge, card.y + 16.0),
        )
    };
    let (clear, clear_edge) = centre(1.0, 0.0);
    let (marginal, marginal_edge) = centre(1.0, 0.8);
    assert_eq!(clear, clear_edge, "a clear role's marker is one colour");
    assert_ne!(marginal, marginal_edge, "a marginal one is hollow");
    assert_eq!(marginal_edge, clear_edge, "in the same role colour");
}
