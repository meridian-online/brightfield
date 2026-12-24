//! `conformance` binary: runs the four conformance layers over a corpus.
//!
//! Layers 3 and 4 run each published Mosaic example in Brightfield and compare
//! it with what Mosaic made of it (`docs/mosaic-side-by-side.md`).
//!
//! Args:
//!   --layers CSV   layer numbers in 1..=4; default 1,2,3,4
//!   --corpus KIND  `curated` | `observed`; default `curated`
//!   --with-extensions  compare the examples whose data needs a DuckDB extension
//!                  from the network too, as the nightly does
//!   --require-all  the same, and fail when an example was not compared
//!   --show NAME    print what Brightfield encodes for one example, and stop
//!   --record       write the differences found, leaving a new one's cause empty;
//!                  it fetches the extensions too
//!
//! Exit code: non-zero when a cell fails.

use std::convert::TryFrom;
use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use brightfield_conformance::{
    curated_entries, load_deviations, observed_entries, run_conformance_with, ConformanceLayer,
    Corpus, DeviationRegistry, LayerOutcome,
};
use brightfield_side_by_side::{compare_all, layer_checks, load, record, show, Compared};

struct Args {
    layers: Vec<ConformanceLayer>,
    corpus: Corpus,
    extensions: bool,
    require_all: bool,
    record: bool,
    show: Option<String>,
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(v) => v,
        Err(msg) => {
            eprintln!("error: {msg}");
            eprintln!("usage: conformance [--layers 1,2,3,4] [--corpus curated|observed] [--with-extensions] [--require-all] [--record] [--show NAME]");
            return ExitCode::from(2);
        }
    };
    match run(&args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(1)
        }
    }
}

fn run(args: &Args) -> Result<bool, String> {
    if let Some(name) = &args.show {
        println!("{}", show(name)?);
        return Ok(true);
    }
    let registry_path = PathBuf::from("deviations.yaml");
    let registry = if registry_path.exists() {
        load_deviations(&registry_path)
            .map_err(|e| format!("failed to load {registry_path:?}: {e}"))?
    } else {
        DeviationRegistry::default()
    };
    let side_by_side = args.layers.iter().any(|l| l.as_u8() >= 3);
    let entries = match args.corpus {
        Corpus::Curated => curated_entries().map_err(|e| e.to_string())?,
        Corpus::Observed => observed_entries(),
    };
    let names: Vec<String> = entries.into_iter().map(|e| e.name).collect();
    let compared = if side_by_side {
        compare_all(&names, args.extensions || args.require_all || args.record)
    } else {
        Default::default()
    };
    if args.record {
        let dir = load::mosaic_differences();
        for name in &names {
            if let Some(Compared::Found(found)) = compared.get(name) {
                record::write(&dir, name, found, &record::read(&dir, name)?)?;
            }
        }
    }
    let mut missed: Vec<&String> = compared
        .iter()
        .filter(|(_, c)| matches!(c, Compared::NotCompared(_)))
        .map(|(n, _)| n)
        .collect();
    missed.sort();
    let checks = layer_checks(compared.clone(), &registry)?;
    let report = run_conformance_with(args.corpus, &args.layers, &registry, &checks);
    for rec in &report.records {
        println!(
            "{}\tlayer {}\t{}",
            rec.spec_name,
            rec.layer.as_u8(),
            outcome_tag(&rec.outcome)
        );
    }
    // Per-layer cell counts: the roll-up alone cannot say which layer is
    // carrying the greens.
    for cells in report.per_layer() {
        let c = cells.summary;
        println!(
            "LAYER {}: cells={} passed={} failed={} suppressed={} pending={}\t{}",
            cells.layer.as_u8(),
            c.cells(),
            c.passed,
            c.failed,
            c.suppressed,
            c.pending,
            cells.layer.display_name(),
        );
    }
    let s = report.summary;
    println!(
        "SUMMARY: cells={} passed={} failed={} suppressed={} pending={}",
        s.cells(),
        s.passed,
        s.failed,
        s.suppressed,
        s.pending
    );
    if !missed.is_empty() {
        println!("not compared: {missed:?}");
        if args.require_all {
            return Ok(false);
        }
    }
    Ok(report.is_green())
}

fn outcome_tag(o: &LayerOutcome) -> String {
    match o {
        LayerOutcome::Pass => "pass".to_string(),
        LayerOutcome::Fail { details } => format!("FAIL: {details}"),
        LayerOutcome::Suppressed { deviation_id } => {
            format!("suppressed({deviation_id})")
        }
        LayerOutcome::Pending { reason } => format!("pending: {reason}"),
    }
}

fn parse_args() -> Result<Args, String> {
    let mut layers_csv = "1,2,3,4".to_string();
    let mut out = Args {
        layers: Vec::new(),
        corpus: Corpus::Curated,
        extensions: false,
        require_all: false,
        record: false,
        show: None,
    };
    let mut it = env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--layers" => layers_csv = it.next().ok_or("--layers needs a value")?,
            "--corpus" => {
                out.corpus = match it.next().ok_or("--corpus needs a value")?.as_str() {
                    "curated" => Corpus::Curated,
                    "observed" => Corpus::Observed,
                    other => return Err(format!("--corpus: unknown kind {other}")),
                };
            }
            "--with-extensions" => out.extensions = true,
            "--require-all" => out.require_all = true,
            "--record" => out.record = true,
            "--show" => out.show = Some(it.next().ok_or("--show needs a name")?),
            "-h" | "--help" => return Err("help".to_string()),
            other => return Err(format!("unrecognised arg: {other}")),
        }
    }
    for tok in layers_csv
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        let n: u8 = tok
            .parse()
            .map_err(|_| format!("--layers: not a number: {tok}"))?;
        out.layers.push(
            ConformanceLayer::try_from(n)
                .map_err(|_| format!("--layers: out of range 1..=4: {n}"))?,
        );
    }
    if out.layers.is_empty() {
        return Err("--layers: empty list".to_string());
    }
    Ok(out)
}
