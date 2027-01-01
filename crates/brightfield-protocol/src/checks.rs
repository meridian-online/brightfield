//! A run's checks and measures, read for the window: how each check fared,
//! which checks and measures belong to a table, and how each measure moved
//! since an earlier run.
//!
//! arc records them in the run record (`contract_version` `b5/1`): a check
//! step's entry carries a [`CheckSection`], and a measure step's entry, like
//! a table-producing step's, carries a [`MeasureSection`](crate::contract::MeasureSection). A check or
//! measure step makes no table, so the window finds the table it is about
//! through the step's reads ([`StepView::reads`]) and draws it beside the
//! step that made that table.
//!
//! Framework-free: pure data, so the headless tests read the same answers the
//! window draws.

use std::collections::BTreeMap;

use crate::contract::{CheckSection, Outcome, StepKind};
use crate::contract_graph::{ContractView, StepView};
use crate::graph::{AssetGraph, AssetId, StepId};

/// How one check fared, as arc counts it in the run's summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckOutcome {
    /// The query returned no rows.
    Passed,
    /// A `warn` check's query returned rows; the run carried on.
    Warned,
    /// An `error` check's query returned rows; the run stopped.
    Failed,
    /// The query did not run (a missing table, a type error). arc counts this
    /// as failed whatever the severity, since a broken check is a broken
    /// Protocol.
    DidNotRun,
}

impl CheckOutcome {
    /// The outcome of the check `section` records.
    #[must_use]
    pub fn of(section: &CheckSection) -> Self {
        if section.error.is_some() {
            Self::DidNotRun
        } else if section.success {
            Self::Passed
        } else if section.severity == "warn" {
            Self::Warned
        } else {
            Self::Failed
        }
    }

    /// The word the window uses for it.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Warned => "warned",
            Self::Failed => "failed",
            Self::DidNotRun => "did not run",
        }
    }

    /// Whether the check found something the analyst should read.
    #[must_use]
    pub const fn flagged(self) -> bool {
        !matches!(self, Self::Passed)
    }
}

/// One line saying how the check fared: `passed`, `warned, 3 rows`,
/// `failed, 1 row` or `did not run`, the words `arc run` ends with.
#[must_use]
pub fn outcome_line(section: &CheckSection) -> String {
    let outcome = CheckOutcome::of(section);
    match outcome {
        CheckOutcome::Warned | CheckOutcome::Failed => {
            let n = section.rows_returned;
            let rows = if n == 1 { "row" } else { "rows" };
            format!("{}, {} {rows}", outcome.word(), group_digits(n))
        }
        CheckOutcome::Passed | CheckOutcome::DidNotRun => outcome.word().to_string(),
    }
}

/// The check steps that read the asset `id`, in run order, each with what the
/// run recorded. A check the run never reached has no section and is left
/// out, since there is nothing to say about it yet.
#[must_use]
pub fn checks_reading<'a>(
    graph: &AssetGraph,
    steps: &'a BTreeMap<StepId, StepView>,
    id: &AssetId,
) -> Vec<&'a CheckSection> {
    let mut found: Vec<(usize, &CheckSection)> = steps
        .values()
        .filter(|s| s.kind == StepKind::Check && s.reads.contains(id))
        .filter_map(|s| {
            let section = s.check.as_ref()?;
            Some((run_order(graph, &s.name), section))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    found.into_iter().map(|(_, c)| c).collect()
}

/// One measure the window draws: its name, this run's value and the value
/// the comparison run recorded.
#[derive(Debug, Clone, PartialEq)]
pub struct MeasureMove {
    /// The measure's name as arc records it: `<step>.<column>`, or
    /// `table:<t>.row_count` and `table:<t>.bytes` for a table's own.
    pub name: String,
    /// This run's value; `None` for SQL `NULL`.
    pub value: Option<f64>,
    /// The comparison run's value: `None` when no earlier run of the same
    /// parameters recorded this measure, `Some(None)` when it recorded `NULL`.
    pub previous: Option<Option<f64>>,
}

impl MeasureMove {
    /// This run's value as text: a whole number with its thousands grouped,
    /// a fraction to at most four decimal places, `NULL` for SQL `NULL`.
    #[must_use]
    pub fn value_text(&self) -> String {
        number_text(self.value)
    }

    /// How the value moved since the comparison run: `+12 (+1.0%)`, `−3`,
    /// `no change`, `was NULL`, or `no earlier run` when there is nothing to
    /// compare with.
    #[must_use]
    pub fn change_text(&self) -> String {
        let Some(previous) = self.previous else {
            return "no earlier run".to_string();
        };
        let (Some(now), Some(before)) = (self.value, previous) else {
            return if self.value == previous {
                "no change".to_string()
            } else {
                format!("was {}", number_text(previous))
            };
        };
        let delta = now - before;
        if delta == 0.0 {
            return "no change".to_string();
        }
        let sign = if delta > 0.0 { "+" } else { "\u{2212}" };
        let magnitude = number_text(Some(delta.abs()));
        if before == 0.0 {
            format!("{sign}{magnitude}")
        } else {
            let percent = (delta / before.abs()) * 100.0;
            format!("{sign}{magnitude} ({sign}{:.1}%)", percent.abs())
        }
    }
}

/// The measures the window draws beside the asset `id`: the table's own
/// (`table:<label>.…`) from the step that made it, then each measure step's
/// values where that step reads the table, in run order. `previous` is
/// [`previous_measures`]' answer, from which each measure's earlier value is
/// taken.
#[must_use]
pub fn measures_of(
    graph: &AssetGraph,
    steps: &BTreeMap<StepId, StepView>,
    previous: &BTreeMap<String, Option<f64>>,
    id: &AssetId,
) -> Vec<MeasureMove> {
    let Some(node) = graph.nodes.get(id) else {
        return Vec::new();
    };
    let to_move = |(name, value): &(String, Option<f64>)| MeasureMove {
        name: name.clone(),
        value: *value,
        previous: previous.get(name).copied(),
    };
    let own_prefix = format!("table:{}.", node.label);
    let mut moves: Vec<MeasureMove> = node
        .step
        .as_ref()
        .and_then(|s| steps.get(s))
        .and_then(|s| s.measure.as_ref())
        .map(|m| {
            m.values
                .iter()
                .filter(|(name, _)| name.starts_with(&own_prefix))
                .map(to_move)
                .collect()
        })
        .unwrap_or_default();
    let mut measuring: Vec<&StepView> = steps
        .values()
        .filter(|s| s.kind == StepKind::Measure && s.reads.contains(id))
        .collect();
    measuring.sort_by_key(|s| (run_order(graph, &s.name), s.name.clone()));
    for step in measuring {
        if let Some(m) = &step.measure {
            moves.extend(m.values.iter().map(to_move));
        }
    }
    moves
}

/// How many earlier runs arc's `measure_history` keeps by default
/// (`measure_history: { runs: 30 }`): the runs [`previous_measures`] looks
/// through before it stops.
pub const HISTORY_RUNS: usize = 30;

/// Each measure's value in the run the record `latest` is compared with: for
/// every measure `latest` recorded, the value from the newest of `earlier`
/// that recorded it, where that run succeeded and ran with the same
/// parameters. This is the run arc's own `measure_history` would give a
/// comparison check as `last(value ORDER BY run_at)`, read from the records
/// arc keeps in `build/.arcform/runs/`.
///
/// `earlier` is the records older than `latest`, newest first: the rest of
/// the newest-first list the shell found `latest` in, so a record newer than
/// the one taken on is never its baseline, as no later run is in arc's
/// history. Like arc's default window it looks through at most
/// [`HISTORY_RUNS`] runs that qualify and recorded measures. A parameter
/// value arc recorded redacted matches any value, as arc's history does,
/// since the record no longer says what it was.
#[must_use]
pub fn previous_measures(
    latest: &ContractView,
    earlier: impl IntoIterator<Item = ContractView>,
) -> BTreeMap<String, Option<f64>> {
    let wanted: Vec<&String> = latest
        .steps
        .values()
        .filter_map(|s| s.measure.as_ref())
        .flat_map(|m| m.values.iter().map(|(name, _)| name))
        .collect();
    let mut found: BTreeMap<String, Option<f64>> = BTreeMap::new();
    if wanted.is_empty() {
        return found;
    }
    let mut looked = 0;
    for run in earlier {
        if run.run.run_id == latest.run.run_id
            || run.run.outcome != Outcome::Success
            || !params_match(&latest.run.params, &run.run.params)
        {
            continue;
        }
        let mut measured = false;
        for (name, value) in run
            .steps
            .values()
            .filter_map(|s| s.measure.as_ref())
            .flat_map(|m| m.values.iter())
        {
            measured = true;
            if wanted.contains(&name) && !found.contains_key(name) {
                found.insert(name.clone(), *value);
            }
        }
        if measured {
            looked += 1;
        }
        if found.len() == wanted.len() || looked >= HISTORY_RUNS {
            break;
        }
    }
    found
}

/// The values arc writes in place of a parameter it would not record: a
/// secret-looking key's, and a dotenv value's in the published copy.
const REDACTED: [&str; 2] = ["\"***REDACTED***\"", "\"[redacted]\""];

/// Whether `recorded`, a parameter's value in a run's record as JSON text, is
/// arc's stand-in for one it would not record.
#[must_use]
pub fn is_redacted(recorded: &str) -> bool {
    REDACTED.contains(&recorded)
}

/// Whether two runs' parameters are the same keys with the same values, a
/// redacted value matching any.
fn params_match(a: &[(String, String)], b: &[(String, String)]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|((ka, va), (kb, vb))| {
            ka == kb && (va == vb || is_redacted(va) || is_redacted(vb))
        })
}

/// The step's position in the run, for ordering; last when the graph has no
/// seam for it.
fn run_order(graph: &AssetGraph, step: &StepId) -> usize {
    graph.seams.get(step).map_or(usize::MAX, |seam| seam.index)
}

/// A measure's number as the window writes it.
fn number_text(value: Option<f64>) -> String {
    let Some(v) = value else {
        return "NULL".to_string();
    };
    if v.fract() == 0.0 && v.abs() < 1e15 {
        // Whole and well inside an i64, so the cast is exact.
        let whole = v as i64;
        let grouped = group_digits(whole.unsigned_abs());
        if whole < 0 {
            format!("\u{2212}{grouped}")
        } else {
            grouped
        }
    } else {
        let text = format!("{v:.4}");
        let text = text.trim_end_matches('0').trim_end_matches('.');
        text.replace('-', "\u{2212}")
    }
}

/// `n` with its thousands separated by commas.
fn group_digits(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(success: bool, severity: &str, rows: u64, error: Option<&str>) -> CheckSection {
        CheckSection {
            name: "unique".into(),
            risk: "a duplicated code publishes two meanings for one key".into(),
            severity: severity.into(),
            success,
            rows_returned: rows,
            sample: Vec::new(),
            sample_columns: Vec::new(),
            error: error.map(str::to_string),
        }
    }

    /// Each outcome is counted as arc counts it: a check that did not run is
    /// not a warning even when its severity is `warn`.
    #[test]
    fn a_check_reads_as_arc_counts_it() {
        assert_eq!(
            CheckOutcome::of(&check(true, "error", 0, None)),
            CheckOutcome::Passed
        );
        assert_eq!(
            CheckOutcome::of(&check(false, "warn", 3, None)),
            CheckOutcome::Warned
        );
        assert_eq!(
            CheckOutcome::of(&check(false, "error", 1, None)),
            CheckOutcome::Failed
        );
        assert_eq!(
            CheckOutcome::of(&check(false, "warn", 0, Some("no table"))),
            CheckOutcome::DidNotRun
        );
        assert_eq!(
            outcome_line(&check(false, "warn", 1234, None)),
            "warned, 1,234 rows"
        );
        assert_eq!(
            outcome_line(&check(false, "error", 1, None)),
            "failed, 1 row"
        );
        assert_eq!(outcome_line(&check(true, "error", 0, None)), "passed");
    }

    /// A move says how far and which way, and says so when there is nothing
    /// to compare with.
    #[test]
    fn a_measure_says_how_it_moved() {
        let m = |value, previous| MeasureMove {
            name: "size.codes".into(),
            value,
            previous,
        };
        assert_eq!(
            m(Some(1012.0), Some(Some(1000.0))).change_text(),
            "+12 (+1.2%)"
        );
        assert_eq!(
            m(Some(997.0), Some(Some(1000.0))).change_text(),
            "\u{2212}3 (\u{2212}0.3%)"
        );
        assert_eq!(m(Some(5.0), Some(Some(5.0))).change_text(), "no change");
        assert_eq!(m(Some(5.0), Some(Some(0.0))).change_text(), "+5");
        assert_eq!(m(Some(5.0), None).change_text(), "no earlier run");
        assert_eq!(m(Some(5.0), Some(None)).change_text(), "was NULL");
        assert_eq!(m(None, Some(None)).change_text(), "no change");
        assert_eq!(m(Some(1_234_567.0), None).value_text(), "1,234,567");
        assert_eq!(m(Some(0.25), None).value_text(), "0.25");
        assert_eq!(m(None, None).value_text(), "NULL");
    }

    /// A run record of one measure step, `size`, that recorded `codes`.
    fn record(run_id: &str, outcome: &str, year: &str, codes: f64) -> ContractView {
        let json = format!(
            r#"{{
              "contract_version": "b5/1",
              "run": {{ "run_id": "{run_id}", "protocol": {{ "name": "p" }}, "outcome": "{outcome}",
                       "params": [{{ "key": "year", "value": "{year}" }}] }},
              "assets": [],
              "steps": [{{ "name": "size", "kind": "measure", "status": {{ "state": "success" }},
                          "measure": {{ "values": {{ "size.codes": {codes} }} }} }}]
            }}"#
        );
        crate::build_contract_view(&crate::parse_contract(json.as_bytes()).expect("parses"))
    }

    /// The baseline is the newest earlier run that succeeded with the same
    /// parameters: a failed run and a run for another year are passed over,
    /// and the record itself is never its own baseline.
    #[test]
    fn a_measure_is_compared_with_the_newest_like_run() {
        let latest = record("r4", "error", "2024", 12.0);
        let earlier = vec![
            record("r4", "error", "2024", 12.0),
            record("r3", "error", "2024", 11.0),
            record("r2", "success", "2025", 99.0),
            record("r1", "success", "2024", 10.0),
            record("r0", "success", "2024", 9.0),
        ];
        let previous = previous_measures(&latest, earlier);
        assert_eq!(previous.get("size.codes"), Some(&Some(10.0)));
        assert!(previous_measures(&latest, Vec::new()).is_empty());
    }

    /// Past arc's default window of runs, no baseline is taken.
    #[test]
    fn the_comparison_looks_no_further_than_arcs_window() {
        let latest = record("new", "success", "2024", 1.0);
        let mut earlier: Vec<ContractView> = (0..HISTORY_RUNS)
            .map(|i| record(&format!("other-{i}"), "success", "2024", 1.0))
            .collect();
        // Each of the window's runs measured something else.
        for run in &mut earlier {
            for step in run.steps.values_mut() {
                if let Some(m) = &mut step.measure {
                    m.values[0].0 = "size.other".into();
                }
            }
        }
        earlier.push(record("old", "success", "2024", 7.0));
        assert!(previous_measures(&latest, earlier).is_empty());
    }

    /// A redacted value matches any value; a different value or key does not.
    #[test]
    fn parameters_match_as_arcs_history_matches_them() {
        let p = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect()
        };
        assert!(params_match(
            &p(&[("year", "2024")]),
            &p(&[("year", "2024")])
        ));
        assert!(!params_match(
            &p(&[("year", "2024")]),
            &p(&[("year", "2025")])
        ));
        assert!(!params_match(&p(&[("year", "2024")]), &p(&[])));
        assert!(params_match(
            &p(&[("token", "\"***REDACTED***\"")]),
            &p(&[("token", "\"abc\"")])
        ));
    }
}
