//! Every outcome offered over each kind of chart is drawn, saved, opened again
//! and taken back, through the document the window drives.

use std::collections::BTreeSet;

use brightfield_engine::ColumnProfile;
use brightfield_protocol::chart_text::write_chart_edit;
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::Spec;
use brightfield_spec::{parse_spec, Format};

use super::{every_outcome, outcomes, Ask, Change, Facts, Outcome, Part};
use crate::app::ChartDoc;
use crate::pipeline::LiveDashboard;
use crate::shelf::{ChannelSettings, ShelfChannels};

/// The rows most of these charts read: a category of a dozen values, two
/// numbers and a date.
const ROWS: &str = "SELECT 'g' || (i % 12) AS region, i % 7 + i / 10.0 AS price, \
                    i * 3 % 50 + 1 AS quantity, DATE '2024-01-01' + CAST(i AS INTEGER) AS sold \
                    FROM range(60) r(i)";

fn chart(marks: &str) -> String {
    format!("params:\n  picked: {{ select: crossfilter }}\ndata:\n  sales: \"{ROWS}\"\nplot:\n{marks}width: 480\nheight: 300\n")
}

struct Chart {
    doc: ChartDoc,
    text: String,
    table: Vec<ColumnProfile>,
}

impl Chart {
    fn open(marks: &str) -> Self {
        let text = chart(marks);
        let mut live = LiveDashboard::load_str(&text, None).expect("the chart loads");
        let composed = live.present().expect("the chart draws");
        let mut doc = ChartDoc::headless(composed);
        doc.attach_live(live);
        let table = doc
            .layer_table_profiles("sales")
            .expect("the table is profiled")
            .to_vec();
        Self { doc, text, table }
    }

    fn spec(&self) -> Spec {
        self.doc.live_spec().expect("the chart is live").clone()
    }

    fn current_table(&self) -> Vec<ColumnProfile> {
        self.doc
            .presenting_source_name()
            .and_then(|src| {
                self.doc
                    .layer_profiles
                    .get(&src.to_lowercase())
                    .and_then(Option::as_ref)
                    .cloned()
            })
            .unwrap_or_else(|| self.table.clone())
    }

    fn with_facts<R>(&self, read: impl FnOnce(&Facts<'_>) -> R) -> R {
        let spec = self.spec();
        let hero = &self.doc.composed.plots[0];
        let path = ComponentPath(hero.path.clone());
        let plot = brightfield_spec::edit::plot_at_path(&spec, &path.0).expect("a plot");
        let channels = ShelfChannels::of_plot(plot).expect("a mark");
        let settings =
            ChannelSettings::of_plot_drawn(&spec, plot, &path.0, &channels, &hero.scales)
                .with_mark_layer(plot, 0, &hero.scales);
        let current_table = self.current_table();
        let taken: BTreeSet<String> = self
            .doc
            .waiting_steps()
            .iter()
            .map(|s| s.name.clone())
            .collect();
        read(&Facts {
            spec: &spec,
            path: &path,
            layer: 0,
            channels: &channels,
            settings: &settings,
            table: &current_table,
            protocol_table: None,
            taken_steps: &taken,
            protocol_tables: None,
        })
    }

    fn every(&self) -> Vec<Outcome> {
        self.with_facts(every_outcome)
    }

    fn named(&self, id: &str) -> Outcome {
        self.every()
            .into_iter()
            .find(|o| o.id == id)
            .unwrap_or_else(|| panic!("{id} is offered: {:?}", self.ids()))
    }

    fn ids(&self) -> Vec<String> {
        self.every().into_iter().map(|o| o.id).collect()
    }

    /// The change an outcome makes, with a value typed where it asks for one.
    fn change(&self, outcome: &Outcome) -> Change {
        let typed = match outcome.ask() {
            None => return outcome.change().expect("it writes").clone(),
            Some(Ask::Words) => "Some words",
            Some(Ask::Number) => "4",
            Some(Ask::Ends) => "0 to 80",
        };
        self.with_facts(|facts| outcome.answered(facts, typed))
            .expect("the value is taken")
    }

    fn keep(&mut self, outcome: &Outcome) -> bool {
        let change = self.change(outcome);
        let table = self.table.clone();
        self.doc
            .keep_change(0, 0, &outcome.id, &outcome.label, &change, &table)
    }

    /// The chart's file with the edits kept written into it.
    fn saved(&self) -> String {
        self.doc
            .pending_edits()
            .iter()
            .fold(self.text.clone(), |text, edit| {
                write_chart_edit(&text, edit)
                    .unwrap_or_else(|refusal| panic!("{edit:?} is not written: {refusal}"))
            })
    }
}

fn read(text: &str) -> Spec {
    parse_spec(text, Format::Yaml).expect("it parses").spec
}

/// Keep, save, open again and take back each outcome in turn, from the chart
/// as it opened.
fn each_outcome_holds(marks: &str) {
    let mut chart = Chart::open(marks);
    let before = chart.spec();
    let all = chart.every();
    assert!(all.len() > 8, "a chart has things to change: {all:?}");
    for outcome in all {
        let id = &outcome.id;
        let change = chart.change(&outcome);
        let pictured = chart
            .doc
            .changed_spec(0, 0, &change, &chart.table)
            .unwrap_or_else(|| panic!("{id} changes nothing"));
        assert!(
            chart.keep(&outcome),
            "{id} is kept: {:?}",
            chart.doc.chart_fault()
        );
        let after = chart.spec();
        assert_ne!(after, before, "{id} changes the chart");
        // For an outcome that adds a waiting step, the live spec carries the
        // step's temporary preview Parquet under `data:`, which Save strips.
        let mut after_for_compare = after.clone();
        if let Change::WithStep { step, .. } = &change {
            after_for_compare.data.shift_remove(&step.step_name);
            assert!(
                chart
                    .doc
                    .active_waiting_steps()
                    .iter()
                    .any(|s| s.name == step.step_name),
                "{id} did not record its waiting step"
            );
        }
        // As values, since a key written over a shared default may stand on
        // another line of the file.
        let blank = |spec: &Spec| {
            let text = brightfield_spec::parse::serialise_spec(spec).expect("it writes");
            serde_yaml::from_str::<serde_yaml::Value>(&text).expect("yaml")
        };
        assert_eq!(
            blank(&pictured),
            blank(&after_for_compare),
            "{id}'s picture is of what keeping it draws"
        );
        // What is listed next is read from the chart as it now is, so each
        // outcome with nothing to type still changes something.
        let next_table = chart.current_table();
        for next in chart.every().iter().filter(|o| o.ask().is_none()) {
            let next_change = next.change().expect("it writes");
            assert!(
                chart
                    .doc
                    .changed_spec(0, 0, next_change, &next_table)
                    .is_some(),
                "after {id}, {} is offered and changes nothing",
                next.id
            );
        }
        let text = chart.saved();
        assert_eq!(
            blank(&read(&text)),
            blank(&after_for_compare),
            "{id} opens again as it was drawn\n{text}"
        );
        assert!(chart.doc.undo_shelf_edit().is_some(), "{id} is one move");
        assert_eq!(chart.spec(), before, "one step back takes {id} back");
        assert!(chart.doc.pending_edits().is_empty(), "{id} leaves no edit");
        assert!(
            chart.doc.waiting_steps().is_empty(),
            "{id} leaves no waiting step after undo"
        );
    }
}

const BARS: &str =
    "  - mark: barY\n    data: { from: sales }\n    x: region\n    y: { avg: price }\n";
const CLICKED: &str = "  - mark: barY\n    data: { from: sales }\n    x: region\n    y: { avg: price }\n  - select: toggleX\n    as: $picked\n  - select: highlight\n    by: $picked\n";
const RANKED: &str = "  - mark: barX\n    data: { from: sales }\n    y: region\n    x: { sum: quantity }\n    sort: { y: -x }\n    fill: region\n";
const DOTS: &str = "  - mark: dot\n    data: { from: sales }\n    x: price\n    y: quantity\n";
const LINE: &str = "  - mark: lineY\n    data: { from: sales }\n    x: sold\n    y: price\n";
const HISTOGRAM: &str =
    "  - mark: rectY\n    data: { from: sales }\n    x: { bin: price }\n    y: { count: }\n";
const COLOURED: &str =
    "  - mark: dot\n    data: { from: sales }\n    x: price\n    y: quantity\n    fill: quantity\n  - legend: color\n";
const DIVERGING: &str =
    "  - mark: dot\n    data: { from: sales }\n    x: price\n    y: quantity\n    fill: quantity\n  - legend: color\ncolorScale: diverging\n";

#[test]
fn each_outcome_of_bars_holds() {
    each_outcome_holds(BARS);
}

#[test]
fn each_outcome_of_bars_that_are_clicked_holds() {
    each_outcome_holds(CLICKED);
}

/// A click on a bar selects its category whichever way the bars lie, whether
/// the file names the axis in the selection's kind or under `channels:`.
#[test]
fn bars_turned_on_their_side_are_still_selected_by_category() {
    let reads = |chart: &Chart| -> Vec<String> {
        let hero = &chart.doc.composed.plots[0];
        let pick = hero.gestures.iter().find_map(|g| g.pick.as_ref());
        let pick = pick.expect("a click selects");
        pick.source
            .fields
            .iter()
            .map(|field| field.column.clone())
            .collect()
    };
    let named = CLICKED.replace("toggleX", "toggle\n    channels: [x]");
    for marks in [CLICKED, &named] {
        let mut chart = Chart::open(marks);
        assert_eq!(reads(&chart), ["region"], "{marks}");
        assert!(chart.keep(&chart.named("turn")));
        assert_eq!(reads(&chart), ["region"], "{}", chart.saved());
    }
}

#[test]
fn each_outcome_of_ranked_bars_holds() {
    each_outcome_holds(RANKED);
}

#[test]
fn each_outcome_of_dots_holds() {
    each_outcome_holds(DOTS);
}

#[test]
fn each_outcome_of_a_line_holds() {
    each_outcome_holds(LINE);
}

#[test]
fn each_outcome_of_a_histogram_holds() {
    each_outcome_holds(HISTOGRAM);
}

#[test]
fn each_outcome_of_coloured_dots_holds() {
    each_outcome_holds(COLOURED);
}

/// Dots on a diverging scale are offered the two pairs it can run through, and
/// not the schemes of one hue.
#[test]
fn each_outcome_of_diverging_dots_holds() {
    each_outcome_holds(DIVERGING);
    let ids = Chart::open(DIVERGING).ids();
    let schemes: Vec<&String> = ids.iter().filter(|id| id.starts_with("scheme-")).collect();
    assert_eq!(schemes, ["scheme-rdbu"]);
}

/// What a chart takes from the file's `plotDefaults:` has no line of its own to
/// take out, and each outcome is written and opened again all the same.
#[test]
fn each_outcome_of_bars_with_shared_settings_holds() {
    let shared = format!("{BARS}plotDefaults:\n  yTickFormat: \".1f\"\n  title: Shared\n");
    each_outcome_holds(&shared);
    let mut chart = Chart::open(&shared);
    chart.keep(&chart.named("title-none"));
    let ids = chart.ids();
    assert!(
        !ids.contains(&"title-none".to_string()),
        "it is off: {ids:?}"
    );
}

/// An axis on a log scale takes no end at zero or below it.
#[test]
fn a_log_axis_refuses_an_end_at_zero() {
    let chart = Chart::open(&format!("{DOTS}xScale: log\n"));
    let answer = |id: &str, text: &str| {
        let outcome = chart.named(id);
        chart.with_facts(|facts| outcome.answered(facts, text))
    };
    let refused = answer("x-ends", "0 to 100").expect_err("a log axis has no zero");
    assert!(refused.contains("log scale"), "{refused}");
    assert!(answer("x-ends", "1 to 100").is_ok());
    assert!(answer("y-ends", "0 to 100").is_ok(), "y is linear");
}

/// A target line on a log axis refuses zero or negative values and widens the
/// drawn log domain for a positive target above the data; symlog accepts zero
/// and negative targets; a pinned domain stays pinned.
#[test]
fn a_target_line_on_a_log_or_symlog_axis_widens_or_refuses() {
    use brightfield_render::channel::Channel;
    use brightfield_render::Scale;

    let mut log_chart = Chart::open(&format!("{DOTS}yScale: log\n"));
    let y_target = log_chart.named("y-target");
    for bad in ["0", "-5"] {
        let refused = log_chart
            .with_facts(|facts| y_target.answered(facts, bad))
            .expect_err("a log axis refuses non-positive targets");
        assert!(refused.contains("log scale"), "{bad}: {refused}");
    }
    let change = log_chart
        .with_facts(|facts| y_target.answered(facts, "1000"))
        .expect("a positive log target is accepted");
    let table = log_chart.table.clone();
    assert!(log_chart
        .doc
        .keep_change(0, 0, &y_target.id, &y_target.label, &change, &table));
    match log_chart.doc.composed.plots[0].scales.get(Channel::Y) {
        Some(Scale::Log { domain_max, .. }) => {
            assert!(
                *domain_max >= 1000.0,
                "log y domain should widen to include 1000, got {domain_max}"
            );
        }
        other => panic!("expected Log y scale, got {other:?}"),
    }

    let mut pinned = Chart::open(&format!("{DOTS}yScale: log\nyDomain: [1, 100]\n"));
    let y_target = pinned.named("y-target");
    let change = pinned
        .with_facts(|facts| y_target.answered(facts, "1000"))
        .expect("a positive log target is accepted on a pinned log axis");
    let table = pinned.table.clone();
    assert!(pinned
        .doc
        .keep_change(0, 0, &y_target.id, &y_target.label, &change, &table));
    match pinned.doc.composed.plots[0].scales.get(Channel::Y) {
        Some(Scale::Log {
            domain_min,
            domain_max,
            ..
        }) => {
            assert_eq!((*domain_min, *domain_max), (1.0, 100.0));
        }
        other => panic!("expected pinned Log y scale, got {other:?}"),
    }

    let mut symlog = Chart::open(&format!("{DOTS}yScale: symlog\n"));
    let y_target = symlog.named("y-target");
    assert!(symlog
        .with_facts(|facts| y_target.answered(facts, "0"))
        .is_ok());
    let change = symlog
        .with_facts(|facts| y_target.answered(facts, "-10"))
        .expect("symlog accepts negative targets");
    let table = symlog.table.clone();
    assert!(symlog
        .doc
        .keep_change(0, 0, &y_target.id, &y_target.label, &change, &table));
    match symlog.doc.composed.plots[0].scales.get(Channel::Y) {
        Some(Scale::Symlog { domain_min, .. }) => {
            assert!(
                *domain_min <= -10.0,
                "symlog y domain should widen to include -10, got {domain_min}"
            );
        }
        other => panic!("expected Symlog y scale, got {other:?}"),
    }
}

/// A target line stands on an axis that runs over numbers: not on a map, nor on
/// a band whose names are numbers.
#[test]
fn a_target_line_needs_an_axis_that_runs_over_numbers() {
    let offers = |marks: &str, id: &str| Chart::open(marks).ids().contains(&id.to_string());
    let map = format!("{DOTS}projectionType: equirectangular\n");
    assert!(!offers(&map, "x-target") && !offers(&map, "y-target"));
    let banded =
        "  - mark: barY\n    data: { from: sales }\n    x: quantity\n    y: { avg: price }\n";
    assert!(!offers(banded, "x-target"));
    assert!(offers(banded, "y-target"));
    assert!(offers(DOTS, "x-target") && offers(DOTS, "y-target"));
    assert!(offers(HISTOGRAM, "y-target"));
}

/// Bars turned on their side keep their order, their figures and each axis's
/// own settings.
#[test]
fn bars_turned_on_their_side_take_their_axes_with_them() {
    let mut chart = Chart::open(
        "  - mark: barY\n    data: { from: sales }\n    x: region\n    y: { avg: price }\n    sort: { x: -y }\n",
    );
    chart.keep(&chart.named("y-format-currency"));
    chart.keep(&chart.named("turn"));
    let text = chart.saved();
    let spec = serde_yaml::from_str::<serde_yaml::Value>(&text).expect("yaml");
    let mark = &spec["plot"][0];
    assert_eq!(mark["mark"], "barX");
    assert_eq!(mark["y"], "region");
    assert_eq!(mark["x"]["avg"], "price");
    assert_eq!(mark["sort"]["y"], "-x");
    assert_eq!(spec["xTickFormat"], "$,f");
    assert!(spec.get("yTickFormat").is_none(), "{text}");
}

/// A setting that names a side of the plot names the matching side once bars
/// are turned, and turning them back gives the first one again.
#[test]
fn a_side_of_an_axis_turns_with_the_bars() {
    let mut chart = Chart::open(&format!(
        "{BARS}xInsetLeft: 4\nyInsetTop: 6\nxAxis: top\nyLabelAnchor: top\n"
    ));
    let sides = |chart: &Chart| {
        let spec = serde_yaml::from_str::<serde_yaml::Value>(&chart.saved()).expect("yaml");
        let mut held: Vec<String> = spec
            .as_mapping()
            .expect("a mapping")
            .iter()
            .filter_map(|(k, v)| Some((k.as_str()?, v)))
            .filter(|(k, _)| k.starts_with(['x', 'y']))
            .map(|(k, v)| format!("{k}: {}", serde_yaml::to_string(v).expect("yaml").trim()))
            .collect();
        held.sort();
        held
    };
    let was = sides(&chart);
    chart.keep(&chart.named("turn"));
    assert_eq!(
        sides(&chart),
        [
            "xInsetRight: 6",
            "xLabelAnchor: right",
            "yAxis: right",
            "yInsetBottom: 4"
        ]
    );
    chart.keep(&chart.named("turn"));
    assert_eq!(sides(&chart), was);
}

/// The chart's file after `turns` turns of bars that take `shared` from the
/// file's defaults and hold `own`.
fn turned(shared: &str, own: &str, turns: usize) -> serde_yaml::Value {
    let mut chart = Chart::open(&format!("{BARS}{own}plotDefaults:\n  {shared}\n"));
    for _ in 0..turns {
        chart.keep(&chart.named("turn"));
    }
    serde_yaml::from_str(&chart.saved()).expect("yaml")
}

/// A title from the shared defaults goes with its axis, and the category keeps
/// the title it gives itself. Turning back leaves neither on the wrong axis.
#[test]
fn a_shared_title_turns_with_its_axis_and_back() {
    let once = turned("yLabel: Price", "", 1);
    assert_eq!(once["xLabel"], "Price");
    assert_eq!(once["yLabel"], "region", "the category names itself");
    let twice = turned("yLabel: Price", "", 2);
    assert!(twice.get("xLabel").is_none(), "{twice:?}");
    assert_eq!(twice["yLabel"], "Price");
}

/// A title the chart hides over a shared one stays hidden on the axis it goes
/// to, and comes back hidden.
#[test]
fn a_hidden_title_stays_hidden_when_bars_turn() {
    let hidden = Some(&serde_yaml::Value::Null);
    let once = turned("yLabel: Price", "yLabel: null\n", 1);
    assert_eq!(once.get("xLabel"), hidden, "{once:?}");
    let twice = turned("yLabel: Price", "yLabel: null\n", 2);
    assert_eq!(twice.get("yLabel"), hidden, "{twice:?}");
    // The other axis's title hidden, beside one the defaults share.
    let twice = turned("yLabel: Price", "xLabel: null\n", 2);
    assert_eq!(twice.get("xLabel"), hidden, "{twice:?}");
    assert_eq!(twice["yLabel"], "Price");
}

/// An axis placed by the shared defaults hides no other axis when bars are
/// turned and turned back, and one the chart hides itself goes with its axis.
#[test]
fn a_shared_axis_side_turned_and_back_hides_no_other() {
    let once = turned("xAxis: top", "", 1);
    assert_eq!(once["yAxis"], "right");
    assert_eq!(once["xAxis"], "bottom", "a null would hide it");
    let twice = turned("xAxis: top", "", 2);
    assert!(twice.get("yAxis").is_none(), "{twice:?}");
    assert_eq!(twice["xAxis"], "top");
    let own = turned("xAxis: top", "xAxis: null\n", 1);
    assert_eq!(own.get("yAxis"), Some(&serde_yaml::Value::Null), "{own:?}");
    assert_eq!(own["xAxis"], "bottom", "only the hidden axis is hidden");
    let back = turned("xAxis: top", "xAxis: null\n", 2);
    assert_eq!(
        back.get("xAxis"),
        Some(&serde_yaml::Value::Null),
        "{back:?}"
    );
    assert_eq!(back["yAxis"], "left");
}

/// A number format the column's own type gives is on the chart already, so it
/// is not offered, and the others are.
#[test]
fn a_format_the_column_type_gives_is_not_offered() {
    let mut chart = Chart::open(
        "  - mark: barY\n    data: { from: sales }\n    x: region\n    y: { sum: price }\n",
    );
    chart.keep(&chart.named("y-format-currency"));
    let spec = chart.spec();
    let hero = &chart.doc.composed.plots[0];
    let path = ComponentPath(hero.path.clone());
    let plot = brightfield_spec::edit::plot_at_path(&spec, &path.0).expect("a plot");
    let channels = ShelfChannels::of_plot(plot).expect("a mark");
    let settings = ChannelSettings::of_plot_drawn(&spec, plot, &path.0, &channels, &hero.scales)
        .with_mark_layer(plot, 0, &hero.scales)
        .with_rule_formats(None, Some("$,f"));
    let empty_taken = BTreeSet::new();
    let ids: Vec<String> = every_outcome(&Facts {
        spec: &spec,
        path: &path,
        layer: 0,
        channels: &channels,
        settings: &settings,
        table: &chart.table,
        protocol_table: None,
        taken_steps: &empty_taken,
        protocol_tables: None,
    })
    .into_iter()
    .map(|o| o.id)
    .collect();
    assert!(!ids.contains(&"y-format-currency".to_string()), "{ids:?}");
    assert!(ids.contains(&"y-format-percent".to_string()), "{ids:?}");
}

/// A preview adds nothing to what Save writes, and backing out of it puts the
/// chart back.
#[test]
fn a_preview_is_not_an_edit() {
    let mut chart = Chart::open(BARS);
    let before = chart.spec();
    let biggest = chart.named("sort-biggest");
    let change = chart.change(&biggest);
    let table = chart.table.clone();
    assert!(chart.doc.preview_change(0, 0, &biggest.id, &change, &table));
    assert_ne!(chart.spec(), before, "the preview is drawn");
    assert!(chart.doc.pending_edits().is_empty());
    assert!(
        !chart.doc.preview_change(0, 0, &biggest.id, &change, &table),
        "a preview already drawn is not loaded again"
    );
    assert!(chart.doc.drop_shelf_preview());
    assert_eq!(chart.spec(), before);
}

/// A search finds an outcome by the analyst's word and by Mosaic's.
#[test]
fn a_search_finds_an_outcome_by_plain_words_and_by_mosaics() {
    let chart = Chart::open(BARS);
    let found = |query: &str| -> Vec<String> {
        chart
            .every()
            .into_iter()
            .filter(|o| o.matches(query))
            .map(|o| o.id)
            .collect()
    };
    assert!(found("horizontal").contains(&"turn".to_string()));
    assert!(found("barX").contains(&"turn".to_string()));
    assert!(found("Goal").contains(&"y-target".to_string()));
    assert!(found("largest order").contains(&"sort-biggest".to_string()));
    assert!(found("zzz").is_empty());
}

/// A typed value that is not the kind asked for says what to type.
#[test]
fn a_value_that_cannot_be_read_says_what_to_type() {
    let chart = Chart::open(DOTS);
    for (id, text) in [
        ("y-target", "lots"),
        ("x-ends", "5"),
        ("x-ends", "9 to 2"),
        ("title", " "),
    ] {
        let outcome = chart.named(id);
        let refused = chart
            .with_facts(|facts| outcome.answered(facts, text))
            .expect_err("it is refused");
        assert!(refused.ends_with('.'), "{id}: {refused}");
        assert_eq!(
            refused.contains("two") || refused.contains("second"),
            id == "x-ends",
            "{id}: {refused}"
        );
    }
}

/// Each part has something to offer, and no part offers one outcome twice.
#[test]
fn each_part_offers_its_outcomes_once() {
    let chart = Chart::open(COLOURED);
    for part in Part::ALL {
        let offered = chart.with_facts(|facts| outcomes(facts, part));
        assert!(!offered.is_empty(), "{part:?} offers something");
        let mut ids: Vec<&str> = offered.iter().map(|o| o.id.as_str()).collect();
        ids.sort_unstable();
        let count = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), count, "{part:?}: {ids:?}");
    }
}

/// The columns that say which file and row a staged row came from are not
/// offered, as the shelf does not list them.
#[test]
fn a_rows_own_origin_is_not_offered() {
    let mut chart =
        Chart::open("  - mark: dot\n    data: { from: sales }\n    x: price\n    y: quantity\n");
    for name in brightfield_ossie::LINEAGE {
        let mut origin = chart.table[0].clone();
        origin.name = name.to_string();
        chart.table.push(origin);
    }
    let ids = chart.ids();
    for channel in ["x-column", "y-column", "colour"] {
        assert!(ids.contains(&format!("{channel}-region")), "{ids:?}");
        for name in brightfield_ossie::LINEAGE {
            assert!(!ids.contains(&format!("{channel}-{name}")), "{ids:?}");
        }
    }
}

/// Unpivoting a summarised bar (`y: { sum: price }`) preserves the same
/// aggregate over the unpivoted value column (`y: { sum: value }`).
#[test]
fn unpivot_columns_preserves_y_summary_aggregate() {
    let mut chart = Chart::open(
        "  - mark: barY\n    data: { from: sales }\n    x: region\n    y: { sum: price }\n",
    );
    let outcome = chart.named("unpivot-columns");
    assert!(chart.keep(&outcome), "unpivot-columns must keep");
    let spec = chart.spec();
    let hero = &chart.doc.composed.plots[0];
    let plot = brightfield_spec::edit::plot_at_path(&spec, &hero.path).expect("plot");
    let mark = plot
        .items
        .iter()
        .find_map(|item| match item {
            brightfield_spec::ast::Component::Mark(m) => Some(m),
            _ => None,
        })
        .expect("line mark");
    assert_eq!(mark.kind, brightfield_spec::vocab::MarkKind::LineY);
    assert_eq!(
        mark.options.get("y"),
        Some(&brightfield_spec::ast::ValueOrParamRef::Value(
            brightfield_spec::ast::SpecValue::Aggregate {
                func: brightfield_spec::ast::AggregateFunc::Sum,
                column: Some("value".to_string()),
            }
        )),
        "y summary aggregate must be preserved on the unpivoted value column"
    );
}

/// When `protocol_tables` is supplied, a chart reading a chart-local SQL query
/// (such as `<table>_derived`) offers chart-only outcomes and no step-backed
/// outcomes.
#[test]
fn chart_local_query_source_offers_no_step_outcomes() {
    let text = format!(
        "data:\n  sales_derived: \"{ROWS}\"\nplot:\n  - mark: lineY\n    data: {{ from: sales_derived }}\n    x: sold\n    y: price\nwidth: 480\nheight: 300\n"
    );
    let mut live = LiveDashboard::load_str(&text, None).expect("loads");
    let composed = live.present().expect("draws");
    let mut doc = ChartDoc::headless(composed);
    doc.attach_live(live);
    let table = doc
        .layer_table_profiles("sales_derived")
        .expect("profiled")
        .to_vec();
    let spec = doc.live_spec().expect("live").clone();
    let hero = &doc.composed.plots[0];
    let path = ComponentPath(hero.path.clone());
    let plot = brightfield_spec::edit::plot_at_path(&spec, &path.0).expect("plot");
    let channels = ShelfChannels::of_plot(plot).expect("channels");
    let settings = ChannelSettings::of_plot_drawn(&spec, plot, &path.0, &channels, &hero.scales)
        .with_mark_layer(plot, 0, &hero.scales);
    let protocol_tables: BTreeSet<String> = ["sales".to_string()].into_iter().collect();
    let offered = every_outcome(&Facts {
        spec: &spec,
        path: &path,
        layer: 0,
        channels: &channels,
        settings: &settings,
        table: &table,
        protocol_table: Some("sales"),
        taken_steps: &protocol_tables,
        protocol_tables: Some(&protocol_tables),
    });
    assert!(
        offered.iter().any(|o| !o.adds_step()),
        "chart-only outcomes must still be offered"
    );
    assert!(
        offered.iter().all(|o| !o.adds_step()),
        "chart-local query source must not offer step outcomes: {:?}",
        offered
            .iter()
            .filter(|o| o.adds_step())
            .map(|o| &o.id)
            .collect::<Vec<_>>()
    );

    // Bare-string `opened: "SELECT ..."` parses as `DataSourceKind::Shorthand`
    // (the form Brightfield writes when a file has derived or cast columns)
    // and must also refuse step-backed outcomes.
    let shorthand_text = format!(
        "data:\n  opened: \"{ROWS}\"\nplot:\n  - mark: lineY\n    data: {{ from: opened }}\n    x: sold\n    y: price\nwidth: 480\nheight: 300\n"
    );
    let mut live2 = LiveDashboard::load_str(&shorthand_text, None).expect("loads");
    let composed2 = live2.present().expect("draws");
    let mut doc2 = ChartDoc::headless(composed2);
    doc2.attach_live(live2);
    let table2 = doc2
        .layer_table_profiles("opened")
        .expect("profiled")
        .to_vec();
    let spec2 = doc2.live_spec().expect("live").clone();
    let hero2 = &doc2.composed.plots[0];
    let path2 = ComponentPath(hero2.path.clone());
    let plot2 = brightfield_spec::edit::plot_at_path(&spec2, &path2.0).expect("plot");
    let channels2 = ShelfChannels::of_plot(plot2).expect("channels");
    let settings2 =
        ChannelSettings::of_plot_drawn(&spec2, plot2, &path2.0, &channels2, &hero2.scales)
            .with_mark_layer(plot2, 0, &hero2.scales);
    let offered2 = every_outcome(&Facts {
        spec: &spec2,
        path: &path2,
        layer: 0,
        channels: &channels2,
        settings: &settings2,
        table: &table2,
        protocol_table: Some("sales"),
        taken_steps: &protocol_tables,
        protocol_tables: Some(&protocol_tables),
    });
    assert!(
        offered2.iter().any(|o| !o.adds_step()),
        "chart-only outcomes must still be offered for shorthand opened"
    );
    assert!(
        offered2.iter().all(|o| !o.adds_step()),
        "shorthand opened query must not offer step outcomes: {:?}",
        offered2
            .iter()
            .filter(|o| o.adds_step())
            .map(|o| &o.id)
            .collect::<Vec<_>>()
    );
}

/// On a two-plot page sharing a crossfilter selection, outcomes that invent or
/// drop columns (`unpivot-columns`, `top-five-other`, `clear-zeros`) are
/// skipped so brushing cannot publish columns missing from the sibling plot,
/// while `leave-zeros-out` (same schema) stays available.
#[test]
fn linked_crossfilter_plot_skips_schema_changing_step_outcomes() {
    let linked = "\
params:
  sel: { select: crossfilter }
data:
  sales: \"SELECT 'g' || (i % 8) AS region, CASE WHEN i % 4 = 0 THEN 0.0 ELSE i + 1.0 END AS price, i + 10.0 AS quantity FROM range(24) r(i)\"
hconcat:
  - plot:
      - mark: barY
        data: { from: sales, filterBy: $sel }
        x: region
        y: { sum: price }
      - select: toggleX
        as: $sel
    width: 300
    height: 240
  - plot:
      - mark: dot
        data: { from: sales, filterBy: $sel }
        x: price
        y: quantity
    width: 300
    height: 240
";
    let mut live = LiveDashboard::load_str(linked, None).expect("loads");
    let composed = live.present().expect("draws");
    let mut doc = ChartDoc::headless(composed);
    doc.attach_live(live);
    let table = doc
        .layer_table_profiles("sales")
        .expect("profiled")
        .to_vec();
    let spec = doc.live_spec().expect("live").clone();
    let hero = &doc.composed.plots[0];
    let path = ComponentPath(hero.path.clone());
    let plot = brightfield_spec::edit::plot_at_path(&spec, &path.0).expect("plot");
    let channels = ShelfChannels::of_plot(plot).expect("channels");
    let settings = ChannelSettings::of_plot_drawn(&spec, plot, &path.0, &channels, &hero.scales)
        .with_mark_layer(plot, 0, &hero.scales);
    let empty = BTreeSet::new();
    let ids: Vec<String> = every_outcome(&Facts {
        spec: &spec,
        path: &path,
        layer: 0,
        channels: &channels,
        settings: &settings,
        table: &table,
        protocol_table: None,
        taken_steps: &empty,
        protocol_tables: None,
    })
    .into_iter()
    .map(|o| o.id)
    .collect();
    for forbidden in ["unpivot-columns", "top-five-other", "clear-zeros"] {
        assert!(
            !ids.contains(&forbidden.to_string()),
            "{forbidden} must be skipped on a linked crossfilter page: {ids:?}"
        );
    }
    assert!(
        ids.contains(&"leave-zeros-out".to_string()),
        "leave-zeros-out keeps the table schema and should still be offered: {ids:?}"
    );
}

/// Top five and Other breaks equal-rank ties deterministically by category name
/// ascending, so the same six tied categories always keep the first five names.
#[test]
fn top_five_breaks_ties_deterministically_by_category_name() {
    let tied = "\
data:
  tied: \"SELECT cat, 10 AS amount FROM (VALUES ('zeta'), ('alpha'), ('delta'), ('beta'), ('epsilon'), ('gamma')) t(cat)\"
plot:
  - mark: barY
    data: { from: tied }
    x: cat
    y: { sum: amount }
width: 480
height: 300
";
    let mut live = LiveDashboard::load_str(tied, None).expect("loads");
    let composed = live.present().expect("draws");
    let mut doc = ChartDoc::headless(composed);
    doc.attach_live(live);
    let table = doc.layer_table_profiles("tied").expect("profiled").to_vec();
    let spec = doc.live_spec().expect("live").clone();
    let hero = &doc.composed.plots[0];
    let path = ComponentPath(hero.path.clone());
    let plot = brightfield_spec::edit::plot_at_path(&spec, &path.0).expect("plot");
    let channels = ShelfChannels::of_plot(plot).expect("channels");
    let settings = ChannelSettings::of_plot_drawn(&spec, plot, &path.0, &channels, &hero.scales)
        .with_mark_layer(plot, 0, &hero.scales);
    let empty = BTreeSet::new();
    let outcome = every_outcome(&Facts {
        spec: &spec,
        path: &path,
        layer: 0,
        channels: &channels,
        settings: &settings,
        table: &table,
        protocol_table: None,
        taken_steps: &empty,
        protocol_tables: None,
    })
    .into_iter()
    .find(|o| o.id == "top-five-other")
    .expect("top-five-other offered");
    let Some(Change::WithStep { step, .. }) = outcome.change() else {
        panic!("expected Change::WithStep");
    };
    let built = step.operation_model().expect("model");
    assert!(
        built
            .model
            .contains("ORDER BY sum(\"amount\") DESC, \"cat\" ASC LIMIT 5"),
        "expected deterministic tie-breaker in SQL:\n{}",
        built.model
    );
    let tmp = tempfile::tempdir().expect("tempdir");
    let out = tmp.path().join("tied_top_five.parquet");
    let profiles = brightfield_engine::preview_chart_step_to_parquet(
        &spec,
        None,
        None,
        &step.step_name,
        &built.model,
        &out,
    )
    .expect("preview");
    let top_profile = profiles
        .iter()
        .find(|p| p.name == "cat_top_5")
        .expect("cat_top_5 profile");
    let mut vals: Vec<&str> = top_profile
        .top_values
        .iter()
        .map(|v| v.value.as_str())
        .collect();
    vals.sort_unstable();
    assert_eq!(
        vals,
        vec!["Other", "alpha", "beta", "delta", "epsilon", "gamma"],
        "first five names alphabetically must be kept and zeta folded into Other"
    );
}

/// The rows under each name once `names`, each counted once less than the one
/// before it from ten, are folded into their top five.
fn folded_counts(names: &[&str]) -> std::collections::BTreeMap<String, u64> {
    let mut rows = String::from("cat\n");
    for (i, name) in names.iter().enumerate() {
        rows.push_str(&format!("{name}\n").repeat(10 - i));
    }
    let tmp = tempfile::tempdir().expect("tempdir");
    let csv = tmp.path().join("tied.csv");
    std::fs::write(&csv, rows).expect("rows");
    let text = format!(
        "data:\n  tied: {{ file: {:?} }}\nplot:\n  - mark: barX\n    data: {{ from: tied }}\n    x: {{ count: }}\n    y: cat\nwidth: 480\nheight: 300\n",
        csv.display().to_string()
    );
    let mut live = LiveDashboard::load_str(&text, None).expect("loads");
    let composed = live.present().expect("draws");
    let mut doc = ChartDoc::headless(composed);
    doc.attach_live(live);
    let table = doc.layer_table_profiles("tied").expect("profiled").to_vec();
    let spec = doc.live_spec().expect("live").clone();
    let path = ComponentPath(doc.composed.plots[0].path.clone());
    let plot = brightfield_spec::edit::plot_at_path(&spec, &path.0).expect("plot");
    let channels = ShelfChannels::of_plot(plot).expect("channels");
    let empty = BTreeSet::new();
    let outcome = every_outcome(&Facts {
        spec: &spec,
        path: &path,
        layer: 0,
        channels: &channels,
        settings: &ChannelSettings::default(),
        table: &table,
        protocol_table: None,
        taken_steps: &empty,
        protocol_tables: None,
    })
    .into_iter()
    .find(|o| o.id == "top-five-other")
    .expect("top-five-other offered");
    let Some(Change::WithStep { step, .. }) = outcome.change() else {
        panic!("expected Change::WithStep");
    };
    let built = step.operation_model().expect("model");
    let out = tmp.path().join("top_five.parquet");
    let profiles = brightfield_engine::preview_chart_step_to_parquet(
        &spec,
        None,
        None,
        &step.step_name,
        &built.model,
        &out,
    )
    .expect("preview");
    profiles
        .iter()
        .find(|p| p.name == "cat_top_5")
        .expect("cat_top_5 profile")
        .top_values
        .iter()
        .map(|v| (v.value.clone(), v.count))
        .collect()
}

/// A category called Other that is one of the five keeps its own count, and
/// the rest are counted under a name none of the five has.
#[test]
fn top_five_other_keeps_a_real_other_apart_from_the_rest() {
    let counts = folded_counts(&["Other", "a", "b", "c", "d", "e", "f"]);
    assert_eq!(counts.get("Other"), Some(&10), "{counts:?}");
    assert_eq!(counts.get("Other (the rest)"), Some(&(5 + 4)), "{counts:?}");

    let counts = folded_counts(&["Other", "Other (the rest)", "b", "c", "d", "e", "f"]);
    assert_eq!(counts.get("Other"), Some(&10), "{counts:?}");
    assert_eq!(counts.get("Other (the rest)"), Some(&9), "{counts:?}");
    assert_eq!(
        counts.get("Other (the rest 2)"),
        Some(&(5 + 4)),
        "{counts:?}"
    );

    let counts = folded_counts(&["a", "b", "c", "d", "e", "f"]);
    assert_eq!(counts.get("Other"), Some(&5), "{counts:?}");
}

/// Unpivoting clears a generated `yLabel` naming the old y column while
/// keeping an analyst-typed custom `yLabel`.
#[test]
fn unpivot_columns_clears_generated_y_label_and_keeps_custom() {
    let generated_text = format!(
        "data:\n  sales: \"{ROWS}\"\nplot:\n  - mark: lineY\n    data: {{ from: sales }}\n    x: sold\n    y: price\nyLabel: price\nwidth: 480\nheight: 300\n"
    );
    let mut live = LiveDashboard::load_str(&generated_text, None).expect("loads");
    let composed = live.present().expect("draws");
    let mut doc = ChartDoc::headless(composed);
    doc.attach_live(live);
    let table = doc
        .layer_table_profiles("sales")
        .expect("profiled")
        .to_vec();
    let spec = doc.live_spec().expect("live").clone();
    let hero = &doc.composed.plots[0];
    let path = ComponentPath(hero.path.clone());
    let plot = brightfield_spec::edit::plot_at_path(&spec, &path.0).expect("plot");
    let channels = ShelfChannels::of_plot(plot).expect("channels");
    let settings = ChannelSettings::of_plot_drawn(&spec, plot, &path.0, &channels, &hero.scales)
        .with_mark_layer(plot, 0, &hero.scales);
    let empty = BTreeSet::new();
    let outcome = every_outcome(&Facts {
        spec: &spec,
        path: &path,
        layer: 0,
        channels: &channels,
        settings: &settings,
        table: &table,
        protocol_table: None,
        taken_steps: &empty,
        protocol_tables: None,
    })
    .into_iter()
    .find(|o| o.id == "unpivot-columns")
    .expect("unpivot-columns offered");
    let change = outcome.change().expect("writes").clone();
    assert!(doc.keep_change(0, 0, &outcome.id, &outcome.label, &change, &table));
    let after = doc.live_spec().expect("live");
    let after_plot = brightfield_spec::edit::plot_at_path(after, &path.0).expect("plot");
    assert!(
        !after_plot.attributes.contains_key("yLabel"),
        "generated yLabel matching old y column must be cleared"
    );

    // Custom yLabel must be preserved.
    let custom_text = format!(
        "data:\n  sales: \"{ROWS}\"\nplot:\n  - mark: lineY\n    data: {{ from: sales }}\n    x: sold\n    y: price\nyLabel: \"Custom Metric\"\nwidth: 480\nheight: 300\n"
    );
    let mut live2 = LiveDashboard::load_str(&custom_text, None).expect("loads");
    let composed2 = live2.present().expect("draws");
    let mut doc2 = ChartDoc::headless(composed2);
    doc2.attach_live(live2);
    let spec2 = doc2.live_spec().expect("live").clone();
    let hero2 = &doc2.composed.plots[0];
    let path2 = ComponentPath(hero2.path.clone());
    let plot2 = brightfield_spec::edit::plot_at_path(&spec2, &path2.0).expect("plot");
    let channels2 = ShelfChannels::of_plot(plot2).expect("channels");
    let settings2 =
        ChannelSettings::of_plot_drawn(&spec2, plot2, &path2.0, &channels2, &hero2.scales)
            .with_mark_layer(plot2, 0, &hero2.scales);
    let outcome2 = every_outcome(&Facts {
        spec: &spec2,
        path: &path2,
        layer: 0,
        channels: &channels2,
        settings: &settings2,
        table: &table,
        protocol_table: None,
        taken_steps: &empty,
        protocol_tables: None,
    })
    .into_iter()
    .find(|o| o.id == "unpivot-columns")
    .expect("unpivot-columns offered");
    let change2 = outcome2.change().expect("writes").clone();
    assert!(doc2.keep_change(0, 0, &outcome2.id, &outcome2.label, &change2, &table));
    let after2 = doc2.live_spec().expect("live");
    let after_plot2 = brightfield_spec::edit::plot_at_path(after2, &path2.0).expect("plot");
    assert_eq!(
        after_plot2.attributes.get("yLabel"),
        Some(&brightfield_spec::ast::SpecValue::String(
            "Custom Metric".to_string()
        )),
        "custom yLabel must stay untouched"
    );
}

/// Clicking the legend on a stacked bar with 3 bands and 8 colours offers
/// `top-five-colours` and groups the colour column rather than the band axis.
#[test]
fn legend_top_five_groups_colour_column_on_stacked_bars() {
    let stacked = "\
data:
  stacked: \"SELECT 'b' || (i % 3) AS band, 'c' || (i % 8) AS hue, (i % 5) + 1 AS val FROM range(48) r(i)\"
plot:
  - mark: barY
    data: { from: stacked }
    x: band
    y: { sum: val }
    fill: hue
width: 480
height: 300
";
    let mut live = LiveDashboard::load_str(stacked, None).expect("loads");
    let composed = live.present().expect("draws");
    let mut doc = ChartDoc::headless(composed);
    doc.attach_live(live);
    let table = doc
        .layer_table_profiles("stacked")
        .expect("profiled")
        .to_vec();
    let spec = doc.live_spec().expect("live").clone();
    let hero = &doc.composed.plots[0];
    let path = ComponentPath(hero.path.clone());
    let plot = brightfield_spec::edit::plot_at_path(&spec, &path.0).expect("plot");
    let channels = ShelfChannels::of_plot(plot).expect("channels");
    let settings = ChannelSettings::of_plot_drawn(&spec, plot, &path.0, &channels, &hero.scales)
        .with_mark_layer(plot, 0, &hero.scales);
    let empty = BTreeSet::new();
    let legend_outcomes = outcomes(
        &Facts {
            spec: &spec,
            path: &path,
            layer: 0,
            channels: &channels,
            settings: &settings,
            table: &table,
            protocol_table: None,
            taken_steps: &empty,
            protocol_tables: None,
        },
        Part::Legend,
    );
    let top = legend_outcomes
        .into_iter()
        .find(|o| o.id == "top-five-colours")
        .expect("legend must offer top-five-colours");
    let change = top.change().expect("writes").clone();
    assert!(doc.keep_change(0, 0, &top.id, &top.label, &change, &table));
    let after = doc.live_spec().expect("live");
    let after_plot = brightfield_spec::edit::plot_at_path(after, &path.0).expect("plot");
    let mark = after_plot
        .items
        .iter()
        .find_map(|item| match item {
            brightfield_spec::ast::Component::Mark(m) => Some(m),
            _ => None,
        })
        .expect("bar mark");
    assert_eq!(
        mark.options.get("x"),
        Some(&brightfield_spec::ast::ValueOrParamRef::Value(
            brightfield_spec::ast::SpecValue::String("band".to_string())
        )),
        "band axis must remain unchanged"
    );
    assert_eq!(
        mark.options.get("fill"),
        Some(&brightfield_spec::ast::ValueOrParamRef::Value(
            brightfield_spec::ast::SpecValue::String("hue_top_5".to_string())
        )),
        "fill channel must move to hue_top_5"
    );
}

/// "Leave zeros out" uses `IS DISTINCT FROM 0`, dropping zero rows while
/// keeping NULL (empty) rows intact.
#[test]
fn leave_zeros_out_keeps_null_rows() {
    let with_null = "\
data:
  daily: \"SELECT day, sales FROM (VALUES ('2026-01-01', 10), ('2026-01-02', 0), ('2026-01-03', NULL)) t(day, sales)\"
plot:
  - mark: lineY
    data: { from: daily }
    x: day
    y: sales
width: 480
height: 300
";
    let mut live = LiveDashboard::load_str(with_null, None).expect("loads");
    let composed = live.present().expect("draws");
    let mut doc = ChartDoc::headless(composed);
    doc.attach_live(live);
    let table = doc
        .layer_table_profiles("daily")
        .expect("profiled")
        .to_vec();
    let spec = doc.live_spec().expect("live").clone();
    let hero = &doc.composed.plots[0];
    let path = ComponentPath(hero.path.clone());
    let plot = brightfield_spec::edit::plot_at_path(&spec, &path.0).expect("plot");
    let channels = ShelfChannels::of_plot(plot).expect("channels");
    let settings = ChannelSettings::of_plot_drawn(&spec, plot, &path.0, &channels, &hero.scales)
        .with_mark_layer(plot, 0, &hero.scales);
    let empty = BTreeSet::new();
    let outcome = every_outcome(&Facts {
        spec: &spec,
        path: &path,
        layer: 0,
        channels: &channels,
        settings: &settings,
        table: &table,
        protocol_table: None,
        taken_steps: &empty,
        protocol_tables: None,
    })
    .into_iter()
    .find(|o| o.id == "leave-zeros-out")
    .expect("leave-zeros-out offered");
    let Some(Change::WithStep { step, .. }) = outcome.change() else {
        panic!("expected Change::WithStep");
    };
    let built = step.operation_model().expect("model");
    let tmp = tempfile::tempdir().expect("tempdir");
    let out = tmp.path().join("daily_no_zeros.parquet");
    let profiles = brightfield_engine::preview_chart_step_to_parquet(
        &spec,
        None,
        None,
        &step.step_name,
        &built.model,
        &out,
    )
    .expect("preview");
    let sales = profiles
        .iter()
        .find(|p| p.name == "sales")
        .expect("sales profile");
    assert_eq!(sales.non_null, 1, "must keep the single non-zero row (10)");
    assert_eq!(sales.nulls, 1, "NULL row must stay intact");
}

/// Top five with `y: { count: col }` ranks by `count("col")` (non-null count)
/// rather than `count(*)`, so a category whose rows hold NULL in `col` is
/// folded into `Other`.
#[test]
fn top_five_count_column_ranks_by_non_null_values() {
    let sparse = "\
data:
  sparse: \"SELECT cat, val FROM (VALUES \
    ('empty_big', NULL), ('empty_big', NULL), ('empty_big', NULL), ('empty_big', NULL), \
    ('a', 1), ('a', 2), ('b', 1), ('b', 2), ('c', 1), ('d', 1), ('e', 1)\
  ) t(cat, val)\"
plot:
  - mark: barY
    data: { from: sparse }
    x: cat
    y: { count: val }
width: 480
height: 300
";
    let mut live = LiveDashboard::load_str(sparse, None).expect("loads");
    let composed = live.present().expect("draws");
    let mut doc = ChartDoc::headless(composed);
    doc.attach_live(live);
    let table = doc
        .layer_table_profiles("sparse")
        .expect("profiled")
        .to_vec();
    let spec = doc.live_spec().expect("live").clone();
    let hero = &doc.composed.plots[0];
    let path = ComponentPath(hero.path.clone());
    let plot = brightfield_spec::edit::plot_at_path(&spec, &path.0).expect("plot");
    let channels = ShelfChannels::of_plot(plot).expect("channels");
    let settings = ChannelSettings::of_plot_drawn(&spec, plot, &path.0, &channels, &hero.scales)
        .with_mark_layer(plot, 0, &hero.scales);
    let empty = BTreeSet::new();
    let outcome = every_outcome(&Facts {
        spec: &spec,
        path: &path,
        layer: 0,
        channels: &channels,
        settings: &settings,
        table: &table,
        protocol_table: None,
        taken_steps: &empty,
        protocol_tables: None,
    })
    .into_iter()
    .find(|o| o.id == "top-five-other")
    .expect("top-five-other offered");
    let Some(Change::WithStep { step, .. }) = outcome.change() else {
        panic!("expected Change::WithStep");
    };
    let built = step.operation_model().expect("model");
    assert!(
        built.model.contains("count(\"val\")"),
        "expected count(\"val\") in SQL:\n{}",
        built.model
    );
    let tmp = tempfile::tempdir().expect("tempdir");
    let out = tmp.path().join("sparse_top_five.parquet");
    let profiles = brightfield_engine::preview_chart_step_to_parquet(
        &spec,
        None,
        None,
        &step.step_name,
        &built.model,
        &out,
    )
    .expect("preview");
    let top_profile = profiles
        .iter()
        .find(|p| p.name == "cat_top_5")
        .expect("cat_top_5 profile");
    let mut vals: Vec<&str> = top_profile
        .top_values
        .iter()
        .map(|v| v.value.as_str())
        .collect();
    vals.sort_unstable();
    assert_eq!(
        vals,
        vec!["Other", "a", "b", "c", "d", "e"],
        "empty_big (0 non-null values) must be folded into Other"
    );
}

/// Clicking the legend on a horizontal stacked bar (`barX`, measure on `x`,
/// band on `y`) ranks colours by the `x` measure rather than falling back to
/// row count on `y`.
#[test]
fn legend_top_five_on_horizontal_bar_ranks_by_x_measure() {
    let horiz = "\
data:
  horiz: \"SELECT band, hue, val FROM (VALUES \
    ('b1', 'whale', 1000), \
    ('b1', 'c1', 1), ('b2', 'c1', 1), ('b3', 'c1', 1), \
    ('b1', 'c2', 1), ('b2', 'c2', 1), ('b3', 'c2', 1), \
    ('b1', 'c3', 1), ('b2', 'c3', 1), ('b3', 'c3', 1), \
    ('b1', 'c4', 1), ('b2', 'c4', 1), ('b3', 'c4', 1), \
    ('b1', 'c5', 1), ('b2', 'c5', 1), ('b3', 'c5', 1)\
  ) t(band, hue, val)\"
plot:
  - mark: barX
    data: { from: horiz }
    x: { sum: val }
    y: band
    fill: hue
width: 480
height: 300
";
    let mut live = LiveDashboard::load_str(horiz, None).expect("loads");
    let composed = live.present().expect("draws");
    let mut doc = ChartDoc::headless(composed);
    doc.attach_live(live);
    let table = doc
        .layer_table_profiles("horiz")
        .expect("profiled")
        .to_vec();
    let spec = doc.live_spec().expect("live").clone();
    let hero = &doc.composed.plots[0];
    let path = ComponentPath(hero.path.clone());
    let plot = brightfield_spec::edit::plot_at_path(&spec, &path.0).expect("plot");
    let channels = ShelfChannels::of_plot(plot).expect("channels");
    let settings = ChannelSettings::of_plot_drawn(&spec, plot, &path.0, &channels, &hero.scales)
        .with_mark_layer(plot, 0, &hero.scales);
    let empty = BTreeSet::new();
    let top = outcomes(
        &Facts {
            spec: &spec,
            path: &path,
            layer: 0,
            channels: &channels,
            settings: &settings,
            table: &table,
            protocol_table: None,
            taken_steps: &empty,
            protocol_tables: None,
        },
        Part::Legend,
    )
    .into_iter()
    .find(|o| o.id == "top-five-colours")
    .expect("barX legend must offer top-five-colours");
    let Some(Change::WithStep { step, .. }) = top.change() else {
        panic!("expected Change::WithStep");
    };
    let built = step.operation_model().expect("model");
    assert!(
        built.model.contains("sum(\"val\")"),
        "expected sum(\"val\") ranking on barX:\n{}",
        built.model
    );
    let tmp = tempfile::tempdir().expect("tempdir");
    let out = tmp.path().join("horiz_top_five.parquet");
    let profiles = brightfield_engine::preview_chart_step_to_parquet(
        &spec,
        None,
        None,
        &step.step_name,
        &built.model,
        &out,
    )
    .expect("preview");
    let top_profile = profiles
        .iter()
        .find(|p| p.name == "hue_top_5")
        .expect("hue_top_5 profile");
    assert!(
        top_profile.top_values.iter().any(|v| v.value == "whale"),
        "whale (largest x sum despite 1 row) must stay out of Other: {:?}",
        top_profile.top_values
    );
}

/// Retyping a sized dot chart (`r: population`) to `lineY` via `unpivot-columns`
/// removes the dot's `r` size channel so the saved `lineY` does not reference a
/// melted column, and a numeric facet column (`fx: year`) stays out of the
/// melted measures so the split still has its column.
#[test]
fn unpivot_columns_leaves_behind_dot_size_and_keeps_numeric_facet() {
    let sized_dot = "\
data:
  cities: \"SELECT '2026-01-01' AS day, 10.0 AS price, 20.0 AS quantity, 500.0 AS population UNION ALL SELECT '2026-01-02', 12.0, 22.0, 600.0\"
plot:
  - mark: dot
    data: { from: cities }
    x: day
    y: quantity
    r: population
width: 480
height: 300
";
    let mut live = LiveDashboard::load_str(sized_dot, None).expect("loads");
    let composed = live.present().expect("draws");
    let mut doc = ChartDoc::headless(composed);
    doc.attach_live(live);
    let table = doc
        .layer_table_profiles("cities")
        .expect("profiled")
        .to_vec();
    let spec = doc.live_spec().expect("live").clone();
    let hero = &doc.composed.plots[0];
    let path = ComponentPath(hero.path.clone());
    let plot = brightfield_spec::edit::plot_at_path(&spec, &path.0).expect("plot");
    let channels = ShelfChannels::of_plot(plot).expect("channels");
    let settings = ChannelSettings::of_plot_drawn(&spec, plot, &path.0, &channels, &hero.scales)
        .with_mark_layer(plot, 0, &hero.scales);
    let empty = BTreeSet::new();
    let outcome = every_outcome(&Facts {
        spec: &spec,
        path: &path,
        layer: 0,
        channels: &channels,
        settings: &settings,
        table: &table,
        protocol_table: None,
        taken_steps: &empty,
        protocol_tables: None,
    })
    .into_iter()
    .find(|o| o.id == "unpivot-columns")
    .expect("unpivot-columns offered on sized dot");
    let change = outcome.change().expect("writes").clone();
    assert!(doc.keep_change(0, 0, &outcome.id, &outcome.label, &change, &table));
    let after = doc.live_spec().expect("live");
    let after_plot = brightfield_spec::edit::plot_at_path(after, &path.0).expect("plot");
    let mark = after_plot
        .items
        .iter()
        .find_map(|item| match item {
            brightfield_spec::ast::Component::Mark(m) => Some(m),
            _ => None,
        })
        .expect("mark");
    assert!(
        !mark.options.contains_key("r"),
        "retyping dot to lineY must drop the melted size channel `r`: {:?}",
        mark.options
    );
    assert!(
        doc.composed.mark_faults.is_empty(),
        "unpivoted dot chart must draw with no mark faults: {:?}",
        doc.composed.mark_faults
    );

    // A numeric facet column (`fx: year`) must stay out of `measure_cols`.
    let faceted = "\
data:
  metrics: \"SELECT '2026-01-01' AS day, 2026 AS year, 10.0 AS north, 20.0 AS south UNION ALL SELECT '2026-01-02', 2026, 12.0, 24.0\"
plot:
  - mark: lineY
    data: { from: metrics }
    x: day
    y: north
    fx: year
width: 480
height: 300
";
    let mut live2 = LiveDashboard::load_str(faceted, None).expect("loads");
    let composed2 = live2.present().expect("draws");
    let mut doc2 = ChartDoc::headless(composed2);
    doc2.attach_live(live2);
    let table2 = doc2
        .layer_table_profiles("metrics")
        .expect("profiled")
        .to_vec();
    let spec2 = doc2.live_spec().expect("live").clone();
    let hero2 = &doc2.composed.plots[0];
    let path2 = ComponentPath(hero2.path.clone());
    let plot2 = brightfield_spec::edit::plot_at_path(&spec2, &path2.0).expect("plot");
    let channels2 = ShelfChannels::of_plot(plot2).expect("channels");
    let settings2 =
        ChannelSettings::of_plot_drawn(&spec2, plot2, &path2.0, &channels2, &hero2.scales)
            .with_mark_layer(plot2, 0, &hero2.scales);
    let outcome2 = every_outcome(&Facts {
        spec: &spec2,
        path: &path2,
        layer: 0,
        channels: &channels2,
        settings: &settings2,
        table: &table2,
        protocol_table: None,
        taken_steps: &empty,
        protocol_tables: None,
    })
    .into_iter()
    .find(|o| o.id == "unpivot-columns")
    .expect("unpivot-columns offered with 2 non-facet numeric columns");
    let Some(Change::WithStep { step, .. }) = outcome2.change() else {
        panic!("expected Change::WithStep");
    };
    let melted_cols: Vec<&str> = step
        .args
        .iter()
        .find(|(k, _)| k == "columns")
        .and_then(|(_, v)| v.as_array())
        .expect("columns array")
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    assert!(
        !melted_cols.iter().any(|c| c.eq_ignore_ascii_case("year")),
        "numeric facet column `year` must not be melted: {melted_cols:?}"
    );
    let change2 = outcome2.change().expect("writes").clone();
    assert!(doc2.keep_change(0, 0, &outcome2.id, &outcome2.label, &change2, &table2));
    assert!(
        doc2.composed.mark_faults.is_empty(),
        "faceted unpivoted chart must draw with no mark faults: {:?}",
        doc2.composed.mark_faults
    );
}

/// On a bar chart carrying a listed `xDomain` (and `colorDomain`) for the old
/// category column, "Top five and the rest as Other" clears those domains so
/// `Other` gets a band on the x axis and is drawn; one undo restores them.
#[test]
fn top_five_other_clears_listed_domains_and_draws_other_bar() {
    let listed = "\
data:
  cats: \"SELECT category, amount FROM (VALUES \
    ('alpha', 100), ('beta', 90), ('gamma', 80), ('delta', 70), \
    ('epsilon', 60), ('zeta', 20), ('eta', 10), ('theta', 5)\
  ) t(category, amount)\"
plot:
  - mark: barY
    data: { from: cats }
    x: category
    y: { sum: amount }
    fill: category
xDomain: [alpha, beta, gamma, delta, epsilon, zeta, eta, theta]
colorDomain: [alpha, beta, gamma, delta, epsilon, zeta, eta, theta]
width: 480
height: 300
";
    let mut live = LiveDashboard::load_str(listed, None).expect("loads");
    let composed = live.present().expect("draws");
    let mut doc = ChartDoc::headless(composed);
    doc.attach_live(live);
    let table = doc.layer_table_profiles("cats").expect("profiled").to_vec();
    let spec = doc.live_spec().expect("live").clone();
    let hero = &doc.composed.plots[0];
    let path = ComponentPath(hero.path.clone());
    let plot = brightfield_spec::edit::plot_at_path(&spec, &path.0).expect("plot");
    let channels = ShelfChannels::of_plot(plot).expect("channels");
    let settings = ChannelSettings::of_plot_drawn(&spec, plot, &path.0, &channels, &hero.scales)
        .with_mark_layer(plot, 0, &hero.scales);
    let empty = BTreeSet::new();
    let outcome = every_outcome(&Facts {
        spec: &spec,
        path: &path,
        layer: 0,
        channels: &channels,
        settings: &settings,
        table: &table,
        protocol_table: None,
        taken_steps: &empty,
        protocol_tables: None,
    })
    .into_iter()
    .find(|o| o.id == "top-five-other")
    .expect("top-five-other offered");
    let change = outcome.change().expect("writes").clone();
    assert!(doc.keep_change(0, 0, &outcome.id, &outcome.label, &change, &table));

    let after = doc.live_spec().expect("live");
    let after_plot = brightfield_spec::edit::plot_at_path(after, &path.0).expect("plot");
    assert!(
        !after_plot.attributes.contains_key("xDomain"),
        "listed xDomain for old category column must be removed"
    );
    assert!(
        !after_plot.attributes.contains_key("colorDomain"),
        "listed colorDomain for old category column must be removed"
    );
    let Some(brightfield_render::scale::Scale::Band { categories, .. }) = doc.composed.plots[0]
        .scales
        .get(brightfield_render::channel::Channel::X)
    else {
        panic!("expected Band scale on X after top-five-other");
    };
    assert!(
        categories.iter().any(|c| c == "Other"),
        "Other bar must be present on the drawn x band scale: {categories:?}"
    );
    assert_eq!(
        categories.len(),
        6,
        "top 5 + Other = 6 bands: {categories:?}"
    );
    assert!(
        doc.composed.mark_faults.is_empty(),
        "top-five-other with cleared domains must draw with no mark faults: {:?}",
        doc.composed.mark_faults
    );

    // One undo restores both domains together with the original column.
    assert!(doc.undo_shelf_edit().is_some());
    let undone = doc.live_spec().expect("live");
    let undone_plot = brightfield_spec::edit::plot_at_path(undone, &path.0).expect("plot");
    assert!(undone_plot.attributes.contains_key("xDomain"));
    assert!(undone_plot.attributes.contains_key("colorDomain"));
}

/// A horizontal bar chart (`barX`) summarising `x` (`x: { sum: price }`) over
/// a numeric `y` band does not offer `unpivot-columns`, since `lineY` cannot
/// summarise `x`.
#[test]
fn bar_x_summarising_x_offers_no_unpivot_columns() {
    let horiz = "\
data:
  sales: \"SELECT 2024 AS year, 10.0 AS price, 20.0 AS quantity UNION ALL SELECT 2025, 15.0, 25.0\"
plot:
  - mark: barX
    data: { from: sales }
    x: { sum: price }
    y: year
width: 480
height: 300
";
    let mut live = LiveDashboard::load_str(horiz, None).expect("loads");
    let composed = live.present().expect("draws");
    let mut doc = ChartDoc::headless(composed);
    doc.attach_live(live);
    let table = doc
        .layer_table_profiles("sales")
        .expect("profiled")
        .to_vec();
    let spec = doc.live_spec().expect("live").clone();
    let hero = &doc.composed.plots[0];
    let path = ComponentPath(hero.path.clone());
    let plot = brightfield_spec::edit::plot_at_path(&spec, &path.0).expect("plot");
    let channels = ShelfChannels::of_plot(plot).expect("channels");
    let settings = ChannelSettings::of_plot_drawn(&spec, plot, &path.0, &channels, &hero.scales)
        .with_mark_layer(plot, 0, &hero.scales);
    let empty = BTreeSet::new();
    let offered = every_outcome(&Facts {
        spec: &spec,
        path: &path,
        layer: 0,
        channels: &channels,
        settings: &settings,
        table: &table,
        protocol_table: None,
        taken_steps: &empty,
        protocol_tables: None,
    });
    assert!(
        offered.iter().all(|o| o.id != "unpivot-columns"),
        "barX summarising x must not offer unpivot-columns: {:?}",
        offered.iter().map(|o| &o.id).collect::<Vec<_>>()
    );
}
