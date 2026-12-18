//! The Ossie model scene, driven through a real GPU.
//!
//! The retail fixture is drawn in both modes and compared with a committed PNG;
//! the selection and hit-test checks read pixels and geometry directly. Needs a GPU
//! adapter, as the other render suites do. Baselines are written only when
//! `UPDATE_SNAPSHOTS=1` is set.

use std::path::PathBuf;

use brightfield_ossie::{layout, read, Model, ModelLayout};
use brightfield_render::ink::ink;
use brightfield_render::model_scene::{
    card_port_point, hit_test, hit_test_detailed, render_model, render_model_interactive, DragWire,
    ModelFocus, ModelHit, ModelHover, PortSide, Selection,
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

/// Compare with the committed PNG. A GPU and its driver may differ in the last bits of
/// antialiasing, so a pixel only counts as different past a few levels, and the frame
/// fails when more than half a percent of its pixels do.
fn assert_snapshot(name: &str, pixels: &[u8], (w, h): (u32, u32)) {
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

    // Header midpoint hits the dataset card itself.
    assert_eq!(
        hit_test_detailed(&l, card.x + card.width / 2.0, card.y + 10.0),
        Some(ModelHit::Dataset("transactions".into()))
    );

    // Column preview row midpoint hits CardColumn.
    let first_col = &card.columns[0].name;
    let (_, col_y) = card_port_point(card, Some(first_col), PortSide::Right);
    assert_eq!(
        hit_test_detailed(&l, card.x + card.width / 2.0, col_y),
        Some(ModelHit::CardColumn {
            dataset: "transactions".into(),
            column: first_col.clone(),
        })
    );

    // Right column port hits CardPort with column name and PortSide::Right.
    let (px, py) = card_port_point(card, Some(first_col), PortSide::Right);
    assert_eq!(
        hit_test_detailed(&l, px, py),
        Some(ModelHit::CardPort {
            dataset: "transactions".into(),
            column: Some(first_col.clone()),
            side: PortSide::Right,
        })
    );

    // Left header port hits CardPort with column None and PortSide::Left.
    let (hx, hy) = card_port_point(card, None, PortSide::Left);
    assert_eq!(
        hit_test_detailed(&l, hx, hy),
        Some(ModelHit::CardPort {
            dataset: "transactions".into(),
            column: None,
            side: PortSide::Left,
        })
    );

    // Open grid footer link hits CardOpenGrid.
    let open_y = card.open_grid_y.expect("open_grid_y on materialised card");
    assert_eq!(
        hit_test_detailed(&l, card.x + card.width - 20.0, open_y + 10.0),
        Some(ModelHit::CardOpenGrid("transactions".into()))
    );

    // At least one relationship pill is hit as ModelHit::Relationship.
    let rel = &l.edges[0].relationship;
    let found_rel = (0..l.height as i32 / 6)
        .flat_map(|y| (0..l.width as i32 / 6).map(move |x| (x * 6, y * 6)))
        .any(|(x, y)| {
            hit_test_detailed(&l, f64::from(x), f64::from(y))
                == Some(ModelHit::Relationship(rel.clone()))
        });
    assert!(found_rel, "no point hit relationship {rel}");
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
