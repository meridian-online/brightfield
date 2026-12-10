//! Which test targets a test step runs: all of them locally, a shard's share
//! of them in CI.
//!
//! The suite is two groups. The targets named on `.github/workflows/test.yml`'s
//! `serial-targets:` comment lines, with every crate's `--lib` unit tests, run
//! on one thread; every other target, with `--bins` and the doctests, runs on
//! cargo's default threads. That file's comment says why each target is on
//! the list, and this module reads the list from there so the comment and the
//! runs cannot disagree.
//!
//! Locally a test step runs its whole group. In CI each shard of `test.yml`'s
//! matrix names itself in `SHARD_NAME`, `SHARD_INDEX`, `SHARD_TOTAL` and
//! `ONE_THREAD_SHARDS`, and the step runs that shard's share: the first
//! `ONE_THREAD_SHARDS` shards split the one-thread group and the rest split
//! the other, each item placed, longest first, on the part with the fewest
//! seconds so far, using the `target-seconds:` lines of the same file. Every
//! shard computes the same packing, so each target runs on exactly one shard.
//! The pin-staleness and conformance steps run on the last default shard.
//!
//! A local run outside the nightly is a pull request's gate, and it leaves
//! out the test targets only `brightfield-shell` has, its end-to-end and
//! screenshot tests: they hold nearly all of the suite's time, and the
//! nightly runs them on `main`. A name another crate's target shares stays,
//! since `--test <name>` runs every target of that name and would otherwise
//! drop the other crate's too.
//!
//! `brightfield-shell`'s test targets are suites: each is one executable
//! whose root file lists its test files as modules. A suite's items here are
//! `<suite>::<file>`, one per `mod` line of its root, so that a shard can
//! take part of one. A part holding every file of a suite runs the whole
//! target; a part holding some passes cargo-nextest a filter that names them.

use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The two groups a test step can run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Role {
    OneThread,
    Default,
}

impl Role {
    fn word(self) -> &'static str {
        match self {
            Role::OneThread => "one-thread",
            Role::Default => "default",
        }
    }
}

/// A CI shard, as `test.yml`'s matrix names it.
#[derive(Debug, PartialEq)]
pub struct Shard {
    pub name: String,
    pub index: usize,
    pub total: usize,
    pub one_thread: usize,
}

/// A test target whose root file lists its test files as modules, so that
/// they build as one executable.
#[derive(Clone, Debug, PartialEq)]
pub struct Suite {
    /// The target's name, as `--test` takes it.
    pub target: String,
    /// The root's `mod` lines, in the root's order, `support` aside.
    pub files: Vec<String>,
}

/// The files a suite's root names: each line that is `mod <name>;` and
/// nothing else, but for `mod support;`, which is the helpers every suite
/// shares and holds no test.
pub fn suite_files(root_text: &str) -> Vec<String> {
    root_text
        .lines()
        .filter_map(|line| line.strip_prefix("mod ")?.strip_suffix(';'))
        .filter(|name| *name != "support")
        .map(str::to_owned)
        .collect()
}

/// The suite and file of an item named `<suite>::<file>`.
fn suite_item(item: &str) -> Option<(&str, &str)> {
    item.split_once("::")
}

/// One group's items for this run, and the packing it came from.
#[derive(Debug, PartialEq)]
pub struct Part {
    pub items: Vec<String>,
    /// The lines that say how the group was split, for the step's log.
    pub report: Vec<String>,
    /// How many files each suite has, by target name: a part holding fewer of
    /// one runs that suite through a filter.
    pub suites: BTreeMap<String, usize>,
}

impl Part {
    /// The `cargo test` target flags for this part's items, `--doc` aside. A
    /// suite is named once, however many of its files the part holds.
    pub fn cargo_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        let mut named = BTreeSet::new();
        for item in &self.items {
            match item.as_str() {
                "@lib" => args.push("--lib".to_owned()),
                "@bins" => args.push("--bins".to_owned()),
                "@doc" => {}
                name => {
                    let target = suite_item(name).map_or(name, |(suite, _)| suite);
                    if named.insert(target) {
                        args.push("--test".to_owned());
                        args.push(target.to_owned());
                    }
                }
            }
        }
        args
    }

    /// This part's items of one kind: a suite's files when `of_suites`, every
    /// other item when not.
    pub fn only(&self, of_suites: bool) -> Part {
        Part {
            items: self
                .items
                .iter()
                .filter(|item| suite_item(item).is_some() == of_suites)
                .cloned()
                .collect(),
            report: Vec::new(),
            suites: self.suites.clone(),
        }
    }

    /// The files of `suite` this part holds, in the part's order.
    fn files_of(&self, suite: &str) -> Vec<&str> {
        self.items
            .iter()
            .filter_map(|item| suite_item(item))
            .filter(|(target, _)| *target == suite)
            .map(|(_, file)| file)
            .collect()
    }

    /// The cargo-nextest filter that keeps a run to this part's items, or
    /// `None` when the target flags alone do, which is when the part holds
    /// every file of each suite it names. A file's tests are named
    /// `<file>::<test>`, so a file is matched at the start of the name, and
    /// `grants` does not also take `child_grants`.
    pub fn filter(&self) -> Option<String> {
        let partial = self
            .suites
            .iter()
            .any(|(suite, &count)| (1..count).contains(&self.files_of(suite).len()));
        if !partial {
            return None;
        }
        let mut terms = Vec::new();
        let mut named = BTreeSet::new();
        for item in &self.items {
            match item.as_str() {
                "@lib" => terms.push("kind(lib)".to_owned()),
                "@bins" => terms.push("kind(bin)".to_owned()),
                "@doc" => {}
                name => match suite_item(name) {
                    None => terms.push(format!("binary(={name})")),
                    Some((suite, _)) if named.insert(suite) => {
                        let files = self.files_of(suite);
                        if Some(&files.len()) == self.suites.get(suite) {
                            terms.push(format!("binary(={suite})"));
                        } else {
                            terms.push(format!(
                                "(binary(={suite}) & test(/^({})::/))",
                                files.join("|")
                            ));
                        }
                    }
                    Some(_) => {}
                },
            }
        }
        Some(terms.join(" | "))
    }

    /// True when this part holds the doctests.
    pub fn doc(&self) -> bool {
        self.items.iter().any(|item| item == "@doc")
    }
}

/// What this run's test steps run: a part of either group or both, and
/// whether the pin-staleness and conformance steps run here.
#[derive(Debug, PartialEq)]
pub struct Selection {
    pub one_thread: Option<Part>,
    pub default: Option<Part>,
    pub protocols: bool,
}

/// The two lists `test.yml` carries in its comments: the one-thread target
/// names, and seconds per item.
pub fn read_lists(test_yml: &str) -> Result<(Vec<String>, HashMap<String, f64>), String> {
    let words = |prefix: &str| -> Vec<String> {
        test_yml
            .lines()
            .filter_map(|line| line.trim_start().strip_prefix(prefix))
            .flat_map(str::split_whitespace)
            .map(str::to_owned)
            .collect()
    };
    let serial = words("# serial-targets:");
    if serial.is_empty() {
        return Err("no line of .github/workflows/test.yml begins 'serial-targets:'. The GPU-bound targets are listed in those lines; without them no target would run on one thread and every target would run in parallel".to_owned());
    }
    let mut seconds = HashMap::new();
    for word in words("# target-seconds:") {
        let (name, value) = word.split_once('=').unwrap_or((&word, ""));
        let value: f64 = value.parse().map_err(|_| {
            format!("'{word}' in a line of .github/workflows/test.yml that begins 'target-seconds:' is not name=seconds")
        })?;
        seconds.insert(name.to_owned(), value);
    }
    Ok((serial, seconds))
}

/// Test target names in `cargo metadata` output, each with how many packages
/// carry a test target of that name.
pub fn test_targets(metadata_json: &str) -> Result<BTreeMap<String, usize>, String> {
    let metadata: serde_json::Value = serde_json::from_str(metadata_json)
        .map_err(|e| format!("cargo metadata did not print JSON: {e}"))?;
    let packages = metadata["packages"]
        .as_array()
        .ok_or("cargo metadata printed no packages array")?;
    let mut targets = BTreeMap::new();
    for package in packages {
        for target in package["targets"].as_array().into_iter().flatten() {
            let is_test = target["kind"]
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|k| k == "test"));
            if let (true, Some(name)) = (is_test, target["name"].as_str()) {
                *targets.entry(name.to_owned()).or_insert(0) += 1;
            }
        }
    }
    Ok(targets)
}

/// The test target names that only `package` carries, in `cargo metadata`
/// output: a name another package's test target shares is not one of them.
pub fn targets_only_in(metadata_json: &str, package: &str) -> Result<BTreeSet<String>, String> {
    let metadata: serde_json::Value = serde_json::from_str(metadata_json)
        .map_err(|e| format!("cargo metadata did not print JSON: {e}"))?;
    let packages = metadata["packages"]
        .as_array()
        .ok_or("cargo metadata printed no packages array")?;
    let mut mine = BTreeSet::new();
    let mut others = BTreeSet::new();
    for each in packages {
        let into = if each["name"] == package {
            &mut mine
        } else {
            &mut others
        };
        for target in each["targets"].as_array().into_iter().flatten() {
            let is_test = target["kind"]
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|k| k == "test"));
            if let (true, Some(name)) = (is_test, target["name"].as_str()) {
                into.insert(name.to_owned());
            }
        }
    }
    if mine.is_empty() {
        return Err(format!(
            "cargo metadata lists no test target of {package}; it was renamed or its tests moved, and the gate would leave out nothing"
        ));
    }
    Ok(mine.difference(&others).cloned().collect())
}

/// The root file of each test target `package` carries, by target name, as
/// `cargo metadata` gives its `src_path`.
pub fn test_roots(metadata_json: &str, package: &str) -> Result<BTreeMap<String, String>, String> {
    let metadata: serde_json::Value = serde_json::from_str(metadata_json)
        .map_err(|e| format!("cargo metadata did not print JSON: {e}"))?;
    let packages = metadata["packages"]
        .as_array()
        .ok_or("cargo metadata printed no packages array")?;
    let mut roots = BTreeMap::new();
    for each in packages.iter().filter(|each| each["name"] == package) {
        for target in each["targets"].as_array().into_iter().flatten() {
            let is_test = target["kind"]
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|k| k == "test"));
            if let (true, Some(name), Some(path)) = (
                is_test,
                target["name"].as_str(),
                target["src_path"].as_str(),
            ) {
                roots.insert(name.to_owned(), path.to_owned());
            }
        }
    }
    Ok(roots)
}

impl Selection {
    /// This selection without the targets named in `names`, each part's
    /// report saying how many it left out and `why`.
    pub fn without(self, names: &BTreeSet<String>, why: &str) -> Self {
        let trim = |part: Option<Part>| {
            part.map(|mut part| {
                let target =
                    |item: &str| suite_item(item).map_or(item, |(suite, _)| suite).to_owned();
                let left_out: BTreeSet<String> = part
                    .items
                    .iter()
                    .map(|item| target(item))
                    .filter(|name| names.contains(name))
                    .collect();
                part.items.retain(|item| !names.contains(&target(item)));
                part.report
                    .push(format!("leaves out {} target(s): {why}", left_out.len()));
                part
            })
        };
        Selection {
            one_thread: trim(self.one_thread),
            default: trim(self.default),
            protocols: self.protocols,
        }
    }

    /// The `cargo test` target flags that build every item of both parts.
    pub fn build_args(&self) -> Vec<String> {
        self.one_thread
            .iter()
            .chain(&self.default)
            .flat_map(Part::cargo_args)
            .collect()
    }
}

/// The shard this process is, from the environment `test.yml` sets, or `None`
/// when none of the four variables is set, which is a local run.
pub fn shard_from_env(get: impl Fn(&str) -> Option<String>) -> Result<Option<Shard>, String> {
    const VARS: [&str; 4] = [
        "SHARD_NAME",
        "SHARD_INDEX",
        "SHARD_TOTAL",
        "ONE_THREAD_SHARDS",
    ];
    let values: Vec<Option<String>> = VARS.iter().map(|v| get(v)).collect();
    if values.iter().all(Option::is_none) {
        return Ok(None);
    }
    let missing: Vec<&str> = VARS
        .iter()
        .zip(&values)
        .filter(|(_, value)| value.is_none())
        .map(|(var, _)| *var)
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "a shard is named by {} together, and {} is not set",
            VARS.join(", "),
            missing.join(", ")
        ));
    }
    let number = |at: usize| -> Result<usize, String> {
        let raw = values[at].as_deref().unwrap_or_default();
        raw.parse()
            .map_err(|_| format!("{} is '{raw}', not a whole number", VARS[at]))
    };
    Ok(Some(Shard {
        name: values[0].clone().unwrap_or_default(),
        index: number(1)?,
        total: number(2)?,
        one_thread: number(3)?,
    }))
}

/// Split `items` over `parts`, longest first, each onto the part with the
/// fewest seconds so far (the lower part on a tie); `preload` seconds start on
/// the last part. An item with no figure counts as 2 seconds.
pub fn pack(
    items: &[String],
    parts: usize,
    preload: f64,
    seconds: &HashMap<String, f64>,
) -> (Vec<Vec<String>>, Vec<f64>) {
    let weight = |item: &String| seconds.get(item).copied().unwrap_or(2.0);
    let mut loads = vec![0.0; parts];
    if let Some(last) = loads.last_mut() {
        *last += preload;
    }
    let mut packed = vec![Vec::new(); parts];
    let mut order: Vec<&String> = items.iter().collect();
    order.sort_by(|a, b| weight(b).total_cmp(&weight(a)).then_with(|| a.cmp(b)));
    for item in order {
        let mut best = 0;
        for part in 1..parts {
            if loads[part] < loads[best] {
                best = part;
            }
        }
        packed[best].push(item.clone());
        loads[best] += weight(item);
    }
    (packed, loads)
}

/// This run's selection: both whole groups locally, a shard's share in CI.
/// Each target in `suites` is entered as its files.
pub fn select(
    serial: &[String],
    seconds: &HashMap<String, f64>,
    targets: &BTreeMap<String, usize>,
    suites: &[Suite],
    shard: Option<&Shard>,
) -> Result<Selection, String> {
    for name in serial {
        let count = targets.get(name).copied().unwrap_or(0);
        if count != 1 {
            return Err(format!(
                "'{name}' is named in a serial-targets line and matches {count} cargo test targets; it was renamed, deleted, or shares its name with another crate's target, which a --test name cannot tell apart"
            ));
        }
    }
    for suite in suites {
        if !targets.contains_key(&suite.target) {
            return Err(format!(
                "'{}' is a suite and cargo metadata lists no test target of that name",
                suite.target
            ));
        }
        if suite.files.is_empty() {
            return Err(format!(
                "the root file of the '{}' suite has no `mod <file>;` line, so the suite would run no test",
                suite.target
            ));
        }
    }
    let sizes: BTreeMap<String, usize> = suites
        .iter()
        .map(|suite| (suite.target.clone(), suite.files.len()))
        .collect();
    let items_of = |name: &String| -> Vec<String> {
        match suites.iter().find(|suite| &suite.target == name) {
            Some(suite) => suite
                .files
                .iter()
                .map(|file| format!("{name}::{file}"))
                .collect(),
            None => vec![name.clone()],
        }
    };
    let mut one_thread_items: Vec<String> = targets
        .keys()
        .filter(|name| serial.contains(name))
        .flat_map(items_of)
        .collect();
    one_thread_items.push("@lib".to_owned());
    let mut default_items: Vec<String> = targets
        .keys()
        .filter(|name| !serial.contains(name))
        .flat_map(items_of)
        .collect();
    default_items.extend(["@bins".to_owned(), "@doc".to_owned()]);
    let protocols_seconds = seconds.get("@protocols").copied().unwrap_or(2.0);

    let Some(shard) = shard else {
        let whole = |role: Role, items: Vec<String>| Part {
            report: vec![format!(
                "local run: the whole {} group, {} item(s)",
                role.word(),
                items.len()
            )],
            items,
            suites: sizes.clone(),
        };
        return Ok(Selection {
            one_thread: Some(whole(Role::OneThread, one_thread_items)),
            default: Some(whole(Role::Default, default_items)),
            protocols: true,
        });
    };

    let default_shards = shard.total.saturating_sub(shard.one_thread);
    if shard.one_thread < 1 || default_shards < 1 {
        return Err(format!(
            "the matrix has {} shard(s) and ONE_THREAD_SHARDS is {}; each group needs a shard, or its targets would run nowhere",
            shard.total, shard.one_thread
        ));
    }
    if shard.index >= shard.total {
        return Err(format!(
            "SHARD_INDEX is {} and SHARD_TOTAL is {}; a shard's index counts from 0 and is less than the total",
            shard.index, shard.total
        ));
    }
    let (role, part, parts, items, preload) = if shard.index < shard.one_thread {
        (
            Role::OneThread,
            shard.index,
            shard.one_thread,
            one_thread_items,
            0.0,
        )
    } else {
        let part = shard.index - shard.one_thread;
        (
            Role::Default,
            part,
            default_shards,
            default_items,
            protocols_seconds,
        )
    };
    if !shard.name.starts_with(role.word()) {
        return Err(format!(
            "shard {} of {} is named '{}' and runs the {} group; the first {} shards in the matrix run the one-thread group and the rest run the other",
            shard.index,
            shard.total,
            shard.name,
            role.word(),
            shard.one_thread
        ));
    }
    let (packed, loads) = pack(&items, parts, preload, seconds);
    let mut report = Vec::new();
    for (number, (members, load)) in packed.iter().zip(&loads).enumerate() {
        let here = if number == part {
            "  <- this shard"
        } else {
            ""
        };
        report.push(format!(
            "{} part {} of {parts}: {} item(s), about {load:.0} s{here}",
            role.word(),
            number + 1,
            members.len()
        ));
    }
    let mine = packed[part].clone();
    report.push(format!(
        "this shard runs, in {} part {} of {parts}:",
        role.word(),
        part + 1
    ));
    report.push(format!("  {}", mine.join(" ")));
    let chosen = Some(Part {
        items: mine,
        report,
        suites: sizes,
    });
    Ok(match role {
        Role::OneThread => Selection {
            one_thread: chosen,
            default: None,
            protocols: false,
        },
        Role::Default => Selection {
            one_thread: None,
            default: chosen,
            protocols: part == parts - 1,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| (*w).to_owned()).collect()
    }

    fn targets(names: &[&str]) -> BTreeMap<String, usize> {
        names.iter().map(|n| ((*n).to_owned(), 1)).collect()
    }

    fn shard(name: &str, index: usize) -> Shard {
        Shard {
            name: name.to_owned(),
            index,
            total: 5,
            one_thread: 2,
        }
    }

    const YML: &str = "    # serial-targets: gpu_a gpu_b\n    # serial-targets: gpu_c\n    # target-seconds: @protocols=30 @lib=38\n    # target-seconds: gpu_a=100 plain_a=50 plain_b=40\n";

    #[test]
    fn the_lists_are_read_from_the_comment_lines() {
        let (serial, seconds) = read_lists(YML).unwrap();
        assert_eq!(serial, ["gpu_a", "gpu_b", "gpu_c"]);
        assert_eq!(seconds["@protocols"], 30.0);
        assert_eq!(seconds["plain_b"], 40.0);
    }

    #[test]
    fn an_empty_serial_list_and_a_malformed_figure_are_refused() {
        assert!(read_lists("# target-seconds: a=1\n")
            .unwrap_err()
            .contains("serial-targets"));
        assert!(read_lists("# serial-targets: a\n# target-seconds: a=x\n")
            .unwrap_err()
            .contains("'a=x'"));
    }

    #[test]
    fn test_targets_counts_names_across_packages_and_ignores_other_kinds() {
        let json = r#"{"packages":[
            {"targets":[{"kind":["lib"],"name":"lib_a"},{"kind":["test"],"name":"shared"},{"kind":["test"],"name":"only_a"}]},
            {"targets":[{"kind":["bin"],"name":"bin_b"},{"kind":["test"],"name":"shared"}]}]}"#;
        let found = test_targets(json).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found["shared"], 2);
        assert_eq!(found["only_a"], 1);
    }

    #[test]
    fn only_the_names_no_other_package_shares_are_the_packages_own() {
        let json = r#"{"packages":[
            {"name":"shell","targets":[{"kind":["lib"],"name":"shell"},{"kind":["test"],"name":"shared"},{"kind":["test"],"name":"e2e"}]},
            {"name":"render","targets":[{"kind":["test"],"name":"shared"},{"kind":["test"],"name":"pixels"}]}]}"#;
        let own = targets_only_in(json, "shell").unwrap();
        assert_eq!(own.into_iter().collect::<Vec<_>>(), ["e2e"]);
        assert!(targets_only_in(json, "absent")
            .unwrap_err()
            .contains("no test target of absent"));
    }

    #[test]
    fn a_selection_without_names_keeps_the_rest_and_says_how_many_it_left_out() {
        let (serial, seconds) = read_lists(YML).unwrap();
        let found = targets(&["gpu_a", "gpu_b", "gpu_c", "plain_a", "plain_b"]);
        let names: BTreeSet<String> = ["gpu_b", "plain_a"].map(str::to_owned).into();
        let sel = select(&serial, &seconds, &found, &[], None)
            .unwrap()
            .without(&names, "the nightly runs them");
        let one = sel.one_thread.as_ref().unwrap();
        assert_eq!(one.items, strings(&["gpu_a", "gpu_c", "@lib"]));
        assert_eq!(
            one.report.last().unwrap(),
            "leaves out 1 target(s): the nightly runs them"
        );
        let other = sel.default.as_ref().unwrap();
        assert_eq!(other.items, strings(&["plain_b", "@bins", "@doc"]));
        assert!(sel.protocols);
        assert_eq!(
            sel.build_args(),
            strings(&[
                "--test", "gpu_a", "--test", "gpu_c", "--lib", "--test", "plain_b", "--bins"
            ])
        );
    }

    #[test]
    fn a_partial_shard_environment_is_refused_and_none_is_a_local_run() {
        assert_eq!(shard_from_env(|_| None).unwrap(), None);
        let partial = shard_from_env(|v| (v == "SHARD_NAME").then(|| "default-1".to_owned()));
        assert!(partial
            .unwrap_err()
            .contains("SHARD_INDEX, SHARD_TOTAL, ONE_THREAD_SHARDS is not set"));
        let full = shard_from_env(|v| {
            Some(match v {
                "SHARD_NAME" => "default-1".to_owned(),
                "SHARD_INDEX" => "2".to_owned(),
                "SHARD_TOTAL" => "5".to_owned(),
                _ => "2".to_owned(),
            })
        });
        assert_eq!(full.unwrap(), Some(shard("default-1", 2)));
    }

    #[test]
    fn packing_places_the_longest_first_on_the_lightest_part() {
        let seconds: HashMap<String, f64> = [("a", 10.0), ("b", 8.0), ("c", 3.0)]
            .iter()
            .map(|(k, v)| ((*k).to_owned(), *v))
            .collect();
        let (parts, loads) = pack(&strings(&["c", "a", "b", "d"]), 2, 0.0, &seconds);
        assert_eq!(parts, [strings(&["a", "d"]), strings(&["b", "c"])]);
        assert_eq!(loads, [12.0, 11.0]);
        let (parts, _) = pack(&strings(&["a", "b"]), 2, 20.0, &seconds);
        assert_eq!(
            parts,
            [strings(&["a", "b"]), Vec::<String>::new()],
            "the preload starts on the last part"
        );
    }

    #[test]
    fn a_local_run_selects_both_whole_groups_and_the_protocol_steps() {
        let (serial, seconds) = read_lists(YML).unwrap();
        let found = targets(&["gpu_a", "gpu_b", "gpu_c", "plain_a", "plain_b"]);
        let sel = select(&serial, &seconds, &found, &[], None).unwrap();
        let one = sel.one_thread.unwrap();
        assert_eq!(one.items, strings(&["gpu_a", "gpu_b", "gpu_c", "@lib"]));
        assert_eq!(
            one.cargo_args(),
            strings(&["--test", "gpu_a", "--test", "gpu_b", "--test", "gpu_c", "--lib"])
        );
        let other = sel.default.unwrap();
        assert_eq!(
            other.items,
            strings(&["plain_a", "plain_b", "@bins", "@doc"])
        );
        assert!(other.doc());
        assert!(sel.protocols);
    }

    #[test]
    fn every_item_runs_on_exactly_one_shard_and_only_the_last_default_shard_runs_the_protocols() {
        let (serial, seconds) = read_lists(YML).unwrap();
        let found = targets(&["gpu_a", "gpu_b", "gpu_c", "plain_a", "plain_b", "plain_c"]);
        let names = [
            "one-thread-1",
            "one-thread-2",
            "default-1",
            "default-2",
            "default-3",
        ];
        let mut seen: Vec<String> = Vec::new();
        let mut protocols = Vec::new();
        for (index, name) in names.iter().enumerate() {
            let sel = select(&serial, &seconds, &found, &[], Some(&shard(name, index))).unwrap();
            assert!(
                sel.one_thread.is_some() != sel.default.is_some(),
                "a shard runs one group"
            );
            if index < 2 {
                assert!(sel.one_thread.is_some(), "{name} runs the one-thread group");
            }
            seen.extend(
                sel.one_thread
                    .into_iter()
                    .chain(sel.default)
                    .flat_map(|p| p.items),
            );
            protocols.push(sel.protocols);
        }
        let mut expected = strings(&[
            "gpu_a", "gpu_b", "gpu_c", "@lib", "plain_a", "plain_b", "plain_c", "@bins", "@doc",
        ]);
        seen.sort();
        expected.sort();
        assert_eq!(seen, expected);
        assert_eq!(protocols, [false, false, false, false, true]);
    }

    #[test]
    fn a_serial_name_that_is_not_one_target_and_a_misnamed_shard_are_refused() {
        let (serial, seconds) = read_lists(YML).unwrap();
        let missing = targets(&["gpu_a", "gpu_b"]);
        assert!(select(&serial, &seconds, &missing, &[], None)
            .unwrap_err()
            .contains("'gpu_c'"));
        let mut twice = targets(&["gpu_a", "gpu_b", "gpu_c"]);
        twice.insert("gpu_b".to_owned(), 2);
        assert!(select(&serial, &seconds, &twice, &[], None)
            .unwrap_err()
            .contains("matches 2"));
        let found = targets(&["gpu_a", "gpu_b", "gpu_c"]);
        let wrong = select(&serial, &seconds, &found, &[], Some(&shard("default-1", 0)));
        assert!(wrong.unwrap_err().contains("runs the one-thread group"));
    }

    fn suites() -> Vec<Suite> {
        vec![
            Suite {
                target: "gpu_a".to_owned(),
                files: strings(&["ink", "grid", "child_grid"]),
            },
            Suite {
                target: "plain_a".to_owned(),
                files: strings(&["console", "door"]),
            },
        ]
    }

    #[test]
    fn a_packages_test_roots_are_read_by_target_name() {
        let json = r#"{"packages":[
            {"name":"shell","targets":[{"kind":["lib"],"name":"shell","src_path":"/c/src/lib.rs"},{"kind":["test"],"name":"gpu","src_path":"/c/tests/gpu.rs"}]},
            {"name":"render","targets":[{"kind":["test"],"name":"pixels","src_path":"/r/tests/pixels.rs"}]}]}"#;
        let roots = test_roots(json, "shell").unwrap();
        assert_eq!(roots.len(), 1);
        assert_eq!(roots["gpu"], "/c/tests/gpu.rs");
    }

    #[test]
    fn a_roots_mod_lines_are_its_files_and_support_is_not_one() {
        let root = "//! A suite.\n\nmod support;\n\n// Why this one is here.\nmod ink;\nmod grid;\n    mod indented;\nmod inline { }\npub mod shared;\n";
        assert_eq!(suite_files(root), ["ink", "grid"]);
    }

    #[test]
    fn a_local_run_holds_every_file_of_a_suite_and_names_its_target_once_with_no_filter() {
        let (serial, seconds) = read_lists(YML).unwrap();
        let found = targets(&["gpu_a", "gpu_b", "gpu_c", "plain_a", "plain_b"]);
        let sel = select(&serial, &seconds, &found, &suites(), None).unwrap();
        let one = sel.one_thread.unwrap();
        assert_eq!(
            one.items,
            strings(&[
                "gpu_a::ink",
                "gpu_a::grid",
                "gpu_a::child_grid",
                "gpu_b",
                "gpu_c",
                "@lib"
            ])
        );
        assert_eq!(
            one.cargo_args(),
            strings(&["--test", "gpu_a", "--test", "gpu_b", "--test", "gpu_c", "--lib"])
        );
        assert_eq!(one.filter(), None);
        assert_eq!(one.only(true).cargo_args(), strings(&["--test", "gpu_a"]));
        assert_eq!(one.only(true).filter(), None);
        assert_eq!(
            one.only(false).cargo_args(),
            strings(&["--test", "gpu_b", "--test", "gpu_c", "--lib"])
        );
        let other = sel.default.unwrap();
        assert_eq!(
            other.cargo_args(),
            strings(&["--test", "plain_a", "--test", "plain_b", "--bins"])
        );
        assert_eq!(other.filter(), None);
    }

    #[test]
    fn a_part_holding_some_of_a_suite_filters_to_its_files_from_the_start_of_the_name() {
        let part = Part {
            items: strings(&[
                "gpu_a::grid",
                "plain_b",
                "plain_a::console",
                "plain_a::door",
                "@bins",
            ]),
            report: Vec::new(),
            suites: [("gpu_a".to_owned(), 3), ("plain_a".to_owned(), 2)].into(),
        };
        assert_eq!(
            part.cargo_args(),
            strings(&["--test", "gpu_a", "--test", "plain_b", "--test", "plain_a", "--bins"])
        );
        // `grid` is anchored, so `child_grid`, on another shard, is not run here.
        assert_eq!(
            part.filter().unwrap(),
            "(binary(=gpu_a) & test(/^(grid)::/)) | binary(=plain_b) | binary(=plain_a) | kind(bin)"
        );
        assert_eq!(
            part.only(true).filter().unwrap(),
            "(binary(=gpu_a) & test(/^(grid)::/)) | binary(=plain_a)"
        );
    }

    #[test]
    fn every_file_of_a_suite_runs_on_exactly_one_shard() {
        let (serial, seconds) = read_lists(YML).unwrap();
        let found = targets(&["gpu_a", "gpu_b", "gpu_c", "plain_a", "plain_b"]);
        let names = [
            "one-thread-1",
            "one-thread-2",
            "default-1",
            "default-2",
            "default-3",
        ];
        let mut seen: Vec<String> = Vec::new();
        for (index, name) in names.iter().enumerate() {
            let sel = select(
                &serial,
                &seconds,
                &found,
                &suites(),
                Some(&shard(name, index)),
            )
            .unwrap();
            seen.extend(
                sel.one_thread
                    .into_iter()
                    .chain(sel.default)
                    .flat_map(|p| p.items),
            );
        }
        seen.sort();
        let mut expected = strings(&[
            "gpu_a::ink",
            "gpu_a::grid",
            "gpu_a::child_grid",
            "gpu_b",
            "gpu_c",
            "@lib",
            "plain_a::console",
            "plain_a::door",
            "plain_b",
            "@bins",
            "@doc",
        ]);
        expected.sort();
        assert_eq!(seen, expected);
    }

    #[test]
    fn leaving_out_a_suite_leaves_out_each_of_its_files_and_counts_one_target() {
        let (serial, seconds) = read_lists(YML).unwrap();
        let found = targets(&["gpu_a", "gpu_b", "gpu_c", "plain_a", "plain_b"]);
        let names: BTreeSet<String> = ["gpu_a", "plain_a"].map(str::to_owned).into();
        let sel = select(&serial, &seconds, &found, &suites(), None)
            .unwrap()
            .without(&names, "the nightly runs them");
        let one = sel.one_thread.unwrap();
        assert_eq!(one.items, strings(&["gpu_b", "gpu_c", "@lib"]));
        assert_eq!(
            one.report.last().unwrap(),
            "leaves out 1 target(s): the nightly runs them"
        );
        assert_eq!(one.filter(), None);
        assert_eq!(
            sel.default.unwrap().items,
            strings(&["plain_b", "@bins", "@doc"])
        );
    }

    #[test]
    fn a_suite_that_is_no_target_or_has_no_file_is_refused() {
        let (serial, seconds) = read_lists(YML).unwrap();
        let found = targets(&["gpu_a", "gpu_b", "gpu_c"]);
        let absent = [Suite {
            target: "gone".to_owned(),
            files: strings(&["a"]),
        }];
        assert!(select(&serial, &seconds, &found, &absent, None)
            .unwrap_err()
            .contains("'gone' is a suite"));
        let empty = [Suite {
            target: "gpu_a".to_owned(),
            files: Vec::new(),
        }];
        assert!(select(&serial, &seconds, &found, &empty, None)
            .unwrap_err()
            .contains("no `mod <file>;` line"));
    }
}
