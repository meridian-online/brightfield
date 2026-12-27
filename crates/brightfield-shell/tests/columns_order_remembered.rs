//! **Each document keeps the order its Columns tab lists its columns in.**
//!
//! The order is the window's, remembered per document in the layout file's
//! recents: a document reopened takes its own order back, a launch straight
//! onto a saved path takes it too, and a fresh file opens in source order
//! whatever the document before it was sorted by.

use crate::support::harness::housing;
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp};

struct CleanDir(std::path::PathBuf);

impl Drop for CleanDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A scratch folder under the system's temporary directory, removed on drop.
fn scratch(name: &str) -> CleanDir {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    CleanDir(std::env::temp_dir().join(format!("{name}-{}-{nanos}", std::process::id())))
}

/// Point the window's configuration and Protocols folders at a scratch home
/// once per process, so a save writes nowhere a reader keeps work.
fn hermetic_home() {
    static HOME: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    HOME.get_or_init(|| {
        let base =
            std::env::temp_dir().join(format!("bf-columns-order-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for sub in ["config", "protocols"] {
            std::fs::create_dir_all(base.join(sub)).expect("scratch home");
        }
        std::env::set_var(
            brightfield_shell::startup::CONFIG_DIR_VAR,
            base.join("config"),
        );
        std::env::set_var(
            brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
            base.join("protocols"),
        );
        base
    });
}

#[test]
fn each_document_keeps_its_own_column_order() {
    use brightfield_protocol::layout::Flow;
    use brightfield_shell::one_step::OneStepProtocol;
    use brightfield_shell::startup::{default_layout, opening_boot};
    use brightfield_workbench::persist::{self, GridSort, LoadOutcome, SortField, LAYOUT_FILE};

    hermetic_home();
    let root = scratch("bf-columns-order");
    let dir_a = root.0.join("doc-a");
    let dir_b = root.0.join("doc-b");
    let cfg_dir = root.0.join("config");
    for dir in [&dir_a, &dir_b, &cfg_dir] {
        std::fs::create_dir_all(dir).expect("scratch dir");
    }
    let csv_a = dir_a.join("housing_a.csv");
    let csv_b = dir_b.join("housing_b.csv");
    std::fs::copy(housing(), &csv_a).expect("copy csv_a");
    std::fs::copy(housing(), &csv_b).expect("copy csv_b");

    let sort_a = GridSort {
        field: SortField::Distinct,
        descending: true,
    };
    let sort_b = GridSort {
        field: SortField::Name,
        descending: false,
    };

    let mut win_a = MeridianApp::headless_with_layout(
        Boot::data_file(&csv_a.to_string_lossy()).expect("open a"),
        default_layout(),
        Mode::Light,
    );
    let ctx_a = egui::Context::default();
    win_a.set_grid_sort(sort_a);
    win_a
        .save_protocol(&ctx_a)
        .expect("has protocol")
        .expect("save a");
    let layout_path = cfg_dir.join(LAYOUT_FILE);
    win_a
        .flush_layout(&layout_path)
        .expect("flush a")
        .expect("write a");
    let (after_a, outcome) = persist::load(&layout_path, default_layout);
    assert_eq!(outcome, LoadOutcome::Restored);

    let mut win_b = MeridianApp::headless_with_layout(
        Boot::data_file(&csv_b.to_string_lossy()).expect("open b"),
        after_a,
        Mode::Light,
    );
    let ctx_b = egui::Context::default();
    win_b.set_grid_sort(sort_b);
    win_b
        .save_protocol(&ctx_b)
        .expect("has protocol")
        .expect("save b");
    win_b
        .flush_layout(&layout_path)
        .expect("flush b")
        .expect("write b");

    let (restored, outcome) = persist::load(&layout_path, default_layout);
    assert_eq!(outcome, LoadOutcome::Restored);

    let spelled_a = OneStepProtocol::manifest_path_in(&dir_a)
        .to_str()
        .expect("utf-8 a")
        .to_string();
    let spelled_b = OneStepProtocol::manifest_path_in(&dir_b)
        .to_str()
        .expect("utf-8 b")
        .to_string();

    let mut reopened =
        MeridianApp::headless_with_layout(Boot::empty(), restored.clone(), Mode::Light);
    let rctx = egui::Context::default();
    assert_eq!(reopened.grid_sort(), GridSort::default());

    reopened.open_protocol_path(&rctx, &spelled_a);
    assert_eq!(reopened.grid_sort(), sort_a);
    reopened.open_protocol_path(&rctx, &spelled_b);
    assert_eq!(reopened.grid_sort(), sort_b);

    // An order changed on a remembered document without a second Save is
    // kept across switching away and back.
    let updated_sort_b = GridSort {
        field: SortField::Valid,
        descending: true,
    };
    reopened.set_grid_sort(updated_sort_b);
    reopened.open_protocol_path(&rctx, &spelled_a);
    assert_eq!(reopened.grid_sort(), sort_a);
    reopened.open_protocol_path(&rctx, &spelled_b);
    assert_eq!(reopened.grid_sort(), updated_sort_b);

    // A launch straight onto A's saved path takes A's order too (after the
    // first frame drains the command-line manifest through the trust check).
    let boot_a = opening_boot(Some(&spelled_a), None, Flow::Vertical, None).expect("boot a");
    let mut direct_a = MeridianApp::headless_with_layout(boot_a, restored, Mode::Light);
    let dctx = egui::Context::default();
    let _ = dctx.run_ui(egui::RawInput::default(), |ui| direct_a.draw(ui));
    assert!(
        direct_a.restricted().is_none(),
        "a saved Protocol Brightfield made opens unrestricted"
    );
    assert_eq!(direct_a.grid_sort(), sort_a);
}

#[test]
fn opening_a_fresh_file_lists_its_columns_in_source_order() {
    use brightfield_shell::one_step::OneStepProtocol;
    use brightfield_shell::startup::default_layout;
    use brightfield_workbench::persist::{GridSort, SortField};

    hermetic_home();
    let root = scratch("bf-columns-fresh");
    let dir_a = root.0.join("doc-a");
    let dir_fresh = root.0.join("fresh");
    std::fs::create_dir_all(&dir_a).expect("dir_a");
    std::fs::create_dir_all(&dir_fresh).expect("dir_fresh");
    let csv_a = dir_a.join("housing_a.csv");
    let csv_fresh = dir_fresh.join("fresh.csv");
    std::fs::copy(housing(), &csv_a).expect("copy csv_a");
    std::fs::copy(housing(), &csv_fresh).expect("copy csv_fresh");

    let sort_a = GridSort {
        field: SortField::Distinct,
        descending: true,
    };
    let mut win = MeridianApp::headless_with_layout(
        Boot::data_file(&csv_a.to_string_lossy()).expect("open a"),
        default_layout(),
        Mode::Light,
    );
    let ctx = egui::Context::default();
    win.set_grid_sort(sort_a);
    win.save_protocol(&ctx)
        .expect("has protocol")
        .expect("save a");

    // A fresh data file opened into the same window does not take A's order.
    win.open_data_file(&ctx, &csv_fresh.to_string_lossy());
    assert_eq!(
        win.grid_sort(),
        GridSort::default(),
        "a fresh file took the previous document's order"
    );

    // Saving the fresh file records source order and leaves A's untouched.
    win.save_protocol(&ctx)
        .expect("has protocol")
        .expect("save fresh");
    let manifest_a = OneStepProtocol::manifest_path_in(&dir_a);
    win.open_protocol_path(&ctx, &manifest_a.to_string_lossy());
    assert_eq!(win.grid_sort(), sort_a);
    let manifest_fresh = OneStepProtocol::manifest_path_in(&dir_fresh);
    win.open_protocol_path(&ctx, &manifest_fresh.to_string_lossy());
    assert_eq!(win.grid_sort(), GridSort::default());
}
