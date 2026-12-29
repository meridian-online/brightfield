//! **The marks**: what a step of a hand-written Protocol lacks against the
//! open standard, and how to fix it.
//!
//! A Protocol opens whenever arc loads it. A step that falls outside the
//! standard is drawn with a mark rather than refusing the Protocol, and each
//! mark says what is missing and what to write instead. The marks are computed
//! here, in one place, from arc's own reading of the Protocol
//! ([`arc::spec::read_protocol`]): its statements, each step's declarations,
//! and each asset's creators and changers.
//!
//! Creating an asset is not changing it. `CREATE TABLE`, `CREATE OR REPLACE`,
//! `COPY … TO` and an operator's declared output create; `INSERT`, `MERGE`,
//! `UPDATE` and `DELETE` change. A step that changes what an earlier step
//! created is the ordinary "create, then upsert" shape and carries no mark. A
//! second step that creates the same asset does, since it throws away what
//! the first made and leaves "where did this come from" with two answers.

use std::collections::{BTreeMap, BTreeSet};

use arc::spec::{Declared, Manifest, ProtocolReading, StepKind, StepReading};

/// One thing a step lacks against the open standard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepMark {
    /// arc could not read one of the step's SQL statements. The statements it
    /// did read are still drawn.
    UnreadStatement {
        /// The statement's 1-based place in its model file.
        statement: usize,
        /// The 1-based line the statement starts on.
        line: usize,
        /// arc's reason, in arc's words.
        reason: String,
    },
    /// The step's operator is not one the pinned arc can describe.
    UnknownOperator {
        /// The operator's name.
        name: String,
        /// The operator's version.
        version: String,
    },
    /// A `command:` step that declares neither what it reads nor what it
    /// makes.
    NoDeclaration {
        /// Whether a step before it and a step after it each touch data, so
        /// it may change what the later one reads.
        between_data_steps: bool,
    },
    /// The asset is created by more than one step; this step is one of them.
    SecondCreator {
        /// The asset, as arc names it.
        asset: String,
        /// Every step that creates it, in run order.
        creators: Vec<String>,
    },
    /// The step changes an asset that no earlier step creates and that the
    /// step does not declare as coming from outside the Protocol.
    ChangesUncreated {
        /// The asset, as arc names it.
        asset: String,
    },
}

impl StepMark {
    /// What the mark says: what is missing, and how to fix it.
    #[must_use]
    pub fn words(&self) -> String {
        match self {
            Self::UnreadStatement {
                statement,
                line,
                reason,
            } => format!("Statement {statement} (line {line}) was not read: {reason}"),
            Self::UnknownOperator { name, version } => {
                format!("arc does not know what {name}@{version} reads or makes")
            }
            Self::NoDeclaration { between_data_steps } => {
                let mut words = String::from("Does work but declares no data");
                if *between_data_steps {
                    words.push_str(
                        ". It sits between steps that read and make data, so it may change \
                         what a later step reads: list what it reads under depends_on and what \
                         it makes under produces, or write depends_on: [] if it reads nothing.",
                    );
                }
                words
            }
            Self::SecondCreator { asset, creators } => format!(
                "{asset} is created by more than one step ({}), so where it came from has no \
                 single answer. Keep one step that creates it, and have the others insert into it.",
                creators.join(", ")
            ),
            Self::ChangesUncreated { asset } => format!(
                "This step changes {asset}, which no earlier step creates, so it would fail or \
                 write into what a previous run left behind. If {asset} comes from outside this \
                 Protocol, list it under depends_on."
            ),
        }
    }

    /// The asset the mark is about, when it is about one asset rather than the
    /// step as a whole.
    #[must_use]
    pub fn asset(&self) -> Option<&str> {
        match self {
            Self::SecondCreator { asset, .. } | Self::ChangesUncreated { asset } => Some(asset),
            _ => None,
        }
    }
}

/// Each marked step of `reading`, by step name, with its marks. A step that
/// meets the standard is absent.
#[must_use]
pub fn step_marks(reading: &ProtocolReading) -> BTreeMap<String, Vec<StepMark>> {
    step_marks_for(reading, None)
}

/// [`step_marks`], using `manifest` when available to recognise tables created
/// in distinct conditional blocks (`only_if:`), which do not raise
/// [`StepMark::SecondCreator`].
#[must_use]
pub fn step_marks_for(
    reading: &ProtocolReading,
    manifest: Option<&Manifest>,
) -> BTreeMap<String, Vec<StepMark>> {
    let steps: Vec<&StepReading> = reading
        .steps
        .iter()
        .filter(|s| s.kind != StepKind::Hook)
        .collect();
    let position: BTreeMap<&str, usize> = steps
        .iter()
        .enumerate()
        .map(|(i, s)| (s.name.as_str(), i))
        .collect();
    let touches_data =
        |s: &StepReading| !(s.reads.is_empty() && s.creates.is_empty() && s.changes.is_empty());

    let mut marks: BTreeMap<String, Vec<StepMark>> = BTreeMap::new();
    let mut mark = |step: &str, m: StepMark| {
        let list = marks.entry(step.to_string()).or_default();
        if !list.contains(&m) {
            list.push(m);
        }
    };

    for (i, step) in steps.iter().enumerate() {
        for statement in step.statements.iter().filter(|s| s.read_by == "nothing") {
            mark(
                &step.name,
                StepMark::UnreadStatement {
                    statement: statement.index,
                    line: statement.line,
                    reason: statement
                        .unread
                        .clone()
                        .unwrap_or_else(|| "arc gave no reason".to_string()),
                },
            );
        }
        if let Some(op) = step.operator.as_ref().filter(|op| !op.known) {
            mark(
                &step.name,
                StepMark::UnknownOperator {
                    name: op.name.clone(),
                    version: op.version.clone(),
                },
            );
        }
        if step.kind == StepKind::Command
            && step.depends_on == Declared::Absent
            && step.produces == Declared::Absent
        {
            let before = steps[..i].iter().any(|s| touches_data(s));
            let after = steps[i + 1..].iter().any(|s| touches_data(s));
            mark(
                &step.name,
                StepMark::NoDeclaration {
                    between_data_steps: before && after,
                },
            );
        }
    }

    for asset in &reading.assets {
        let mut creators: Vec<&str> = asset.created_by.iter().map(String::as_str).collect();
        creators.sort_by_key(|c| position.get(c).copied().unwrap_or(usize::MAX));
        creators.dedup();
        if creators.len() > 1 && !all_in_distinct_conditional_blocks(&creators, manifest) {
            for creator in &creators {
                mark(
                    creator,
                    StepMark::SecondCreator {
                        asset: asset.name.clone(),
                        creators: creators.iter().map(|c| (*c).to_string()).collect(),
                    },
                );
            }
        }
        for changer in &asset.changed_by {
            let at = position.get(changer.as_str()).copied().unwrap_or(0);
            // The same step creating it first (`CREATE TABLE t …; INSERT INTO
            // t …`) counts as created before the change.
            let created_before = creators
                .iter()
                .any(|c| position.get(c).is_some_and(|p| *p <= at));
            let declared = steps
                .get(at)
                .is_some_and(|s| names(&s.depends_on, &asset.name));
            if !created_before && !declared {
                mark(
                    changer,
                    StepMark::ChangesUncreated {
                        asset: asset.name.clone(),
                    },
                );
            }
        }
    }
    marks
}

/// Whether every step in `creators` sits inside its own distinct conditional
/// block (`only_if:`), which arc allows to make the same table or file.
fn all_in_distinct_conditional_blocks(creators: &[&str], manifest: Option<&Manifest>) -> bool {
    let Some(manifest) = manifest else {
        return false;
    };
    let mut blocks = BTreeSet::new();
    for creator in creators {
        let Some(block) = manifest.block_of(creator) else {
            return false;
        };
        if block.only_if.is_none() || !blocks.insert(block.name.as_str()) {
            return false;
        }
    }
    true
}

/// Whether `declared` lists `asset`, whatever its case and with or without
/// DuckDB's default `main.` schema.
fn names(declared: &Declared, asset: &str) -> bool {
    let bare = |name: &str| {
        let lower = name.trim().to_lowercase();
        lower
            .strip_prefix("main.")
            .map_or(lower.clone(), str::to_string)
    };
    match declared {
        Declared::Names(list) => list.iter().any(|n| bare(n) == bare(asset)),
        Declared::Absent | Declared::Empty => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// arc's reading of one of the hand-written test Protocols, as the window
    /// would read it.
    fn read(shape: &str) -> ProtocolReading {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../brightfield-shell/tests/data/hand-written")
            .join(shape);
        arc::spec::read_protocol(&dir, &arc::spec::ReadOptions::default())
            .unwrap_or_else(|e| panic!("{shape}: arc refused it: {e}"))
    }

    fn words(marks: &BTreeMap<String, Vec<StepMark>>, step: &str) -> Vec<String> {
        marks
            .get(step)
            .map(|m| m.iter().map(StepMark::words).collect())
            .unwrap_or_default()
    }

    #[test]
    fn an_unread_statement_is_marked_with_arcs_reason() {
        let mut reading = read("several_statements");
        let step = reading
            .steps
            .iter_mut()
            .find(|s| s.name == "build_orders")
            .unwrap();
        step.statements[1].read_by = "nothing".to_string();
        step.statements[1].unread = Some("the parser stopped at JOIN".to_string());
        let line = step.statements[1].line;
        let marks = step_marks(&reading);
        assert_eq!(
            words(&marks, "build_orders"),
            vec![format!(
                "Statement 2 (line {line}) was not read: the parser stopped at JOIN"
            )]
        );
        assert!(!marks.contains_key("load_customers"));
    }

    #[test]
    fn an_unknown_operator_is_marked() {
        let mut reading = read("op_fetch_and_export");
        let step = reading
            .steps
            .iter_mut()
            .find(|s| s.name == "export_parquet")
            .unwrap();
        let op = step.operator.as_mut().unwrap();
        op.known = false;
        let version = op.version.clone();
        let marks = step_marks(&reading);
        assert_eq!(
            words(&marks, "export_parquet"),
            vec![format!(
                "arc does not know what parquet_export@{version} reads or makes"
            )]
        );
        assert_eq!(marks.len(), 1, "{marks:?}");
    }

    #[test]
    fn the_standard_shapes_carry_no_mark() {
        for shape in [
            "several_statements",
            "op_fetch_and_export",
            "command_declared",
        ] {
            let marks = step_marks(&read(shape));
            assert!(marks.is_empty(), "{shape}: {marks:?}");
        }
    }

    #[test]
    fn an_undeclared_command_between_data_steps_says_how_to_declare_it() {
        let marks = step_marks(&read("command_undeclared_between"));
        assert_eq!(
            words(&marks, "check_notes"),
            vec![
                "Does work but declares no data. It sits between steps that read and make \
                 data, so it may change what a later step reads: list what it reads under \
                 depends_on and what it makes under produces, or write depends_on: [] if it \
                 reads nothing."
                    .to_string()
            ]
        );
        assert_eq!(marks.len(), 1, "{marks:?}");
    }

    #[test]
    fn an_undeclared_command_first_is_marked_without_the_warning() {
        let mut reading = read("explicit_empty");
        reading.steps[0].depends_on = Declared::Absent;
        let marks = step_marks(&reading);
        assert_eq!(
            words(&marks, "check_environment"),
            vec!["Does work but declares no data".to_string()]
        );
    }

    #[test]
    fn explicit_empty_is_not_marked() {
        let marks = step_marks(&read("explicit_empty"));
        assert!(marks.is_empty(), "{marks:?}");
    }

    #[test]
    fn two_creators_mark_both_and_name_both() {
        let marks = step_marks(&read("two_creators"));
        let expected = "orders is created by more than one step (load_orders, \
                        replace_orders), so where it came from has no single answer. Keep one \
                        step that creates it, and have the others insert into it.";
        assert_eq!(words(&marks, "load_orders"), vec![expected.to_string()]);
        assert_eq!(words(&marks, "replace_orders"), vec![expected.to_string()]);
    }

    #[test]
    fn a_change_before_any_create_is_marked() {
        let marks = step_marks(&read("change_before_create"));
        assert_eq!(
            words(&marks, "append_orders"),
            vec![
                "This step changes orders, which no earlier step creates, so it would fail or \
                 write into what a previous run left behind. If orders comes from outside this \
                 Protocol, list it under depends_on."
                    .to_string()
            ]
        );
    }

    #[test]
    fn a_change_to_a_declared_outside_table_is_not_marked() {
        let mut reading = read("change_before_create");
        reading.steps[0].depends_on = Declared::Names(vec!["Orders".to_string()]);
        let marks = step_marks(&reading);
        assert!(marks.is_empty(), "{marks:?}");
    }

    #[test]
    fn a_change_after_a_create_is_not_marked() {
        let marks = step_marks(&read("create_then_upsert"));
        assert!(marks.is_empty(), "{marks:?}");
    }

    #[test]
    fn one_step_that_creates_then_changes_is_not_marked() {
        let mut reading = read("create_then_upsert");
        // Fold the upsert into the creating step, as one model of two
        // statements would read.
        reading.steps.truncate(1);
        let asset = reading
            .assets
            .iter_mut()
            .find(|a| a.name == "orders")
            .unwrap();
        asset.changed_by = vec!["create_orders".to_string()];
        let marks = step_marks(&reading);
        assert!(marks.is_empty(), "{marks:?}");
    }
}
