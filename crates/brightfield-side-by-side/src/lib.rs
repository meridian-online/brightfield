//! Runs each of Mosaic's published examples in Brightfield and compares the
//! marks, scales and selections with what Mosaic made of the same spec and data.
//!
//! Mosaic's side was captured once by `scripts/mosaic-capture` and is read from
//! `crates/brightfield-conformance/vendor/mosaic-output/`. Brightfield's side is
//! the product's own load path. `docs/mosaic-side-by-side.md` says what is
//! compared and how a difference is recorded.

use std::collections::{BTreeSet, HashMap};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use brightfield_conformance::layer::{AstRoundTripCheck, SqlEquivalenceCheck};
use brightfield_conformance::{
    ConformanceLayer, CorpusEntry, DeviationRegistry, LayerCheck, LayerOutcome,
};
use brightfield_spec::{parse_spec, Format, Spec};

pub mod act;
pub mod compare;
pub mod encode;
pub mod load;
pub mod output;
pub mod record;

use compare::Difference;
use load::NotOpened;

/// How many examples run at once.
const WORKERS: usize = 4;

/// What running one example in Brightfield gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Compared {
    /// The two sides were compared, and differ in these ways.
    Found(Vec<Difference>),
    /// The example needs a DuckDB extension that was not asked for or could not
    /// be fetched.
    NotCompared(&'static str),
    /// The comparison itself broke.
    Broken(String),
}

/// Run one example and compare it with Mosaic's output. Without `extensions` an
/// example that needs a downloaded one is left out even where the download would
/// work, so the pull request gate says the same with a network and without.
#[must_use]
pub fn compare(name: &str, extensions: bool) -> Compared {
    let ran = catch_unwind(AssertUnwindSafe(|| {
        let mosaic = output::read(&load::mosaic_output().join(format!("{name}.json")))?;
        let source = load::source(name)?;
        if extensions {
            return against(&source, &mosaic);
        }
        if let Some(e) = load::needs(&source) {
            return Ok(Compared::NotCompared(e));
        }
        match against(&source, &mosaic)? {
            Compared::NotCompared(e) => Err(format!(
                "needs DuckDB's {e} extension, which no `type` in its data says"
            )),
            compared => Ok(compared),
        }
    }));
    match ran {
        Ok(Ok(c)) => c,
        Ok(Err(e)) => Compared::Broken(e),
        Err(_) => Compared::Broken("panicked".to_string()),
    }
}

/// Run a spec's text and compare it with `mosaic`.
///
/// # Errors
///
/// When the example cannot be put back after an action.
pub fn against(source: &str, mosaic: &output::Output) -> Result<Compared, String> {
    let refused = |why: String| {
        let mut out = vec![Difference::new(
            3,
            "example",
            "drawn",
            format!("not drawn: {why}"),
        )];
        let actions = mosaic
            .actions
            .iter()
            .filter(|a| a.left_out.is_none())
            .count();
        if actions > 0 {
            out.push(Difference::new(
                4,
                "example",
                format!("{actions} actions"),
                "not drawn",
            ));
        }
        Compared::Found(out)
    };
    let warnings = parse_spec(source, Format::Yaml)
        .map(|p| p.warnings)
        .unwrap_or_default();
    let mut dash = match load::open(source) {
        Ok(d) => d,
        Err(NotOpened::Extension(e)) => return Ok(Compared::NotCompared(e)),
        Err(NotOpened::Refused(why)) => return Ok(refused(why)),
    };
    let composed = match dash.present() {
        Ok(c) => c,
        // An example with nothing to draw composes no page. What it holds is
        // compared all the same.
        Err(why) if mosaic.plots.iter().any(|p| !p.marks.is_empty()) => {
            return Ok(
                load::missing_extension(&why).map_or_else(|| refused(why), Compared::NotCompared)
            );
        }
        Err(_) => {
            let mut out = Vec::new();
            compare::without_a_page(mosaic, &mut out);
            return Ok(Compared::Found(out));
        }
    };
    if let Some(e) = composed
        .mark_faults
        .iter()
        .find_map(|f| load::missing_extension(&f.message))
    {
        return Ok(Compared::NotCompared(e));
    }
    let mut found = compare::encoding(&mut dash, &composed, &warnings, mosaic);
    found.extend(act::interactions(&mut dash, &composed, mosaic)?);
    Ok(Compared::Found(found))
}

/// What Brightfield encodes for one example, for a person reading a difference.
///
/// # Errors
///
/// When the example does not open or compose.
pub fn show(name: &str) -> Result<String, String> {
    use std::fmt::Write as _;
    let mut dash = load::open(&load::source(name)?).map_err(|e| format!("{e:?}"))?;
    let composed = dash.present()?;
    let mut out = String::new();
    for (path, marks) in encode::marks_by_plot(dash.spec()) {
        let _ = writeln!(out, "{path}");
        if let Some(plot) = composed.plots.iter().find(|p| p.path == path) {
            for (name, scale) in encode::scales(plot) {
                let _ = writeln!(out, "  {name} scale: {} {:?}", scale.kind, scale.domain);
            }
        }
        for index in marks {
            let m = encode::mark(&mut dash, &composed, index);
            let _ = writeln!(
                out,
                "  {}: {} rows, returns {:?}",
                m.kind, m.rows, m.returned
            );
            if let Some(why) = &m.not_drawn {
                let _ = writeln!(out, "    not drawn: {why}");
            }
            for (channel, value) in &m.constants {
                let _ = writeln!(out, "    {channel} = {}", output::text(value));
            }
            for (channel, values) in &m.columns {
                let _ = writeln!(out, "    {channel}: {}", output::describe(values));
            }
            if let Some(counts) = &m.counts {
                let _ = writeln!(out, "    counts: {}", output::describe(counts));
            }
        }
    }
    Ok(out)
}

/// Run several examples, a few at a time.
#[must_use]
pub fn compare_all(names: &[String], extensions: bool) -> HashMap<String, Compared> {
    let next = AtomicUsize::new(0);
    let done = Mutex::new(HashMap::new());
    std::thread::scope(|s| {
        for _ in 0..WORKERS.min(names.len()) {
            s.spawn(|| {
                while let Some(name) = names.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let compared = compare(name, extensions);
                    if let Ok(mut done) = done.lock() {
                        done.insert(name.clone(), compared);
                    }
                }
            });
        }
    });
    done.into_inner().unwrap_or_default()
}

/// The comparison as one of the conformance runner's layers.
pub struct SideBySide {
    layer: ConformanceLayer,
    compared: Arc<HashMap<String, Compared>>,
    causes: BTreeSet<String>,
    /// The examples Mosaic's output holds an action for.
    interactive: BTreeSet<String>,
    records: PathBuf,
}

impl LayerCheck for SideBySide {
    fn layer(&self) -> ConformanceLayer {
        self.layer
    }

    fn run(
        &self,
        _spec: &Spec,
        fixture: &CorpusEntry,
        _registry: &DeviationRegistry,
    ) -> LayerOutcome {
        let fail = |details: String| LayerOutcome::Fail { details };
        match self.compared.get(&fixture.name) {
            None => fail("no published example has this name".to_string()),
            Some(Compared::Broken(e)) => fail(e.clone()),
            Some(Compared::NotCompared("spatial")) => LayerOutcome::Pending {
                reason: "not compared: it needs DuckDB's spatial extension, which the nightly fetches",
            },
            Some(Compared::NotCompared(_)) => LayerOutcome::Pending {
                reason: "not compared: it needs DuckDB's datasketches extension, which the nightly fetches",
            },
            Some(Compared::Found(found))
                if self.layer == ConformanceLayer::InteractionEquivalence
                    && !found.iter().any(|d| d.layer == 4)
                    && !self.interactive.contains(&fixture.name) =>
            {
                LayerOutcome::Pending {
                    reason: "the example has no interaction to compare",
                }
            }
            Some(Compared::Found(found)) => match record::read(&self.records, &fixture.name) {
                Err(e) => fail(e),
                Ok(recorded) => {
                    let wrong =
                        record::problems(self.layer.as_u8(), found, &recorded, &self.causes);
                    if wrong.is_empty() {
                        LayerOutcome::Pass
                    } else {
                        fail(wrong.join("\n    "))
                    }
                }
            },
        }
    }
}

/// All four layers' checks, layers 3 and 4 over the examples already compared.
///
/// # Errors
///
/// When the list of gaps cannot be read.
pub fn layer_checks(
    compared: HashMap<String, Compared>,
    deviations: &DeviationRegistry,
) -> Result<Vec<Box<dyn LayerCheck>>, String> {
    let records = load::mosaic_differences();
    let causes = record::causes(&records, deviations)?;
    let mut interactive = BTreeSet::new();
    for name in compared.keys() {
        let mosaic = output::read(&load::mosaic_output().join(format!("{name}.json")))?;
        if mosaic.actions.iter().any(|a| a.left_out.is_none()) {
            interactive.insert(name.clone());
        }
    }
    let compared = Arc::new(compared);
    let side = |layer| SideBySide {
        layer,
        compared: Arc::clone(&compared),
        causes: causes.clone(),
        interactive: interactive.clone(),
        records: records.clone(),
    };
    Ok(vec![
        Box::new(AstRoundTripCheck),
        Box::new(SqlEquivalenceCheck),
        Box::new(side(ConformanceLayer::EncodingEquivalence)),
        Box::new(side(ConformanceLayer::InteractionEquivalence)),
    ])
}
