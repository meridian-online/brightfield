//! The Protocol graph fitted to its pane, photographed at the two drawings
//! that replace the cards. `tests/graph_fit.rs` holds what the key does; this
//! holds what the small graph looks like, over a run in which one step failed.

use brightfield_protocol::contract_graph::SeamStatus;
use brightfield_protocol::layout::Flow;
use brightfield_render::asset_scene::detail::GraphDetail;
use brightfield_shell::capture::{capture_png_staged, WindowCapture};
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::load_protocol_offline;
use brightfield_shell::window::Boot;

use crate::support::harness::key_down;

const EDGAR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../examples/protocol/edgar_gleif/arcform.yaml"
);

/// The step the photographed run stopped at, and the ones after it.
const FAILED: &str = "tier";
const NOT_REACHED: [&str; 4] = ["package", "export_edgar_gleif", "validate", "describe"];

/// The whole graph open and fitted, in a window of `size`, against the
/// committed picture `name`.
fn fitted(flow: Flow, mode: Mode, size: (f32, f32), detail: GraphDetail, name: &str) {
    std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);
    let mut inputs = load_protocol_offline(EDGAR).expect("load edgar_gleif offline");
    let steps = &inputs.graph_full.seams;
    for named in NOT_REACHED.iter().chain([&FAILED]) {
        assert!(
            steps.contains_key(*named),
            "the example has no step {named}"
        );
    }
    inputs.statuses = steps
        .keys()
        .map(|step| {
            let status = match step.as_str() {
                FAILED => SeamStatus::Failed,
                step if NOT_REACHED.contains(&step) => SeamStatus::NotRun,
                _ => SeamStatus::Ok,
            };
            (step.clone(), status)
        })
        .collect();
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(&dir).expect("the captures' folder");
    let out = dir.join(format!("{name}.capture.png"));
    capture_png_staged(
        WindowCapture {
            boot: Boot::protocol(inputs, flow, None),
            layout: brightfield_shell::startup::default_layout(),
            mode,
            scale: 1.0,
            size,
            out: &out,
            script: vec![vec![key_down(egui::Key::F)], Vec::new(), Vec::new()],
        },
        |app| app.protocol_model_mut().expand_all_folds(),
        |app| {
            let scale = app.graph_scale();
            assert_eq!(GraphDetail::for_scale(scale), detail, "{name} at {scale}");
        },
    )
    .unwrap_or_else(|e| panic!("capture {name}: {e}"));
    let drawn = image::open(&out).expect("read the capture").to_rgba8();
    crate::support::gpu_jitter::image_snapshot(&drawn, name);
}

#[test]
fn a_fitted_graph_names_its_nodes_in_light() {
    fitted(
        Flow::Horizontal,
        Mode::Light,
        (1440.0, 900.0),
        GraphDetail::Names,
        "graph_fit_names_light",
    );
}

#[test]
fn a_fitted_graph_names_its_nodes_in_dark() {
    fitted(
        Flow::Vertical,
        Mode::Dark,
        (1440.0, 900.0),
        GraphDetail::Names,
        "graph_fit_names_dark",
    );
}

#[test]
fn a_fitted_graph_too_small_for_names_shows_its_stages() {
    fitted(
        Flow::Horizontal,
        Mode::Light,
        (900.0, 700.0),
        GraphDetail::Stages,
        "graph_fit_stages_light",
    );
}
