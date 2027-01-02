//! Gate: a mark option key nothing reads is SAID, not swallowed.
//!
//! Brightfield parses the whole Mosaic mark option bag, holds it in the AST,
//! and serialises it back out faithfully. It then renders from a small,
//! nameable subset of it. Every other key is dropped in silence — a spec that
//! asks for `curve: monotone-x` and gets straight segments has been lied to,
//! and until this gate went in only the reader could tell.
//!
//! The two proofs below are vendored, byte-for-byte unmodified upstream
//! Mosaic specs, so what they assert is portability truth rather than a
//! fixture written to match the implementation.

use std::collections::BTreeSet;

use brightfield_spec::{parse_spec, Format, ParseWarning};

/// The `mark:key` pairs a spec's parse reports as unconsumed.
fn unconsumed(source: &str) -> BTreeSet<String> {
    let out = parse_spec(source, Format::Yaml).expect("spec parses");
    out.warnings
        .iter()
        .filter_map(|w| match w {
            ParseWarning::UnconsumedMarkOption { mark, key } => Some(format!("{mark}:{key}")),
            _ => None,
        })
        .collect()
}

/// `sorted-bars.yaml` asks a bar chart to sort by descending value and keep
/// the top ten. Brightfield now does both, so neither half may be named here.
///
/// This test used to assert the opposite — `barX:sort` and `barX:sort.limit`
/// were the two lines it demanded — and inverting it is the point the file's
/// header makes: the capability and the diagnostic move together, or the
/// product lies in one direction or the other. A `sort:` shape brightfield
/// does NOT compute is still reported, by `ParseWarning::UnconsumedSort`;
/// `tests/sort_lift.rs` holds that half.
#[test]
fn sorted_bars_sort_and_limit_are_no_longer_named() {
    let found = unconsumed(include_str!("../vendor/mosaic-specs/yaml/sorted-bars.yaml"));
    assert!(
        !found.contains("barX:sort"),
        "`sort` has a reader and must not be reported as an option nothing \
         reads: {found:?}"
    );
    assert!(
        !found.contains("barX:sort.limit"),
        "the `limit` nested inside it is read by the same lowerer: {found:?}"
    );
}

/// `seattle-temp.yaml` asks for monotone-interpolated areas at a quarter
/// opacity over a dashed rule, and Brightfield draws all three, so none is
/// named.
#[test]
fn seattle_temp_curve_opacity_and_dashes_are_no_longer_named() {
    let found = unconsumed(include_str!(
        "../vendor/mosaic-specs/yaml/seattle-temp.yaml"
    ));
    for read in ["areaY:curve", "areaY:fillOpacity", "ruleY:strokeDasharray"] {
        assert!(!found.contains(read), "{read} is drawn: {found:?}");
    }
}

/// The diagnostic names the MARK as well as the key — a dashboard with six
/// marks on it is unreadable otherwise.
#[test]
fn the_diagnostic_names_the_mark_it_came_from() {
    let out = parse_spec(
        "plot:\n  - { mark: dot, data: { from: t }, x: a, y: b }\n  \
         - { mark: ruleY, data: [0], bend: 4 }\n",
        Format::Yaml,
    )
    .expect("spec parses");
    let rendered: Vec<String> = out
        .warnings
        .iter()
        .filter(|w| matches!(w, ParseWarning::UnconsumedMarkOption { .. }))
        .map(std::string::ToString::to_string)
        .collect();
    assert!(
        rendered
            .iter()
            .any(|line| line.contains("ruleY") && line.contains("bend")),
        "a rule has no `bend`, and the line must say which mark asked for \
         it: {rendered:?}"
    );
}

/// Consumed keys stay quiet. A gate that fires on `x`/`y`/`fill` would be
/// noise on literally every spec and would be switched off within a week.
#[test]
fn rendered_channels_raise_nothing() {
    let found = unconsumed(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: a\n    y: b\n    fill: c\n    \
         stroke: d\n    size: e\n",
    );
    assert!(
        found.is_empty(),
        "the rendered encoding channels must not warn: {found:?}"
    );
}

/// `vector` draws two named shapes, and any other is named as not used.
#[test]
fn a_shape_a_vector_does_not_draw_is_reported() {
    for (shape, reported) in [
        ("arrow", false),
        ("spike", false),
        ("$which", false),
        ("trowel", true),
        ("{ draw: up }", true),
    ] {
        for mark in ["vector", "vectorX", "vectorY", "spike"] {
            let out = parse_spec(
                &format!(
                    "params:\n  which: arrow\nplot:\n  - mark: {mark}\n    data: {{ from: t }}\n    x: a\n    shape: {shape}\n"
                ),
                Format::Yaml,
            )
            .expect("spec parses");
            let named = out.warnings.iter().any(
                |w| matches!(w, ParseWarning::UnconsumedMarkOption { key, .. } if key == "shape"),
            );
            assert_eq!(named, reported, "{mark} with {shape}");
        }
    }
}

/// A mark that does not render at all already says so once. Itemising the
/// options of something that draws nothing is noise, not honesty.
#[test]
fn an_unimplemented_mark_does_not_itemise_its_options() {
    let out = parse_spec(
        "plot:\n  - mark: rule\n    data: { from: t }\n    r: 3\n    curve: monotone-x\n",
        Format::Yaml,
    )
    .expect("spec parses");
    assert!(
        out.warnings
            .iter()
            .any(|w| matches!(w, ParseWarning::Unimplemented { .. })),
        "an unimplemented mark still says so"
    );
    assert!(
        !out.warnings
            .iter()
            .any(|w| matches!(w, ParseWarning::UnconsumedMarkOption { .. })),
        "…and does not then list the options of a mark that draws nothing"
    );
}

/// **Absence from the consumed list is the whole cause of the diagnostic**,
/// which is why omitting a key that IS read produces a *false* one.
///
/// One mark, two options, both real knobs on a density mark. `bins` is
/// named in `CONSUMED_MARK_OPTION_KEYS` and stays silent; `lineHeight` is not named
/// and warns. Nothing else about them differs — so a reader who reaches for
/// "when in doubt, leave it off and let it warn" is choosing to tell an author
/// their working instruction has no effect. Verify instead: `rg` the key
/// across the lowerers and the renderer, and name the reader in the list's doc
/// comment.
#[test]
fn list_membership_is_the_only_thing_separating_a_warn_from_a_silence() {
    let found = unconsumed(
        "plot:\n  - mark: densityY\n    data: { from: t }\n    x: a\n    bins: 20\n    \
         lineHeight: 2\n",
    );
    assert!(
        !found.contains("densityY:bins"),
        "`bins` is a listed reader and must stay silent: {found:?}"
    );
    assert!(
        found.contains("densityY:lineHeight"),
        "`lineHeight` has no reader and must warn — the diagnostic follows list \
         membership and nothing else: {found:?}"
    );
}

/// A summary on a density's `r` is not drawn, and is not named twice over. A
/// count is named as a map is, by the option and by the part inside it.
#[test]
fn a_summary_that_sizes_a_density_is_not_named_twice_over() {
    for (size, count) in [
        ("{ avg: a }", 1),
        ("{ count: }", 2),
        ("{ sql: avg(a) }", 1),
        ("{ sql: a + 1 }", 0),
        ("{ param: by }", 0),
    ] {
        let source = format!(
            "params: {{ by: density }}\nplot:\n  - mark: density\n    data: {{ from: t }}\n    x: a\n    y: b\n    type: dot\n    r: {size}\n"
        );
        let parsed = parse_spec(&source, Format::Yaml).expect("parses");
        assert_eq!(
            parsed.warnings.len(),
            count,
            "{size}: {:?}",
            parsed.warnings
        );
    }
}

/// A curve is split by a column its query is told of by name, so a param on its
/// `z` splits nothing and is reported.
#[test]
fn a_param_on_a_curves_z_is_named() {
    let of = |mark: &str, z: &str| {
        unconsumed(&format!(
            "params: {{ p: c }}\nplot:\n  - mark: {mark}\n    data: {{ from: t }}\n    x: a\n    \
             y: b\n    z: {z}\n"
        ))
    };
    assert!(of("densityY", "$p").contains("densityY:z"));
    assert!(!of("densityY", "c").contains("densityY:z"));
    assert!(!of("lineY", "$p").contains("lineY:z"));
}

/// Every shipped example must stay clean. These are the specs the product
/// hands a first-time user, and one of them silently ignoring an instruction
/// is the same defect this gate exists to catch — caught at home instead.
#[test]
fn no_shipped_example_silently_ignores_an_option() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut offenders: Vec<String> = Vec::new();
    let mut seen = 0usize;
    for entry in std::fs::read_dir(&dir).expect("examples dir").flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("yaml") {
            continue;
        }
        seen += 1;
        let source = std::fs::read_to_string(&path).expect("read example");
        let Ok(out) = parse_spec(&source, Format::Yaml) else {
            continue;
        };
        for w in &out.warnings {
            if let ParseWarning::UnconsumedMarkOption { mark, key } = w {
                offenders.push(format!(
                    "{}: {mark}:{key}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
        }
    }
    assert!(seen >= 20, "expected the shipped example set; saw {seen}");
    assert!(
        offenders.is_empty(),
        "shipped examples must not ask for anything brightfield ignores: {offenders:?}"
    );
}

/// `dot` draws constant, column, `$param` and computed radii, so those stay
/// silent, while a map that names no transform is still reported.
#[test]
fn dot_r_reads_transforms_and_still_warns_on_a_map_that_names_none() {
    let globe = unconsumed(include_str!(
        "../vendor/mosaic-specs/yaml/earthquakes-globe.yaml"
    ));
    assert!(
        !globe.iter().any(|key| key.starts_with("dot:r")),
        "earthquakes-globe's dot r: {{sql:}} is computed: {globe:?}"
    );
    let unread = unconsumed(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: a\n    y: b\n    r: { radius: 4 }\n",
    );
    assert!(unread.contains("dot:r"), "{unread:?}");
    let plain = unconsumed(
        "params:\n  rad: 5\nplot:\n  - mark: dot\n    data: { from: t }\n    x: a\n    y: b\n    r: 4\n\
         \x20 - mark: dot\n    data: { from: t }\n    x: a\n    y: b\n    r: pop\n\
         \x20 - mark: dot\n    data: { from: t }\n    x: a\n    y: b\n    r: { param: rad }\n",
    );
    assert!(
        plain.is_empty(),
        "constant, column, and param r on dot must stay silent: {plain:?}"
    );
    // Unreadable shapes for dx, dy, inset, fontSize, and opacity still warn.
    let bad = unconsumed(
        "plot:\n\
         \x20 - mark: text\n    data: { from: t }\n    x: a\n    y: b\n    text: c\n    \
         dx: '5'\n    fontSize: large\n    opacity: '50%'\n\
         \x20 - mark: barY\n    data: { from: t }\n    x: a\n    y: b\n    inset: '2'\n",
    );
    for expected in ["text:dx", "text:fontSize", "text:opacity", "barY:inset"] {
        assert!(
            bad.contains(expected),
            "unreadable option shape must still warn on {expected}: {bad:?}"
        );
    }
}

/// `dot` reads `channels:` mappings of `(label -> column)` for hover tooltips,
/// while unreadable shapes (sequences, empty maps, or non-string values) still
/// warn as unconsumed.
#[test]
fn dot_channels_mapping_stays_silent_while_unreadable_shapes_warn() {
    let valid = unconsumed(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: lon\n    y: lat\n    \
         channels: { name: name, city: city, country: country }\n",
    );
    assert!(
        valid.is_empty(),
        "plain string-to-string channels mapping on dot must stay silent: {valid:?}"
    );

    let seq = unconsumed(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: lon\n    y: lat\n    \
         channels: [name]\n",
    );
    assert!(
        seq.contains("dot:channels"),
        "sequence-shaped channels on dot must warn: {seq:?}"
    );

    let non_string = unconsumed(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: lon\n    y: lat\n    \
         channels: { name: 42 }\n",
    );
    assert!(
        non_string.contains("dot:channels"),
        "non-string channel value on dot must warn: {non_string:?}"
    );
}

/// An aggregate on `opacity` is read by a mark that groups its rows. Any other
/// draws at full opacity, and says the setting was not used.
#[test]
fn an_aggregate_on_opacity_is_named_where_no_mark_reads_it() {
    let said = |mark: &str, opacity: &str| {
        let yaml = format!(
            "data:\n  t: [{{ x: 1, y: 2, v: 3 }}]\nplot:\n  - {{ mark: {mark}, data: {{ from: t }}, x: x, y: y, opacity: {opacity} }}\n"
        );
        parse_spec(&yaml, Format::Yaml)
            .expect("parses")
            .warnings
            .iter()
            .filter(|w| w.to_string().contains("opacity"))
            .count()
    };
    for mark in ["hexbin", "raster"] {
        assert_eq!(said(mark, "{ avg: v }"), 1, "{mark}");
        assert_eq!(said(mark, "{ sql: v / 10 }"), 1, "{mark}");
    }
    assert_eq!(said("dot", "{ avg: v }"), 0);
    assert_eq!(said("dot", "{ sql: v / 10 }"), 0);
}

/// An aggregate on an option of a mark that groups no rows is named once, and a
/// value calculated for each row is read and not named.
#[test]
fn an_aggregate_on_a_mark_that_groups_no_rows_is_named() {
    let said = |mark: &str, option: &str| {
        let yaml = format!(
            "data:\n  t: [{{ x: 1, y: 2, v: 3, c: a }}]\nplot:\n  - {{ mark: {mark}, data: {{ from: t }}, y: y, {option} }}\n"
        );
        parse_spec(&yaml, Format::Yaml)
            .expect("parses")
            .warnings
            .len()
    };
    for (mark, option) in [
        ("rasterTile", "x: x, weight: { sum: v }"),
        ("denseLine", "x: x, z: { max: c }"),
        ("denseLine", "x: x, z: { sql: max(c) }"),
        ("denseLine", "x: { max: x }"),
        ("denseLine", "x: { sql: max(x) }"),
    ] {
        assert_eq!(said(mark, option), 1, "{mark} {option}");
    }
    for (mark, option) in [
        ("rasterTile", "x: x, weight: { sql: v * 9 }"),
        ("denseLine", "x: x, z: { sql: upper(c) }"),
        ("denseLine", "x: { sql: x * 2 }"),
    ] {
        assert_eq!(said(mark, option), 0, "{mark} {option}");
    }
}

/// An option other marks read is named on the ones that pass over it, and what
/// a raster draws without being asked is not.
#[test]
fn an_option_a_mark_passes_over_is_named_on_that_mark() {
    let on = |mark: &str, options: &str| {
        unconsumed(&format!(
            "plot:\n  - {{ mark: {mark}, data: {{ from: t }}, x: a, y: b, {options} }}\n"
        ))
    };
    assert_eq!(on("areaY", "y1: c, y2: d"), BTreeSet::new());
    assert!(on("densityX", "fill: red").contains("densityX:x"));
    assert!(on("density", "type: text").contains("density:type"));
    assert!(on("densityY", "type: textY").contains("densityY:type"));
    assert!(on("hexbin", "type: text").contains("hexbin:type"));
    assert!(on("hexbin", "fill: a").contains("hexbin:fill"));
    assert!(on("contour", "strokeWidth: n").contains("contour:strokeWidth"));
    assert!(on("contour", "opacity: n").contains("contour:opacity"));
    assert!(on("regressionY", "opacity: n").contains("regressionY:opacity"));
    for (mark, options) in [
        ("raster", "fill: density"),
        ("raster", "fill: red, bandwidth: 4, pixelSize: 3, pad: 0"),
        ("raster", "fill: c, interpolate: nearest"),
        (
            "heatmap",
            "fill: { sum: c }, bandwidth: 15, width: 30, height: 20",
        ),
        ("heatmap", "fill: red"),
        ("contour", "fill: density, fillOpacity: 0.5, bandwidth: 15"),
        ("density", "type: hexagon, pad: 1"),
        ("hexbin", "fill: red, type: circle"),
        ("hexbin", "fill: { count: }"),
        ("rect", "x1: c, y1: d"),
        ("contour", "thresholds: 5"),
        ("contour", "strokeWidth: 2"),
        ("dot", "strokeWidth: n"),
        ("contour", "opacity: '0.5'"),
        ("dot", "opacity: n"),
    ] {
        assert_eq!(on(mark, options), BTreeSet::new(), "{mark} {options}");
    }
}

/// What an axis or grid mark does with an option is said on that mark: one that
/// draws is not named, one that draws nothing in Mosaic either has a note of its
/// own, and a shape nothing reads is named.
#[test]
fn an_axis_marks_options_are_read_or_said() {
    let spec = |mark: &str, options: &str| {
        format!("plot:\n  - {{ mark: {mark}, data: {{ from: t }}, {options} }}\n")
    };
    let silent = |mark: &str, options: &str| {
        let out = parse_spec(&spec(mark, options), Format::Yaml).expect("spec parses");
        let notes = out.warnings.iter().filter_map(|w| match w {
            ParseWarning::SettingLeftOut { setting, .. } => Some(setting.clone()),
            _ => None,
        });
        notes.collect::<Vec<_>>()
    };
    for (mark, options, left_out) in [
        ("axisX", "marker: dot", Some("marker")),
        ("axisFy", "markerEnd: dot", Some("markerEnd")),
        ("gridX", "marker: dot", None),
        ("gridFx", "markerStart: dot", None),
        ("gridFy", "select: last", Some("select")),
        ("gridFy", "sort: n", Some("sort")),
        ("gridFy", "reverse: true", Some("reverse")),
        ("axisFy", "select: last, sort: n, reverse: true, z: g", None),
        ("axisX", "interval: 5", None),
        ("axisX", "text: label", None),
        ("axisX", "text: [a, b]", None),
        ("axisX", "text: null", None),
        ("axisX", "filter: { sql: n > 1 }, facetAnchor: top", None),
    ] {
        let expected: Vec<String> = left_out.map(str::to_string).into_iter().collect();
        assert_eq!(silent(mark, options), expected, "{mark} {options}");
        assert_eq!(
            unconsumed(&spec(mark, options)),
            BTreeSet::new(),
            "{mark} {options}"
        );
    }
    assert!(unconsumed(&spec("axisX", "text: 5")).contains("axisX:text"));
    assert!(unconsumed(&spec("gridX", "text: label")).contains("gridX:text"));
}

/// A `frame` is put in a panel by a value, and a word that is no anchor is named.
#[test]
fn a_panel_is_named_by_a_value_or_an_anchor() {
    let on = |options: &str| unconsumed(&format!("plot:\n  - {{ mark: frame, {options} }}\n"));
    for options in ["fx: a, fy: 3", "facetAnchor: top-left", "facetAnchor: null"] {
        assert_eq!(on(options), BTreeSet::new(), "{options}");
    }
    assert!(on("fx: [a]").contains("frame:fx"));
    assert!(on("facetAnchor: middle").contains("frame:facetAnchor"));
}

/// A density, and the marks drawn on the same grid, name an option whose value
/// they do not take, written out or held by a `$param`, and take the values
/// beside it.
#[test]
fn a_density_names_an_option_whose_value_it_does_not_take() {
    let cases: &[(&str, &str, &[&str], &[&str])] = &[
        (
            "heatmap",
            "interpolate",
            &["cubic", "3"],
            &["none", "linear", "nearest", "Barycentric", "random-walk"],
        ),
        ("contour", "interpolate", &["cubic"], &["linear"]),
        (
            "rasterTile",
            "interpolate",
            &["nearest"],
            &["none", "linear"],
        ),
        (
            "densityY",
            "normalize",
            &["z", "2"],
            &["true", "false", "none", "sum", "max"],
        ),
        ("densityX", "normalize", &["z"], &["sum"]),
        ("denseLine", "normalize", &["max"], &["true", "false", "0"]),
        ("denseLine", "pixelSize", &["abc", "[3]"], &["0", "-2"]),
        ("rasterTile", "width", &["abc", ".inf"], &["0", "true"]),
        ("rasterTile", "pad", &["abc", "true"], &["-2", "0"]),
        ("densityY", "stack", &["'yes'", "1"], &["true", "false"]),
        (
            "raster",
            "pixelSize",
            &["abc", "0", "-2", "'3'", ".inf"],
            &["0.5", "3"],
        ),
        ("heatmap", "width", &["'30'", "0", ".nan"], &["30"]),
        ("density", "height", &["'30'"], &["30"]),
        (
            "heatmap",
            "bandwidth",
            &[".inf", "-4", "wide"],
            &["0", "12.5"],
        ),
        ("densityY", "bandwidth", &[".inf", "-4"], &["0", "12.5"]),
        ("denseLine", "bandwidth", &["-4"], &["3"]),
        ("raster", "pad", &["-1", "'1'"], &["0", "1"]),
        ("densityY", "bins", &["many", "0"], &["200"]),
        ("heatmap", "bins", &["many", "0"], &["20"]),
        ("raster", "thresholds", &["many", "0"], &["20"]),
        ("contour", "bins", &["many"], &["20"]),
        ("contour", "thresholds", &["many", "-3"], &["6"]),
        (
            "rasterTile",
            "origin",
            &["4", "[a, b]", "[]"],
            &["[0, 1.5]", "[1]", "[1, 2, 3]", "[5, '3']"],
        ),
        (
            "densityY",
            "type",
            &["text", "areaX"],
            &["areaY", "lineY", "dot", "circle", "hexagon"],
        ),
        (
            "densityX",
            "type",
            &["text", "areaY"],
            &["areaX", "lineX", "dot", "circle", "hexagon"],
        ),
        ("density", "type", &["text"], &["cell"]),
        ("hexbin", "type", &["cell"], &["circle"]),
    ];
    let named = |mark: &str, key: &str, value: &str, held: bool| {
        let (params, written) = if held {
            (format!("params:\n  p: {value}\n"), "$p")
        } else {
            (String::new(), value)
        };
        let source = format!(
            "{params}plot:\n- {{ mark: {mark}, data: {{ from: t }}, x: a, y: b, {key}: {written} }}\n"
        );
        unconsumed(&source).contains(&format!("{mark}:{key}"))
    };
    for &(mark, key, refused, taken) in cases {
        for held in [false, true] {
            for value in refused {
                assert!(
                    named(mark, key, value, held),
                    "{mark} {key}: {value}, held {held}"
                );
            }
            // The number of cells is read as the file writes it.
            let counted = key == "bins" || (mark, key) == ("raster", "thresholds");
            for value in taken.iter().filter(|_| !(held && counted)) {
                assert!(
                    !named(mark, key, value, held),
                    "{mark} {key}: {value}, held {held}"
                );
            }
        }
    }
    for mark in ["densityY", "raster", "contour"] {
        assert!(named(mark, "bins", "200", true), "{mark}");
    }
    // DuckDB reads no list that holds a number and a word that spells none.
    for held in ["[5, x]", "[.inf]", "[3, .inf]"] {
        assert!(named("rasterTile", "origin", held, true), "{held}");
    }
    // A word is no number in the file, and is one where a param holds it.
    for (mark, key, value) in [
        ("rasterTile", "origin", "['3', '4']"),
        ("rasterTile", "height", "'3'"),
        ("denseLine", "pad", "'3'"),
        ("denseLine", "normalize", "'false'"),
        ("denseLine", "normalize", "'0.0'"),
    ] {
        assert!(named(mark, key, value, false), "{mark} {key}");
        assert!(!named(mark, key, value, true), "{mark} {key}");
    }
}
