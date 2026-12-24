//! `docs/mosaic-support.md` says what the schema, the vocabulary and the
//! recorded differences say now.

use std::path::Path;

use brightfield_conformance::{mosaic_support, observed_entries};

#[test]
fn the_support_page_is_current() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read =
        |p: &str| std::fs::read_to_string(root.join(p)).unwrap_or_else(|e| panic!("{p}: {e}"));
    let mut names: Vec<String> = observed_entries().into_iter().map(|e| e.name).collect();
    names.sort();
    assert_eq!(names.len(), 57, "every published example is on the page");
    let page = mosaic_support::render(
        &read("crates/brightfield-spec/vendor/mosaic-schema/v0.36.0.json"),
        &names,
        &root.join("crates/brightfield-conformance/vendor/mosaic-differences"),
        &root.join("crates/brightfield-conformance/vendor/mosaic-output"),
    )
    .expect("the page renders");
    assert_eq!(
        page,
        read("docs/mosaic-support.md"),
        "run `cargo run --bin generate-mosaic-support` and commit the page"
    );
}
