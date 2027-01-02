//! Gate: a transform on a channel we cannot compute is SAID, not swallowed.
//!
//! An unknown mark errors, an unconsumed mark *option* is named, an
//! unsubscribed param is named — but until this gate went in, a spec whose
//! positional channels asked to be computed parsed clean, exited zero and drew
//! an empty frame. It was silent for a findable reason: `x` and `y` are on
//! `CONSUMED_MARK_OPTION_KEYS`, correctly — the renderer reads them — so the
//! key-level check passed and nothing looked at the value SHAPE.
//!
//! Brightfield now computes Mosaic's transforms on every channel, so what is
//! left to say is narrow: a mark that makes its own groups (a density, a
//! raster, a regression) and is given a value of a group of rows on a channel
//! it reads row by row. A gate that kept warning about a chart that now renders
//! would be the same defect from the other side.
//!
//! The corpus read below is the vendored, unmodified upstream Mosaic set.

use std::collections::BTreeSet;

use brightfield_spec::{parse_spec, Format, ParseWarning};

/// The `channel:transform` pairs a spec's parse reports as uncomputable.
fn transforms(source: &str) -> BTreeSet<String> {
    let out = parse_spec(source, Format::Yaml).expect("spec parses");
    out.warnings
        .iter()
        .filter_map(|w| match w {
            ParseWarning::UnconsumedChannelTransform { channel, transform } => {
                Some(format!("{channel}:{transform}"))
            }
            _ => None,
        })
        .collect()
}

/// The rendered lines, so a test can assert on what a person reads rather
/// than on which variant was constructed.
fn lines(source: &str) -> Vec<String> {
    let out = parse_spec(source, Format::Yaml).expect("spec parses");
    out.warnings
        .iter()
        .filter(|w| matches!(w, ParseWarning::UnconsumedChannelTransform { .. }))
        .map(std::string::ToString::to_string)
        .collect()
}

/// `flights-200k.yaml` is the canonical cross-filter histogram: three `rectY`
/// plots, each binning a column on `x` and counting on `y`. Brightfield now
/// COMPUTES that idiom, so the diagnostic must be gone from it entirely.
///
/// This test used to assert the opposite, and inverting it is the point: the
/// capability and the diagnostic move together or the product lies in one
/// direction or the other. A warning on a chart that draws is how a diagnostic
/// channel earns the habit of being ignored.
#[test]
fn flights_200k_computes_and_no_longer_speaks() {
    let found = transforms(include_str!(
        "../vendor/mosaic-specs/yaml/flights-200k.yaml"
    ));
    assert!(
        found.is_empty(),
        "every channel transform in flights-200k is a positional bin or count, \
         and both are computed — nothing here may still warn: {found:?}"
    );
}

/// The diagnostic names the CHANNEL and the TRANSFORM, and says what it cost.
///
/// Asserted on the rendered message, not on the variant: a `matches!` on the
/// enum would keep passing against a variant whose `Display` had been gutted.
#[test]
fn the_message_names_the_channel_the_transform_and_the_cost() {
    let rendered = lines(REGRESSION_OVER_AN_AVERAGE);
    let [line] = rendered.as_slice() else {
        panic!("one channel cannot be drawn, so one line: {rendered:?}");
    };
    for words in [
        "`avg`",
        "on `y`",
        "is not supported yet",
        "this layer drew nothing",
    ] {
        assert!(line.contains(words), "the line must say {words}: {line}");
    }
}

/// A fit is made of the rows themselves, so an average of a group of them is
/// not a value it can take.
const REGRESSION_OVER_AN_AVERAGE: &str = "
data:
  t: { file: data/t.parquet }
plot:
- mark: regressionY
  data: { from: t }
  x: day
  y: { avg: cases }
";

/// A `{param: …}` channel is bound and a `{sql: …}` one is computed, so neither
/// is reported.
#[test]
fn computed_and_bound_channels_stay_quiet() {
    let sql = transforms(
        r"
data:
  quakes: { file: data/earthquakes.parquet }
params:
  size: 4
plot:
- mark: dot
  data: { from: quakes }
  x: longitude
  y: latitude
  r: { sql: 'POW(10, magnitude)' }
  stroke: { param: size }
",
    );
    assert!(
        sql.is_empty(),
        "a `sql:` expression channel and a `param:` channel are both read — \
         neither is an uncomputed transform: {sql:?}"
    );
}

/// An aggregate on an aggregate-capable channel is consumed, and an
/// unrecognised one there already earns `UnknownAggregate`. Neither may also
/// earn this warning: two lines about one key reads as two problems.
#[test]
fn aggregate_capable_channels_are_not_reported_twice() {
    let out = parse_spec(
        r"
data:
  quakes: { file: data/earthquakes.parquet }
plot:
- mark: hexbin
  data: { from: quakes }
  x: longitude
  y: latitude
  fill: { count: }
",
        Format::Yaml,
    )
    .expect("spec parses");
    let doubled: Vec<&ParseWarning> = out
        .warnings
        .iter()
        .filter(|w| {
            matches!(
                w,
                ParseWarning::UnconsumedChannelTransform { channel, .. } if channel == "fill"
            )
        })
        .collect();
    assert!(
        doubled.is_empty(),
        "`fill: {{count:}}` is a consumed aggregate and must not be reported \
         as an uncomputed transform: {doubled:?}"
    );
}

/// The corpus regression. Every vendored spec that brightfield renders
/// end to end must stay quiet on this channel — a check whose predicate is
/// too wide would light up specs that work, and the whole corpus is the only
/// place that shows.
///
/// Pinned by NAME rather than by count: a bare count passes just as happily
/// when the set changes underneath it, which is the failure this file exists
/// to stop.
#[test]
fn only_the_specs_that_bin_or_count_positionally_are_reported() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/mosaic-specs/yaml");
    let mut speaking: BTreeSet<String> = BTreeSet::new();
    for entry in std::fs::read_dir(&dir).expect("vendored corpus is present") {
        let path = entry.expect("readable entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("readable spec");
        // A spec that does not parse is a different test's problem.
        let Ok(out) = parse_spec(&source, Format::Yaml) else {
            continue;
        };
        if out
            .warnings
            .iter()
            .any(|w| matches!(w, ParseWarning::UnconsumedChannelTransform { .. }))
        {
            speaking.insert(
                path.file_name()
                    .expect("named file")
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
    let expected: BTreeSet<String> = EXPECTED_SPEAKING.iter().map(|s| (*s).to_string()).collect();
    assert_eq!(
        speaking, expected,
        "the set of vendored specs reporting an uncomputed channel transform \
         changed. A spec that APPEARED is either a real new finding or this \
         check reaching too far; a spec that VANISHED means the diagnostic \
         stopped firing where it used to."
    );
}

/// The vendored specs that put a value of a group of rows on a channel its mark
/// reads row by row. None does: every transform the corpus writes is computed.
const EXPECTED_SPEAKING: &[&str] = &[];

/// A transform that carries its own settings, a windowed average, a date part,
/// a centroid, a column picked by a param and a `z` beside a histogram all draw
/// now, so the vendored specs that write them say nothing.
#[test]
fn transforms_with_their_own_settings_are_computed() {
    for (name, source) in [
        (
            "protein-design",
            include_str!("../vendor/mosaic-specs/yaml/protein-design.yaml"),
        ),
        (
            "moving-average",
            include_str!("../vendor/mosaic-specs/yaml/moving-average.yaml"),
        ),
        (
            "seattle-temp",
            include_str!("../vendor/mosaic-specs/yaml/seattle-temp.yaml"),
        ),
        (
            "symbols",
            include_str!("../vendor/mosaic-specs/yaml/symbols.yaml"),
        ),
        (
            "us-state-map",
            include_str!("../vendor/mosaic-specs/yaml/us-state-map.yaml"),
        ),
        (
            "weather",
            include_str!("../vendor/mosaic-specs/yaml/weather.yaml"),
        ),
    ] {
        let found = transforms(source);
        assert!(found.is_empty(), "{name}: {found:?}");
    }
}

/// A histogram computes whatever splits it: a colour constant, a column on the
/// fill, or `z`, which splits the bars and colours none of them.
#[test]
fn a_histogram_computes_whatever_splits_it() {
    for split in [
        "fill: steelblue",
        "fill: '#4682b4'",
        "fill: version",
        "z: version",
    ] {
        let found = transforms(&format!(
            "data:\n  flights: {{ file: data/flights.parquet }}\n\
             plot:\n- mark: rectY\n  data: {{ from: flights }}\n  \
             x: {{ bin: delay }}\n  y: {{ count: }}\n  {split}\n"
        ));
        assert!(found.is_empty(), "{split}: {found:?}");
    }
}

/// A mark that reads the rows themselves cannot take a value of a group of
/// them, on any channel but the one it groups for: a hexbin's, a raster's or a
/// heatmap's fill.
#[test]
fn an_aggregate_on_a_mark_that_reads_the_rows_still_speaks() {
    let over = |mark: &str| {
        transforms(&format!(
            "data:\n  t: {{ file: data/t.parquet }}\nplot:\n- data: {{ from: t }}\n  {mark}\n"
        ))
    };
    for (mark, said) in [
        ("mark: densityY\n  x: { avg: v }", "x:avg"),
        ("mark: raster\n  x: { max: v }\n  y: w", "x:max"),
        ("mark: contour\n  x: v\n  y: { sum: w }", "y:sum"),
        (
            "mark: contour\n  x: v\n  y: w\n  fill: { avg: z }",
            "fill:avg",
        ),
        ("mark: hexbin\n  x: { sum: v }\n  y: w", "x:sum"),
    ] {
        let found = over(mark);
        assert!(found.contains(said), "{mark}: {found:?}");
    }
    // The same marks take a value of each row there, and other marks take
    // either.
    for mark in [
        "mark: densityY\n  x: { sql: 'v / 2' }",
        "mark: hexbin\n  x: v\n  y: w\n  fill: { median: z }",
        "mark: raster\n  x: v\n  y: w\n  fill: { argmax: [z, v] }",
        "mark: heatmap\n  x: v\n  y: w\n  fill: { count: }",
        "mark: heatmap\n  x: v\n  y: w\n  fill: { avg: z }",
        "mark: text\n  x: { sum: gold }\n  y: nationality",
        "mark: barX\n  x: { sum: gold }\n  y: nationality\n  fill: sport",
        // A column measured against itself is a group and its own measure.
        "mark: dot\n  x: wind\n  y: { sum: wind }",
        "mark: dot\n  x: wind\n  y: { count: wind }",
    ] {
        let found = over(mark);
        assert!(found.is_empty(), "{mark}: {found:?}");
    }
}

/// The false-positive gate, and the one that matters most.
///
/// `examples/` is brightfield's OWN corpus — every spec in it is one we ship
/// and render. If this diagnostic fires on any of them it is wrong, because a
/// warning on a chart that draws correctly is how a diagnostic channel earns
/// the habit of being ignored.
///
/// The near-miss it has to survive is real: `examples/hexbin.yaml` carries
/// `fill: { count: }`, a single-key transform map on a rendered channel, and
/// it is consumed. The check must stay quiet on it for the right reason —
/// `fill` is aggregate-capable and spoken for upstream — rather than by
/// accident.
#[test]
fn brightfields_own_examples_stay_silent() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("examples");
    let mut speaking: Vec<String> = Vec::new();
    let mut checked = 0usize;
    visit(&root, &mut |path: &std::path::Path| {
        if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
            return;
        }
        let Ok(source) = std::fs::read_to_string(path) else {
            return;
        };
        let Ok(out) = parse_spec(&source, Format::Yaml) else {
            return;
        };
        checked += 1;
        for w in &out.warnings {
            if let ParseWarning::UnconsumedChannelTransform { channel, transform } = w {
                speaking.push(format!(
                    "{}: {channel}:{transform}",
                    path.file_name().expect("named file").to_string_lossy()
                ));
            }
        }
    });
    // A zero-file walk would pass this assertion while proving nothing — the
    // exact shape of a structural guard passing on broken code. Pinned at the
    // real count rather than a loose floor: `examples/` holds 41 `.yaml`, of
    // which 39 parse as Mosaic specs and 2 are protocol manifests with no plot
    // discriminator (`protocol/degrade.yaml`, `protocol/edgar_gleif/arcform.yaml`).
    // A loose floor would let examples silently stop parsing while this gate
    // still reported the corpus clean.
    assert!(
        checked >= 39,
        "expected to walk brightfield's own example corpus; only {checked} of \
         the 39 parseable specs were read, so this gate proved less than it claims"
    );
    assert!(
        speaking.is_empty(),
        "this diagnostic fired on specs brightfield renders itself, which \
         means the check reaches too far: {speaking:?}"
    );
}

/// Walk a directory tree, calling `f` on every file. Recurses so the
/// `protocol/` and `live/` subdirectories of `examples/` are covered too.
fn visit(dir: &std::path::Path, f: &mut impl FnMut(&std::path::Path)) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            visit(&path, f);
        } else {
            f(&path);
        }
    }
}
