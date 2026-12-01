//! An operator step's values, read from `arc step describe` through the child
//! runner, and the revision-scoped cache that drops stale in-flight answers.
//!
//! The runner is the `brightfield-shell` binary cargo built for this suite,
//! which becomes `arc` under the runner variable, so every answer here comes
//! from arc at the pinned rev rather than a mock shaped like it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use brightfield_shell::operation::{self, DescriptionState, Range, StepDescriptions, StepValues};
use brightfield_shell::run::Runner;

fn runner() -> Runner {
    Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))
}

/// A directory of this test's own, removed when the test ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir = std::env::temp_dir().join(format!(
            "bf-step-values-{name}-{nanos}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Copy a fixture directory under `tests/data/` into a fresh temporary folder.
fn copy_fixture(fixture: &str, name: &str) -> TempDir {
    fn copy_tree(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).expect("destination directory");
        for entry in std::fs::read_dir(from).expect("fixture directory reads") {
            let entry = entry.expect("fixture entry");
            let dest = to.join(entry.file_name());
            if entry.file_type().expect("file type").is_dir() {
                copy_tree(&entry.path(), &dest);
            } else {
                std::fs::copy(entry.path(), &dest).expect("fixture file copies");
            }
        }
    }

    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(fixture);
    let dir = TempDir::new(name);
    copy_tree(&source, dir.path());
    dir
}

fn poll_step(
    cache: &mut StepDescriptions,
    runner: &Runner,
    dir: &Path,
    step: &str,
    revision: u64,
) -> Result<StepValues, String> {
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        match cache.get(runner, dir, step, revision) {
            DescriptionState::Ready(v) => return Ok(v.clone()),
            DescriptionState::Failed(e) => return Err(e.to_string()),
            DescriptionState::Pending => {
                assert!(Instant::now() < until, "still pending for {step}");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

#[test]
fn the_runner_answers_for_the_fixture() {
    let dir = copy_fixture("umap-step", "fixture");
    let described = operation::describe_step(&runner(), dir.path(), "project")
        .expect("arc describes the project step");

    assert_eq!(described.step, "project");
    assert_eq!(described.operator, "umap_project");
    assert!(!described.summary.is_empty());

    let keys: Vec<&str> = described.values.iter().map(|v| v.key.as_str()).collect();
    assert_eq!(keys, ["neighbors", "min_dist", "metric"]);

    let neighbors = &described.values[0];
    assert_eq!(neighbors.set, None);
    assert_eq!(neighbors.in_force, Some(serde_json::json!(15)));
    assert_eq!(
        neighbors.range,
        Some(Range {
            lower: 2.0,
            upper: None,
            upper_exclusive: false,
        })
    );
    assert_eq!(
        neighbors.ends,
        Some(("local".to_string(), "global".to_string()))
    );
    assert!(neighbors.more.is_some(), "neighbors has a long description");
    let bound = neighbors
        .bound
        .as_ref()
        .expect("neighbors carries a data bound");
    assert_eq!(bound.at_most, Some(47));
    assert_eq!(bound.rows, Some(48));
    assert_eq!(bound.path, "build/in.parquet");
    assert_eq!(bound.writer.as_deref(), Some("write_input"));
    assert_eq!(bound.reason, None);
    assert_eq!(neighbors.past_bound, None);

    let min_dist = &described.values[1];
    assert_eq!(min_dist.set, None);
    assert_eq!(min_dist.in_force, Some(serde_json::json!(0.1)));
    assert_eq!(
        min_dist.range,
        Some(Range {
            lower: 0.0,
            upper: Some(1.0),
            upper_exclusive: true,
        })
    );
    assert_eq!(
        min_dist.ends,
        Some(("packed".to_string(), "spread".to_string()))
    );
    assert_eq!(min_dist.more, None);

    let metric = &described.values[2];
    assert_eq!(metric.set, Some(serde_json::json!("cosine")));
    assert_eq!(metric.in_force, Some(serde_json::json!("cosine")));
    assert!(metric.choices.contains(&"euclidean".to_string()));
    assert!(metric.choices.contains(&"cosine".to_string()));
    assert_eq!(metric.range, None);
    assert_eq!(metric.bound, None);
    assert_eq!(metric.past_bound, None);

    let read_fit = described
        .reads
        .iter()
        .find(|r| r.name == "fit")
        .expect("fit is in reads");
    assert!(!read_fit.required);
    assert_eq!(read_fit.given, None);

    let write_fit = described
        .writes
        .iter()
        .find(|r| r.name == "fit")
        .expect("fit is in writes");
    assert!(!write_fit.required);
    assert_eq!(write_fit.given, None);
}

#[test]
fn the_runner_names_the_writer_when_the_input_is_unbuilt() {
    let dir = copy_fixture("umap-step-unbuilt", "unbuilt");
    let described = operation::describe_step(&runner(), dir.path(), "project")
        .expect("arc describes the unbuilt step");

    let neighbors = described
        .values
        .iter()
        .find(|v| v.key == "neighbors")
        .expect("neighbors value");
    let bound = neighbors
        .bound
        .as_ref()
        .expect("neighbors carries a bound entry before the input exists");
    assert_eq!(bound.at_most, None);
    assert_eq!(bound.rows, None);
    assert_eq!(bound.writer.as_deref(), Some("write_input"));
    assert_eq!(bound.writer_stale, Some(true));
}

#[test]
fn a_non_operator_step_is_refused_in_arcs_words() {
    let dir = copy_fixture("umap-step", "sql-step");
    let err = operation::describe_step(&runner(), dir.path(), "write_input")
        .expect_err("a SQL step has no operator values");
    assert!(!err.starts_with("error:"), "{err}");
    assert!(err.contains("write_input"), "{err}");
}

#[test]
fn an_answer_for_an_older_revision_is_not_given() {
    let dir = copy_fixture("umap-step", "revision");
    let woken = Arc::new(AtomicUsize::new(0));
    let counter = woken.clone();
    let mut cache = StepDescriptions::with_wake(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });

    // Ask at revision 1 while the manifest sets metric: cosine.
    assert_eq!(
        cache.get(&runner(), dir.path(), "project", 1),
        DescriptionState::Pending
    );

    // Wait until revision 1's worker has sent its answer into its channel,
    // without polling revision 1 again.
    let until = Instant::now() + Duration::from_secs(60);
    while woken.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < until, "revision 1 wake never came");
        std::thread::sleep(Duration::from_millis(20));
    }

    // Edit the manifest before asking at revision 2.
    let manifest_path = dir.path().join("arcform.yaml");
    let edited = std::fs::read_to_string(&manifest_path)
        .expect("manifest reads")
        .replace("metric: cosine", "metric: euclidean");
    std::fs::write(&manifest_path, edited).expect("manifest writes");

    // Asking at revision 2 must drop revision 1's ready answer, not return it.
    assert_eq!(
        cache.get(&runner(), dir.path(), "project", 2),
        DescriptionState::Pending
    );

    let rev2 =
        poll_step(&mut cache, &runner(), dir.path(), "project", 2).expect("revision 2 settles");
    let metric = rev2
        .values
        .iter()
        .find(|v| v.key == "metric")
        .expect("metric");
    assert_eq!(metric.set, Some(serde_json::json!("euclidean")));

    // Forgetting clears the cached answer so the next call asks again.
    cache.forget();
    assert_eq!(
        cache.get(&runner(), dir.path(), "project", 2),
        DescriptionState::Pending
    );
}

#[cfg(unix)]
#[test]
fn an_in_flight_older_revision_never_supersedes_a_newer_revision() {
    use std::os::unix::fs::PermissionsExt;

    let dir = copy_fixture("umap-step", "inflight");
    let gate_dir = TempDir::new("inflight-gate");
    let captured = gate_dir.path().join("captured");
    let release = gate_dir.path().join("release");
    let script = gate_dir.path().join("slow-runner.sh");

    let real_bin = env!("CARGO_BIN_EXE_brightfield-shell");
    let body = format!(
        "#!/bin/sh\n\
         out=$(\"{real_bin}\" \"$@\")\n\
         status=$?\n\
         : > \"{captured}\"\n\
         i=0\n\
         while [ ! -f \"{release}\" ] && [ $i -lt 250 ]; do\n\
           sleep 0.02\n\
           i=$((i + 1))\n\
         done\n\
         printf '%s\\n' \"$out\"\n\
         exit $status\n",
        captured = captured.display(),
        release = release.display(),
    );
    std::fs::write(&script, body).expect("wrapper script writes");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("wrapper script is executable");
    let slow_runner = Runner::at(&script);

    let mut cache = StepDescriptions::default();
    assert_eq!(
        cache.get(&slow_runner, dir.path(), "project", 1),
        DescriptionState::Pending
    );

    // Wait until revision 1 has captured `metric: cosine` and is waiting on the gate.
    let until = Instant::now() + Duration::from_secs(60);
    while !captured.exists() {
        assert!(Instant::now() < until, "revision 1 never captured");
        std::thread::sleep(Duration::from_millis(20));
    }

    // Edit the manifest and bump to revision 2 while revision 1 is still in flight.
    let manifest_path = dir.path().join("arcform.yaml");
    let edited = std::fs::read_to_string(&manifest_path)
        .expect("manifest reads")
        .replace("metric: cosine", "metric: euclidean");
    std::fs::write(&manifest_path, edited).expect("manifest writes");

    assert_eq!(
        cache.get(&runner(), dir.path(), "project", 2),
        DescriptionState::Pending
    );

    // Release revision 1 so it finishes and tries to deliver its old answer.
    std::fs::write(&release, b"").expect("release marker writes");

    let settled =
        poll_step(&mut cache, &runner(), dir.path(), "project", 2).expect("revision 2 settles");
    let metric = settled
        .values
        .iter()
        .find(|v| v.key == "metric")
        .expect("metric");
    assert_eq!(metric.set, Some(serde_json::json!("euclidean")));
}
