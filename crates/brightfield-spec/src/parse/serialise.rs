//! Canonical YAML serialisation for the Mosaic AST (`ParamRef` canonicalises
//! to `"$name"` string form, and `colorScheme: meridian` expands to its
//! portable `colorRange`).

use indexmap::IndexMap;
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Serialize, Serializer};

use crate::ast::{
    BinOperand, Component, DataSource, DataSourceKind, MarkData, Meta, ParamNode, Spec, SpecValue,
    ValueOrParamRef,
};

// ---------------------------------------------------------------------------
// Serialize: ParamRef canonicalises to "$name" string form.
// ---------------------------------------------------------------------------

/// The Meridian sequential ramp as CSS hex stops (blue-240, steps 100..=700).
/// `colorScheme: meridian` is Brightfield-local sugar a vanilla Mosaic
/// renderer would reject, so [`serialise_spec`] expands it to an explicit
/// `colorRange` of these stops on export (deviations.yaml DEV-0004). Pinned
/// byte-equal to the design crate's `viz::SEQUENTIAL_MERIDIAN` by an
/// agreement test in brightfield-render (which depends on both crates); this
/// crate stays dependency-light and carries the hex forms directly.
pub const MERIDIAN_COLOR_RANGE_HEX: [&str; 13] = [
    "#c6e4fb", "#a6d7fa", "#87c8f6", "#69baf0", "#4daae6", "#359bd9", "#238cc7", "#1d7cb2",
    "#216d9b", "#285e81", "#2d4f67", "#274154", "#1b3546",
];

/// Canonically re-serialise a [`Spec`] to a YAML string (commit).
///
/// The command-log commit re-serialises the working (edited) Spec through this
/// single canonical path (the `impl Serialize for Spec` below) into the editor
/// buffer, then lets the unchanged `set_value` -> save -> watcher pipeline carry
/// it. The write is LOSSY by design — it reformats, drops comments, and emits a
/// fixed block order — so it is confined to the deliberate commit and
/// round-trip-tested on the target within-plot-edited specs (`parse -> apply ->
/// serialise -> re-parse` yields the same AST).
pub fn serialise_spec(spec: &Spec) -> Result<String, String> {
    serde_yaml::to_string(spec).map_err(|e| e.to_string())
}

/// One [`SpecValue`] as YAML, spelled the way [`serialise_spec`] spells it
/// inside a whole spec, with the trailing newline.
///
/// A scalar comes back as one line (`log\n`, `'yes'\n` for a string YAML
/// would otherwise read as a boolean); an array or object comes back in block
/// style over several lines. A caller writing the value into a line of an
/// existing file decides what it can place.
pub fn serialise_value(value: &SpecValue) -> Result<String, String> {
    serde_yaml::to_string(&SerSpecValue(value)).map_err(|e| e.to_string())
}

impl Serialize for Spec {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        // Rough field count for hint only.
        let mut count = 0;
        if self.meta.is_some() {
            count += 1;
        }
        if !self.data.is_empty() {
            count += 1;
        }
        if !self.params.is_empty() {
            count += 1;
        }
        if !self.config.is_empty() {
            count += 1;
        }
        if !self.plot_defaults.is_empty() {
            count += 1;
        }
        if self.root.is_some() {
            // Root contributes one key (plot, vconcat, hconcat, …).
            count += 1;
        }
        let mut map = s.serialize_map(Some(count))?;
        if let Some(meta) = &self.meta {
            map.serialize_entry("meta", meta)?;
        }
        if !self.data.is_empty() {
            map.serialize_entry("data", &SerData(&self.data))?;
        }
        if !self.params.is_empty() {
            map.serialize_entry("params", &SerParams(&self.params))?;
        }
        if !self.config.is_empty() {
            map.serialize_entry("config", &SerSpecValueMap(&self.config.0))?;
        }
        if !self.plot_defaults.is_empty() {
            map.serialize_entry("plotDefaults", &SerSpecValueMap(&self.plot_defaults.0))?;
        }
        if let Some(root) = &self.root {
            // Root is emitted as a nested component under its discriminator
            // keys by ComponentSer — it writes its own entries via a helper
            // that flattens into the parent map.
            emit_component_into(&mut map, root)?;
        }
        map.end()
    }
}

impl Serialize for Meta {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(None)?;
        if let Some(t) = &self.title {
            map.serialize_entry("title", t)?;
        }
        if let Some(d) = &self.description {
            map.serialize_entry("description", d)?;
        }
        if let Some(v) = &self.version {
            map.serialize_entry("version", v)?;
        }
        map.end()
    }
}

struct SerData<'a>(&'a IndexMap<String, DataSource>);

impl Serialize for SerData<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in self.0 {
            map.serialize_entry(k, &SerDataSource(v))?;
        }
        map.end()
    }
}

struct SerDataSource<'a>(&'a DataSource);

impl Serialize for SerDataSource<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match &self.0.kind {
            DataSourceKind::Shorthand(x) => s.serialize_str(x),
            DataSourceKind::InlineRows(items) if !self.0.extras.is_empty() => {
                let mut map = s.serialize_map(None)?;
                let rows: Vec<SerSpecValue<'_>> = items.iter().map(SerSpecValue).collect();
                map.serialize_entry("data", &rows)?;
                for (k, v) in &self.0.extras {
                    map.serialize_entry(k, &SerSpecValue(v))?;
                }
                map.end()
            }
            DataSourceKind::InlineRows(items) => {
                let mut seq = s.serialize_seq(Some(items.len()))?;
                for v in items {
                    seq.serialize_element(&SerSpecValue(v))?;
                }
                seq.end()
            }
            _ => {
                let mut map = s.serialize_map(None)?;
                match &self.0.kind {
                    DataSourceKind::File(p) => map.serialize_entry("file", p)?,
                    DataSourceKind::Query(q) => map.serialize_entry("query", q)?,
                    DataSourceKind::Typed(_) | DataSourceKind::Opaque => {}
                    _ => {}
                }
                for (k, v) in &self.0.extras {
                    map.serialize_entry(k, &SerSpecValue(v))?;
                }
                map.end()
            }
        }
    }
}

struct SerParams<'a>(&'a IndexMap<String, ParamNode>);

impl Serialize for SerParams<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in self.0 {
            map.serialize_entry(k, &SerParamNode(v))?;
        }
        map.end()
    }
}

struct SerParamNode<'a>(&'a ParamNode);

impl Serialize for SerParamNode<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            ParamNode::Value(v) => SerSpecValue(v).serialize(s),
            ParamNode::Selection(sel) => {
                let mut map = s.serialize_map(None)?;
                map.serialize_entry("select", sel.select.wire_name())?;
                for (k, v) in &sel.options {
                    map.serialize_entry(k, &SerSpecValue(v))?;
                }
                map.end()
            }
        }
    }
}

struct SerSpecValueMap<'a>(&'a IndexMap<String, SpecValue>);

impl Serialize for SerSpecValueMap<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in self.0 {
            map.serialize_entry(k, &SerSpecValue(v))?;
        }
        map.end()
    }
}

struct SerSpecValue<'a>(&'a SpecValue);

impl Serialize for SerSpecValue<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            SpecValue::Null => s.serialize_unit(),
            SpecValue::Bool(b) => s.serialize_bool(*b),
            SpecValue::Integer(i) => s.serialize_i64(*i),
            SpecValue::Float(f) => s.serialize_f64(*f),
            SpecValue::String(x) => s.serialize_str(x),
            SpecValue::Array(a) => {
                let mut seq = s.serialize_seq(Some(a.len()))?;
                for v in a {
                    seq.serialize_element(&SerSpecValue(v))?;
                }
                seq.end()
            }
            SpecValue::Object(m) => {
                let mut map = s.serialize_map(Some(m.len()))?;
                for (k, v) in m {
                    map.serialize_entry(k, &SerSpecValue(v))?;
                }
                map.end()
            }
            SpecValue::Param(r) => s.serialize_str(&r.to_wire()),
            SpecValue::Expression(e) => s.serialize_str(&e.to_wire()),
            SpecValue::Transform(t) => SerSpecValue(&t.written).serialize(s),
            // Re-serialise the aggregate transform to its single-key map form:
            // `{count: null}` / `{avg: "col"}`, so parse → serialise → parse is
            // idempotent.
            SpecValue::Aggregate { func, column } => {
                let mut map = s.serialize_map(Some(1))?;
                match column {
                    Some(col) => map.serialize_entry(func.wire_name(), col)?,
                    None => map.serialize_entry(func.wire_name(), &())?,
                }
                map.end()
            }
            // Likewise for the positional bin: back to `{bin: col}` or
            // `{bin: {sql: expr}}` — plus `{steps: n}` only when the spec wrote
            // one, so a spec that took the default does not gain a key it
            // never had.
            SpecValue::Bin { operand, steps } => {
                let mut map = s.serialize_map(Some(1 + usize::from(steps.is_some())))?;
                match operand {
                    BinOperand::Column(column) => map.serialize_entry("bin", column)?,
                    BinOperand::Expression(expr) => {
                        let sql: IndexMap<&str, &str> = IndexMap::from([("sql", expr.as_str())]);
                        map.serialize_entry("bin", &sql)?;
                    }
                }
                if let Some(n) = steps {
                    map.serialize_entry("steps", n)?;
                }
                map.end()
            }
            // And likewise back to `{y: -x, limit: n}`. The `-` is written
            // only when the lift read one, and `limit:` only when the spec
            // carried one, so a re-serialised spec gains no key it never had.
            SpecValue::Sort {
                channel,
                by,
                descending,
                limit,
            } => {
                let mut map = s.serialize_map(Some(1 + usize::from(limit.is_some())))?;
                let sign = if *descending { "-" } else { "" };
                map.serialize_entry(channel, &format!("{sign}{by}"))?;
                if let Some(n) = limit {
                    map.serialize_entry("limit", n)?;
                }
                map.end()
            }
        }
    }
}

struct SerValueOrParamRef<'a>(&'a ValueOrParamRef<SpecValue>);

impl Serialize for SerValueOrParamRef<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            ValueOrParamRef::Value(v) => SerSpecValue(v).serialize(s),
            ValueOrParamRef::Param(r) => s.serialize_str(&r.to_wire()),
        }
    }
}

fn emit_component_into<S>(map: &mut S, c: &Component) -> Result<(), S::Error>
where
    S: SerializeMap,
{
    match c {
        Component::Plot(p) => {
            let items: Vec<SerComponent> = p.items.iter().map(SerComponent).collect();
            map.serialize_entry("plot", &items)?;
            for (k, v) in &p.attributes {
                // `colorScheme: meridian` is Brightfield-local sugar
                // (DEV-0004): export expands it to explicit `colorRange`
                // stops so the emitted spec stays vanilla-Mosaic-portable.
                // With an explicit colorRange ALSO present the sugar is
                // dropped instead (never emit a duplicate key; the explicit
                // range already wins consumption-side).
                if k == "colorScheme" && matches!(v, SpecValue::String(s) if s == "meridian") {
                    if !p.attributes.contains_key("colorRange") {
                        map.serialize_entry("colorRange", &MERIDIAN_COLOR_RANGE_HEX)?;
                    }
                    continue;
                }
                map.serialize_entry(k, &SerSpecValue(v))?;
            }
        }
        Component::HConcat(c) => {
            if let Some(title) = &c.title {
                map.serialize_entry("title", title)?;
            }
            let items: Vec<SerComponent> = c.items.iter().map(SerComponent).collect();
            map.serialize_entry("hconcat", &items)?;
        }
        Component::VConcat(c) => {
            if let Some(title) = &c.title {
                map.serialize_entry("title", title)?;
            }
            let items: Vec<SerComponent> = c.items.iter().map(SerComponent).collect();
            map.serialize_entry("vconcat", &items)?;
        }
        Component::HSpace(sp) => {
            map.serialize_entry("hspace", &SerSpecValue(&sp.value))?;
        }
        Component::VSpace(sp) => {
            map.serialize_entry("vspace", &SerSpecValue(&sp.value))?;
        }
        Component::Legend(l) => {
            map.serialize_entry("legend", l.channel.wire_name())?;
            for (k, v) in &l.options {
                map.serialize_entry(k, &SerValueOrParamRef(v))?;
            }
        }
        Component::Mark(m) => {
            map.serialize_entry("mark", m.kind.wire_name())?;
            if let Some(data) = &m.data {
                map.serialize_entry("data", &SerMarkData(data))?;
            }
            for (k, v) in &m.options {
                map.serialize_entry(k, &SerValueOrParamRef(v))?;
            }
        }
        Component::Interactor(i) => {
            map.serialize_entry("select", i.kind.wire_name())?;
            for (k, v) in &i.options {
                map.serialize_entry(k, &SerValueOrParamRef(v))?;
            }
        }
        Component::Input(inp) => {
            map.serialize_entry("input", inp.kind.wire_name())?;
            if let Some(ref pr) = inp.as_param {
                map.serialize_entry("as", &pr.to_wire())?;
            }
            if let Some(ref src) = inp.from_source {
                map.serialize_entry("from", src)?;
            }
            if let Some(ref pr) = inp.filter_by {
                map.serialize_entry("filterBy", &pr.to_wire())?;
            }
            for (k, v) in &inp.options {
                map.serialize_entry(k, &SerValueOrParamRef(v))?;
            }
        }
    }
    Ok(())
}

struct SerComponent<'a>(&'a Component);

impl Serialize for SerComponent<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(None)?;
        emit_component_into(&mut map, self.0)?;
        map.end()
    }
}

struct SerMarkData<'a>(&'a MarkData);

impl Serialize for SerMarkData<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            MarkData::From {
                source,
                filter_by,
                extras,
            } => {
                let mut map = s.serialize_map(None)?;
                map.serialize_entry("from", source)?;
                if let Some(r) = filter_by {
                    map.serialize_entry("filterBy", &r.to_wire())?;
                }
                for (k, v) in extras {
                    map.serialize_entry(k, &SerSpecValue(v))?;
                }
                map.end()
            }
            MarkData::Inline(rows) => {
                let mut seq = s.serialize_seq(Some(rows.len()))?;
                for r in rows {
                    seq.serialize_element(&SerSpecValue(r))?;
                }
                seq.end()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{parse_spec, Format};
    use super::*;
    use crate::ast::{ParamRef, SpecValue};

    #[test]
    fn paramref_serialises_to_dollar_form() {
        // Round-trip a SpecValue::Param through YAML and confirm "$foo" shape.
        let v = SpecValue::Param(ParamRef::new("foo"));
        let s = serde_yaml::to_string(&SerSpecValue(&v)).unwrap();
        assert!(s.contains("$foo"));
    }

    #[test]
    fn ast_round_trip_idempotent() {
        let src = r#"
meta:
  title: rt
params:
  brush:
    select: crossfilter
plot:
  - mark: dot
    x: a
    y: b
    filterBy: $brush
"#;
        let a = parse_spec(src, Format::Yaml).expect("first parse");
        let serialised = serde_yaml::to_string(&a.spec).expect("serialise");
        let b = parse_spec(&serialised, Format::Yaml).expect("second parse");
        assert_eq!(a.spec, b.spec);
    }

    // --- design phase 4 PR B: `colorScheme: meridian` export expansion ---

    /// `colorScheme: meridian` is Brightfield-local sugar (DEV-0004): export
    /// expands it to the explicit 13-stop `colorRange`, so the emitted spec
    /// stays vanilla-Mosaic-portable. Portable scheme names pass through.
    #[test]
    fn dsb_serialise_expands_meridian_scheme_to_color_range() {
        let src = "\
data:
  t: { file: data/t.parquet }
plot:
  - mark: raster
    data: { from: t }
    x: u
    y: v
colorScheme: meridian
";
        let spec = parse_spec(src, Format::Yaml).expect("parses").spec;
        let out = serialise_spec(&spec).expect("serialises");
        assert!(
            !out.contains("colorScheme"),
            "the Brightfield-local scheme name must not be exported:\n{out}"
        );
        assert!(out.contains("colorRange"), "expanded to colorRange:\n{out}");
        for stop in [MERIDIAN_COLOR_RANGE_HEX[0], MERIDIAN_COLOR_RANGE_HEX[12]] {
            assert!(
                out.contains(stop),
                "colorRange carries the ramp stop {stop}:\n{out}"
            );
        }
        // The expansion re-parses cleanly (the export is consumable).
        let reparsed = parse_spec(&out, Format::Yaml).expect("expanded export re-parses");
        let plots = crate::layout::collect_plot_nodes(&reparsed.spec);
        let (_, node) = plots.first().expect("one plot");
        assert!(
            matches!(node.attributes.get("colorRange"), Some(SpecValue::Array(a)) if a.len() == 13),
            "re-parsed export carries the 13 explicit stops"
        );

        // A portable scheme name is exported unchanged.
        let portable = src.replace("meridian", "viridis");
        let spec2 = parse_spec(&portable, Format::Yaml).expect("parses").spec;
        let out2 = serialise_spec(&spec2).expect("serialises");
        assert!(
            out2.contains("colorScheme: viridis") && !out2.contains("colorRange"),
            "portable scheme names pass through untouched:\n{out2}"
        );
    }

    /// With an explicit `colorRange` ALSO present, the sugar is dropped
    /// instead of expanded — never a duplicate `colorRange` key.
    #[test]
    fn dsb_serialise_meridian_with_explicit_color_range_drops_sugar() {
        let src = "\
data:
  t: { file: data/t.parquet }
plot:
  - mark: raster
    data: { from: t }
    x: u
    y: v
colorScheme: meridian
colorRange: ['#000000', '#ffffff']
";
        let spec = parse_spec(src, Format::Yaml).expect("parses").spec;
        let out = serialise_spec(&spec).expect("serialises");
        assert!(!out.contains("colorScheme"), "sugar dropped:\n{out}");
        assert_eq!(
            out.matches("colorRange").count(),
            1,
            "exactly one colorRange key:\n{out}"
        );
        assert!(
            out.contains("#000000") && !out.contains(MERIDIAN_COLOR_RANGE_HEX[0]),
            "the author's explicit range wins:\n{out}"
        );
    }
}
