//! Declarative window slot for `standardise_contact@1`: splits people's names
//! into their parts and writes phone numbers in one form, keeping every other
//! column.

use std::collections::BTreeMap;

use super::{
    output_beside_input, slug_step_name, OperatorBegin, OperatorDraft, OperatorStart, OperatorUi,
    Stage,
};

fn follow(draft: &OperatorDraft) -> Option<(&'static str, String)> {
    output_beside_input(draft, "_contacts")
}

/// The words that make a column's name read as phone numbers.
const PHONE_WORDS: [&str; 5] = ["phone", "mobile", "tel", "telephone", "fax"];

/// What a column's name says it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reads {
    /// People's names: its name has the word `name`.
    Name,
    /// Phone numbers: its name has one of [`PHONE_WORDS`] and not `name`.
    Phone,
    /// Neither.
    Other,
}

/// The words of a column's name in lower case, split at a character that is not a
/// letter or digit and at a change from lower to upper case, so `homeTel` and
/// `home_tel` both hold `tel` and `hotel` does not.
pub(super) fn words(column: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut previous_lower = false;
    for ch in column.chars() {
        let breaks = !ch.is_alphanumeric() || (ch.is_uppercase() && previous_lower);
        if breaks && !word.is_empty() {
            out.push(std::mem::take(&mut word));
        }
        if ch.is_alphanumeric() {
            word.extend(ch.to_lowercase());
        }
        previous_lower = ch.is_lowercase();
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// What `column`'s name says it holds. A name with both kinds of word, such as
/// `phone_name`, is a name.
fn reads(column: &str) -> Reads {
    let words = words(column);
    if words.iter().any(|word| word == "name") {
        Reads::Name
    } else if words
        .iter()
        .any(|word| PHONE_WORDS.contains(&word.as_str()))
    {
        Reads::Phone
    } else {
        Reads::Other
    }
}

fn defaults(begin: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let mut with = BTreeMap::new();
    let table = begin.table.unwrap_or("table");
    with.insert(
        "output".to_string(),
        serde_json::Value::String(slug_step_name(&format!("{table}_contacts"))),
    );
    let cursor = begin.column.filter(|column| !column.is_empty());
    let first = |kind: Reads| {
        begin
            .columns
            .iter()
            .map(String::as_str)
            .find(|column| reads(column) == kind)
    };
    let cursor_reads = cursor.map(reads);
    let phone = if cursor_reads == Some(Reads::Phone) {
        cursor
    } else {
        first(Reads::Phone)
    };
    let name = match cursor_reads {
        Some(Reads::Phone) => first(Reads::Name),
        // The cursor's column is the name when it reads as one, and when it reads as
        // neither and no column's name says it holds names or phone numbers.
        Some(Reads::Name) => cursor,
        Some(Reads::Other) => first(Reads::Name).or(cursor.filter(|_| phone.is_none())),
        None => first(Reads::Name),
    };
    // With no cursor and no column that reads as either, the first column is proposed as
    // the name, since arc asks for at least one of the two.
    let name = name.or_else(|| {
        phone
            .is_none()
            .then(|| begin.columns.first().map(String::as_str))
            .flatten()
    });
    if let Some(column) = name {
        with.insert(
            "name_column".to_string(),
            serde_json::Value::String(column.to_string()),
        );
    }
    if let Some(column) = phone {
        with.insert(
            "phone_column".to_string(),
            serde_json::Value::String(column.to_string()),
        );
    }
    with
}

fn step_name(draft: &OperatorDraft) -> String {
    let table = draft
        .with
        .get("input")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("table");
    slug_step_name(&format!("{table}_contacts"))
}

/// The `standardise_contact@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "standardise_contact",
    op_ref: "standardise_contact@1",
    verb: "op-standardise-contact",
    stage: Stage::Shape,
    icon: "id",
    start: OperatorStart::Table { role: "input" },
    binding_specs: &[],
    defaults,
    field_widget: None,
    check: None,
    full_edition: false,
    name_rule: step_name,
    notes: None,
    follow: Some(follow),
};

/// Slot reader registered in [`super::OPERATORS`].
#[must_use]
pub fn slot() -> Option<&'static OperatorUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::OperatorDescription;

    fn empty_desc() -> OperatorDescription {
        OperatorDescription {
            long_name: "standardise_contact".to_string(),
            kind: "operator".to_string(),
            stage: "shape".to_string(),
            version: "1".to_string(),
            title: "Standardise names and phone numbers".to_string(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            example: String::new(),
            reads: Vec::new(),
            writes: Vec::new(),
            with_schema: serde_json::json!({}),
            wraps: Vec::new(),
        }
    }

    /// The defaults over `columns` with the cursor on `cursor`, as `(name_column, phone_column)`.
    fn proposed(columns: &[&str], cursor: Option<&str>) -> (Option<String>, Option<String>) {
        let desc = empty_desc();
        let columns: Vec<String> = columns.iter().map(|c| (*c).to_string()).collect();
        let begin = OperatorBegin {
            table: Some("people"),
            column: cursor,
            columns: &columns,
            facts: &[],
            taken: &[],
            protocol_name: None,
            protocol_dir: None,
            description: &desc,
        };
        let with = defaults(&begin);
        let text = |key: &str| {
            with.get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        };
        (text("name_column"), text("phone_column"))
    }

    fn some(text: &str) -> Option<String> {
        Some(text.to_string())
    }

    #[test]
    fn a_column_is_read_by_the_whole_words_of_its_name() {
        for phone in [
            "phone",
            "mobile_number",
            "home_tel",
            "homeTel",
            "Fax No",
            "TELEPHONE",
        ] {
            assert_eq!(reads(phone), Reads::Phone, "{phone}");
        }
        for name in [
            "full_name",
            "Name",
            "hotel_name",
            "phone_name",
            "customerName",
        ] {
            assert_eq!(reads(name), Reads::Name, "{name}");
        }
        for other in [
            "hotel",
            "telemetry",
            "surname",
            "id",
            "filename",
            "microphones",
        ] {
            assert_eq!(reads(other), Reads::Other, "{other}");
        }
    }

    #[test]
    fn defaults_propose_the_name_and_phone_columns_and_pass_arcs_check() {
        let desc = empty_desc();
        let columns = vec![
            "id".to_string(),
            "full_name".to_string(),
            "phone".to_string(),
        ];
        let begin = OperatorBegin {
            table: Some("people"),
            column: None,
            columns: &columns,
            facts: &[],
            taken: &[],
            protocol_name: None,
            protocol_dir: None,
            description: &desc,
        };
        let mut with = defaults(&begin);
        assert_eq!(
            with.get("output").and_then(serde_json::Value::as_str),
            Some("people_contacts")
        );
        assert_eq!(
            with.get("name_column").and_then(serde_json::Value::as_str),
            Some("full_name")
        );
        assert_eq!(
            with.get("phone_column").and_then(serde_json::Value::as_str),
            Some("phone")
        );
        with.insert("input".to_string(), serde_json::json!("people"));
        let with_obj = serde_json::Value::Object(with.into_iter().collect());
        let checked = arc::spec::check_operator_with("standardise_contact@1", &with_obj)
            .expect("standardise_contact@1 is in arc's catalogue");
        assert!(
            checked.valid,
            "seeded defaults must pass check_operator_with: {:?}",
            checked.faults
        );
    }

    #[test]
    fn an_unrelated_cursor_column_is_no_name_beside_a_phone_column() {
        assert_eq!(
            proposed(&["id", "phone"], Some("id")),
            (None, Some("phone".to_string()))
        );
    }

    #[test]
    fn a_hotel_is_no_phone_column() {
        assert_eq!(
            proposed(&["id", "hotel_name", "hotel"], None),
            (some("hotel_name"), None)
        );
    }

    #[test]
    fn the_cursors_column_wins_for_whichever_it_reads_as() {
        let columns = ["name", "work_phone", "mobile", "alias_name"];
        assert_eq!(
            proposed(&columns, Some("mobile")),
            (some("name"), some("mobile"))
        );
        assert_eq!(
            proposed(&columns, Some("alias_name")),
            (some("alias_name"), some("work_phone"))
        );
    }

    #[test]
    fn one_column_is_never_proposed_for_both() {
        for (columns, cursor) in [
            (vec!["phone_name"], Some("phone_name")),
            (vec!["contact"], Some("contact")),
            (vec!["mobile"], Some("mobile")),
            (vec!["mobile"], None),
            (vec!["a", "b"], None),
        ] {
            let (name, phone) = proposed(&columns, cursor);
            assert!(
                name.is_some() || phone.is_some(),
                "{columns:?}: arc asks for one of the two"
            );
            assert_ne!(name, phone, "{columns:?}");
        }
    }

    #[test]
    fn a_table_that_names_neither_proposes_the_cursors_column_as_the_name() {
        assert_eq!(
            proposed(&["id", "contact", "notes"], Some("contact")),
            (some("contact"), None)
        );
        assert_eq!(
            proposed(&["id", "contact"], None),
            (some("id"), None),
            "with no cursor, the first column"
        );
    }

    #[test]
    fn step_name_is_the_table_and_contacts() {
        let mut draft = OperatorDraft::empty("standardise_contact", "standardise_contact@1");
        draft
            .with
            .insert("input".to_string(), serde_json::json!("People List"));
        assert_eq!(step_name(&draft), "people_list_contacts");
    }
}
