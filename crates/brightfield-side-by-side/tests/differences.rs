//! The comparison finds a difference planted in Mosaic's side of an example
//! that otherwise reads the same way twice, and the record lets none through.

use std::collections::BTreeSet;

use brightfield_side_by_side::compare::Difference;
use brightfield_side_by_side::output::{read, Output};
use brightfield_side_by_side::record::{problems, Recorded};
use brightfield_side_by_side::{against, load, Compared};
use serde_json::json;

fn mosaic(name: &str) -> Output {
    read(&load::mosaic_output().join(format!("{name}.json"))).expect("Mosaic's output reads")
}

fn found(name: &str, mosaic: &Output) -> Vec<Difference> {
    match against(&load::source(name).expect("the example reads"), mosaic) {
        Ok(Compared::Found(found)) => found,
        other => panic!("{name} was not compared: {other:?}"),
    }
}

/// The differences `plant` adds to what is found without it.
fn planted(name: &str, plant: impl Fn(&mut Output)) -> Vec<Difference> {
    let before = found(name, &mosaic(name));
    let mut changed = mosaic(name);
    plant(&mut changed);
    found(name, &changed)
        .into_iter()
        .filter(|d| !before.contains(d))
        .collect()
}

fn as_recorded(d: &Difference) -> Recorded {
    Recorded {
        layer: d.layer,
        at: d.at.clone(),
        mosaic: d.mosaic.clone(),
        brightfield: d.brightfield.clone(),
        cause: "known".to_string(),
    }
}

#[test]
fn one_changed_value_is_a_difference() {
    let new = planted("flights-200k", |o| {
        let data = o.plots[0].marks[0]
            .data
            .as_mut()
            .expect("the bars have rows");
        let column = data.columns.values_mut().next().expect("a column");
        column.values[0] = json!(-1);
    });
    assert!(
        new.iter()
            .any(|d| d.layer == 3 && d.at.starts_with("plot 1, mark 1")),
        "{new:?}"
    );
}

#[test]
fn a_mark_that_is_not_there_is_a_difference() {
    let new = planted("line", |o| {
        let mark = o.plots[0].marks[0].clone();
        o.plots[0].marks.push(mark);
    });
    assert!(new.iter().any(|d| d.at == "plot 1, marks"), "{new:?}");
}

#[test]
fn a_moved_domain_is_a_difference() {
    let new = planted("line", |o| {
        o.plots[0].scales["y"].domain[0] = json!(-12345);
    });
    assert!(new.iter().any(|d| d.at == "plot 1, y scale"), "{new:?}");
}

#[test]
fn a_selection_that_keeps_other_rows_is_a_difference() {
    let new = planted("flights-200k", |o| {
        let selection = &mut o.actions[0].selections[0];
        selection.rows = selection.rows.map(|n| n + 1);
    });
    assert!(
        new.iter()
            .any(|d| d.layer == 4 && d.at.ends_with("rows selected")),
        "{new:?}"
    );
}

/// A recorded difference excuses the values it names and no others, so a second
/// change to the same channel is still caught.
#[test]
fn a_change_to_a_channel_already_recorded_is_caught() {
    let plant = |value: i64| {
        planted("flights-200k", move |o| {
            let data = o.plots[0].marks[0]
                .data
                .as_mut()
                .expect("the bars have rows");
            let column = data.columns.values_mut().next().expect("a column");
            column.values[0] = json!(value);
        })
    };
    let causes = BTreeSet::from(["known".to_string()]);
    let first = plant(-1);
    let recorded: Vec<Recorded> = first.iter().map(as_recorded).collect();
    assert_eq!(
        problems(3, &first, &recorded, &causes),
        Vec::<String>::new()
    );
    let second = problems(3, &plant(-2), &recorded, &causes);
    assert!(
        second.iter().any(|p| p.starts_with("not recorded")),
        "{second:?}"
    );
    assert!(
        second
            .iter()
            .any(|p| p.starts_with("recorded but no longer")),
        "{second:?}"
    );
}

#[test]
fn a_recorded_difference_needs_a_known_cause() {
    let d = Difference::new(4, "plot 1", "one", "another");
    let mut line = as_recorded(&d);
    let known = BTreeSet::from(["known".to_string()]);
    assert!(problems(
        4,
        std::slice::from_ref(&d),
        std::slice::from_ref(&line),
        &known
    )
    .is_empty());
    line.cause = String::new();
    assert_eq!(
        problems(
            4,
            std::slice::from_ref(&d),
            std::slice::from_ref(&line),
            &known
        ),
        ["no cause given: plot 1"]
    );
    line.cause = "made-up".to_string();
    assert_eq!(
        problems(
            4,
            std::slice::from_ref(&d),
            std::slice::from_ref(&line),
            &known
        ),
        ["unknown cause made-up: plot 1"]
    );
}
