//! Splitting a combined table back into its parts, and which roles read as marginal.

use brightfield_ossie::{
    apply, merge_discovery, read, stranded_parts, validate, write, Dataset, DecidedBy, Edit, Grade,
    Model, Role, RoleScores, Verified,
};

const SAMPLE: &str = include_str!("../fixtures/dovetail/retail.sample.ossie.yaml");
const FULL: &str = include_str!("../fixtures/dovetail/retail.full.ossie.yaml");

fn model() -> Model {
    read(SAMPLE).unwrap()
}

fn dataset<'a>(m: &'a Model, name: &str) -> &'a Dataset {
    m.datasets.iter().find(|d| d.name == name).unwrap()
}

fn split(m: &Model, name: &str) -> Model {
    apply(
        m,
        &Edit::Split {
            dataset: name.into(),
        },
    )
    .unwrap()
}

/// Each join touching a dataset whose name starts with `prefix`, as `from -> to`.
fn joins(m: &Model, prefix: &str) -> Vec<String> {
    let mut v: Vec<String> = m
        .relationships
        .iter()
        .filter(|r| r.from.starts_with(prefix) || r.to.starts_with(prefix))
        .map(|r| format!("{} -> {}", r.from, r.to))
        .collect();
    v.sort();
    v
}

#[test]
fn a_split_leaves_the_parts_as_tables_of_their_own() {
    let m = split(&model(), "suppliers");
    assert!(m.datasets.iter().all(|d| d.name != "suppliers"));
    for part in ["suppliers_north", "suppliers_south"] {
        let d = dataset(&m, part);
        assert!(d.has_own_table());
        assert_eq!(d.meta.decided_by, DecidedBy::Analyst);
        assert_eq!(d.meta.role, Role::Entity);
        assert_eq!(d.meta.role_scores, None);
    }
    assert!(stranded_parts(&m).is_empty());
    assert_eq!(validate(&write(&m)), vec![]);
    assert_eq!(read(&write(&m)).unwrap(), m);
}

#[test]
fn a_split_carries_the_joins_to_each_part() {
    let before = model();
    assert_eq!(joins(&before, "suppliers"), ["products -> suppliers"]);
    let m = split(&before, "suppliers");
    assert_eq!(
        joins(&m, "suppliers"),
        ["products -> suppliers_north", "products -> suppliers_south"]
    );
    for r in m
        .relationships
        .iter()
        .filter(|r| r.to.starts_with("suppliers"))
    {
        assert_eq!(r.meta.grade, Grade::Possible);
        assert_eq!(r.meta.verified, Verified::Unmeasured);
        assert_eq!(r.meta.decided_by, DecidedBy::Analyst);
    }
    // A join out of the combined table holds as well for each part, so it keeps its grade.
    let grade = before
        .relationships
        .iter()
        .find(|r| r.from == "price_list")
        .unwrap()
        .meta
        .grade;
    let m = split(&before, "price_list");
    assert_eq!(
        joins(&m, "price_list"),
        ["price_list_2024 -> products", "price_list_2025 -> products"]
    );
    assert!(m
        .relationships
        .iter()
        .filter(|r| r.from.starts_with("price_list"))
        .all(|r| r.meta.grade == grade));
}

#[test]
fn a_join_on_the_column_the_parts_lack_is_not_carried() {
    let m = apply(
        &model(),
        &Edit::AddJoin {
            from: "suppliers".into(),
            from_columns: vec!["region".into()],
            to: "stores".into(),
            to_columns: vec!["region".into()],
        },
    )
    .unwrap();
    // The region came from the file names, so neither part has it.
    assert!(joins(&m, "suppliers").contains(&"suppliers -> stores".to_string()));
    assert!(dataset(&m, "suppliers_north")
        .fields
        .iter()
        .all(|f| f.name != "region"));
    let m = split(&m, "suppliers");
    assert_eq!(
        joins(&m, "suppliers"),
        ["products -> suppliers_north", "products -> suppliers_south"]
    );
}

#[test]
fn a_split_keeps_the_type_the_analyst_gave_a_column() {
    let m = apply(
        &model(),
        &Edit::Retype {
            dataset: "suppliers".into(),
            field: "name".into(),
            finetype: "representation.text.plain_text".into(),
        },
    )
    .unwrap();
    let m = split(&m, "suppliers");
    for part in ["suppliers_north", "suppliers_south"] {
        let f = dataset(&m, part)
            .fields
            .iter()
            .find(|f| f.name == "name")
            .unwrap();
        assert_eq!(
            f.meta.finetype.as_deref(),
            Some("representation.text.plain_text")
        );
    }
}

#[test]
fn a_later_pass_does_not_combine_a_split_table_again() {
    let m = split(&split(&model(), "suppliers"), "members");
    for proposed in [SAMPLE, FULL] {
        let merged = merge_discovery(&m, &read(proposed).unwrap());
        for name in ["suppliers", "members"] {
            assert!(
                merged.datasets.iter().all(|d| d.name != name),
                "{name} came back"
            );
        }
        assert_eq!(joins(&merged, "suppliers"), joins(&m, "suppliers"));
        assert!(stranded_parts(&merged).is_empty());
        // The combination nobody split is still there.
        assert!(dataset(&merged, "price_list").meta.combination.is_some());
    }
}

#[test]
fn a_part_a_split_never_held_stands_alone_beside_the_ones_it_did() {
    // A third file arrives after the split, and the pass combines all three.
    let mut m = split(&model(), "suppliers");
    m.datasets.retain(|d| d.name != "suppliers_south");
    let merged = merge_discovery(&m, &model());
    assert!(merged.datasets.iter().all(|d| d.name != "suppliers"));
    let south = dataset(&merged, "suppliers_south");
    assert!(south.has_own_table());
    // The pass copied the combined table's scores and evidence onto it; they are not its own.
    let proposed = model();
    let copied = &dataset(&proposed, "suppliers_south").meta;
    assert!(copied.role_scores.is_some() && !copied.role_evidence.is_empty());
    assert!(south.meta.role_scores.is_none() && south.meta.role_evidence.is_empty());
}

#[test]
fn a_split_is_refused_for_a_plain_table_and_one_with_a_fold_in_it() {
    let refused = |m: &Model, name: &str| {
        apply(
            m,
            &Edit::Split {
                dataset: name.into(),
            },
        )
        .unwrap_err()
        .to_string()
    };
    assert_eq!(
        refused(&model(), "stores"),
        "stores is not combined from other tables"
    );
    let mut m = model();
    m.datasets
        .iter_mut()
        .find(|d| d.name == "categories")
        .unwrap()
        .meta
        .folded_into = Some("suppliers".into());
    assert!(refused(&m, "suppliers").contains("unfold categories from suppliers first"));
}

#[test]
fn a_role_one_margin_from_unclear_is_marginal() {
    let call = |role: Role, entity: f64, event: f64, decided_by: DecidedBy| {
        let mut d = dataset(&model(), "stores").clone();
        d.meta.role = role;
        d.meta.decided_by = decided_by;
        d.meta.role_scores = Some(RoleScores {
            entity,
            event,
            reference: 0.0,
            bridge: 0.0,
            snapshot: 0.0,
            unclear: 0.0,
            other: serde_json::Map::new(),
        });
        d.role_is_marginal()
    };
    use DecidedBy::{Analyst, Dovetail};
    assert!(call(Role::Entity, 1.0, 0.8, Dovetail), "a narrow lead");
    assert!(!call(Role::Entity, 1.0, 0.7, Dovetail), "a clear lead");
    assert!(call(Role::Entity, 0.6, 0.0, Dovetail), "a low score");
    assert!(!call(Role::Entity, 0.65, 0.0, Dovetail), "high enough");
    assert!(!call(Role::Entity, 1.0, 0.8, Analyst), "the analyst's call");
    assert!(!call(Role::Unclear, 0.8, 0.75, Dovetail), "says so itself");
    assert!(!call(Role::Event, 1.0, 0.8, Dovetail), "scored otherwise");
    // A part carries a copy of its combined table's scores, which say nothing of the part.
    let mut part = dataset(&model(), "categories").clone();
    assert!(part.role_is_marginal());
    part.meta.combined_into = Some("all_categories".into());
    assert!(!part.role_is_marginal(), "a part's copied scores");
    // Of dovetail's own calls over the retail extract, only categories is a near thing.
    let marginal: Vec<String> = model()
        .datasets
        .iter()
        .filter(|d| d.role_is_marginal())
        .map(|d| d.name.clone())
        .collect();
    assert_eq!(marginal, ["categories"]);
}
