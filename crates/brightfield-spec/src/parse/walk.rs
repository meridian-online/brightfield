//! YAML/JSON value walker turning raw documents into the typed Mosaic AST
//! and collecting plot, mark, and interactor parse warnings.

use indexmap::IndexMap;

use crate::ast::{
    selections_holding, AggregateFunc, Component, ConcatNode, Config, DataSource, DataSourceKind,
    Input, Interactor, LegendNode, Mark, MarkData, Meta, ParamNode, ParamRef, PlotDefaults,
    PlotNode, SelectionNode, SpaceNode, Spec, SpecValue, ValueOrParamRef,
};
use crate::error::{NameSurface, ParseError};
use crate::transform::{read_channel, takes_aggregate, ChannelMap, ComputedChannel, TransformName};
use crate::vocab::{
    ImplStatus, InputKind, InteractorKind, LegendChannel, MarkKind, SelectionResolution,
};

use super::transforms::{
    banded_aggregate, binned_histogram, consumed_option_shape_is_readable, inline_source_columns,
    is_drawn_unasked, mark_sort, row_sort_is_readable, shadowed_colour, InlineColumns,
    AGGREGATE_CHANNEL_FIELDS, CHANNEL_TRANSFORM_KEYS, NOT_CHANNEL_FIELDS, RENDERED_CHANNEL_FIELDS,
};
use super::{
    dollar_ident, is_regions_off, maybe_lift, string_to_spec_value, version_matches,
    written_value_text, ChartRef, ParseWarning, LIFT_SURFACE_FIELDS, REGIONS_KEY,
};

// ---------------------------------------------------------------------------
// Walker: Value → typed AST
// ---------------------------------------------------------------------------

#[derive(Default)]
pub(super) struct Walker {
    pub(super) warnings: Vec<ParseWarning>,
    /// Column names per INLINE data source — the only schema a spec carries in
    /// itself. Harvested from the raw document before anything is walked,
    /// because YAML key order is the author's and `plot:` may precede `data:`.
    /// See `inline_source_columns`.
    inline_columns: InlineColumns,
    /// `plotDefaults:` — set on `self`, in addition to the `Spec` being
    /// built, so `walk_plot` can read it: the per-key loop over the root
    /// map in `walk_spec` finishes before `walk_component` walks into any
    /// plot, regardless of where `plotDefaults:` sits in the file, so this
    /// is fully populated (or left empty) by the time a plot is walked.
    plot_defaults: PlotDefaults,
    /// What each param holds as the file starts, for an option that is given
    /// through one. Filled before the first mark is walked.
    params: IndexMap<String, ParamNode>,
    /// The component path of the node being walked, one segment per level:
    /// `root`, then `vconcat[i]` / `hconcat[i]`. Joined with `/` it is the path
    /// [`crate::layout::collect_plot_nodes`] gives the same plot, so a warning
    /// that names a plot names it where a caller would find it.
    component_path: Vec<String>,
    /// Each plot's own unread axis key, as the index of its warning in
    /// `warnings` and the component path of the plot that wrote it. A key a
    /// plot inherits from `plotDefaults:` is not here: it is read before the
    /// defaults are filled in, and named once at `plotDefaults:`.
    pub(super) pending_unread_axis: Vec<(usize, String)>,
}

impl Walker {
    pub(super) fn walk_spec(&mut self, v: &serde_yaml::Value) -> Result<Spec, ParseError> {
        let map = match v {
            serde_yaml::Value::Null => return Ok(Spec::default()),
            serde_yaml::Value::Mapping(m) => m,
            _ => {
                return Err(ParseError::SchemaViolation {
                    path: String::new(),
                    detail: "root must be a mapping".into(),
                    span: None,
                })
            }
        };

        // Before the walk, not during it: a mark's colour/column disambiguation
        // needs the schema of a source that may be declared further down the
        // file than the mark that reads it.
        self.inline_columns = inline_source_columns(map);

        let mut spec = Spec::default();
        let mut root_map = serde_yaml::Mapping::new();

        for (k, val) in map {
            let key = match k.as_str() {
                Some(s) => s,
                None => continue,
            };
            match key {
                "meta" => spec.meta = Some(self.walk_meta(val)?),
                "data" => spec.data = self.walk_data_block(val)?,
                "params" => spec.params = self.walk_params_block(val)?,
                "config" => spec.config = Config(self.walk_open_map(val, "config")?),
                "plotDefaults" => {
                    let defaults = PlotDefaults(self.walk_open_map(val, "plotDefaults")?);
                    // A default is merged into each plot AFTER `walk_plot`'s own
                    // per-attribute checks, so a malformed attribute written
                    // here would reach the plots that inherit it and be dropped
                    // without a word. Name it once, where it is declared.
                    for key in PLOT_LABEL_KEYS {
                        if defaults.get(key).is_some_and(|v| {
                            !matches!(
                                v,
                                SpecValue::String(_) | SpecValue::Null | SpecValue::Param(_)
                            )
                        }) {
                            self.warnings.push(ParseWarning::NonStringLabel {
                                attribute: key.to_string(),
                            });
                        }
                    }
                    for key in PLOT_TICK_COUNT_KEYS {
                        if defaults
                            .get(key)
                            .is_some_and(|v| !is_tick_count_or_deferred(v))
                        {
                            self.warnings.push(ParseWarning::InvalidTickCount {
                                attribute: key.to_string(),
                            });
                        }
                    }
                    for key in PLOT_TICK_FORMAT_KEYS {
                        if let Some(v) = defaults.get(key) {
                            self.warn_tick_format(key, v);
                        }
                    }
                    for key in PLOT_COLOUR_KEYS {
                        if let Some(v) = defaults.get(key) {
                            self.warn_colour_key(key, v);
                        }
                    }
                    for key in PLOT_GRID_KEYS {
                        if defaults
                            .get(key)
                            .is_some_and(|v| !is_grid_switch_or_deferred(v))
                        {
                            self.warnings.push(ParseWarning::InvalidGridSwitch {
                                attribute: key.to_string(),
                            });
                        }
                    }
                    for key in PLOT_AXIS_END_KEYS {
                        if defaults
                            .get(key)
                            .is_some_and(|v| !is_axis_end_switch_or_deferred(v))
                        {
                            self.warnings.push(ParseWarning::InvalidAxisEndSwitch {
                                attribute: key.to_string(),
                            });
                        }
                    }
                    for key in PLOT_AXIS_REVERSE_KEYS {
                        if defaults
                            .get(key)
                            .is_some_and(|v| !is_axis_reverse_switch_or_deferred(v))
                        {
                            self.warnings.push(ParseWarning::InvalidAxisReverseSwitch {
                                attribute: key.to_string(),
                            });
                        }
                    }
                    for (key, value) in defaults.iter() {
                        self.warn_scale_setting(key, value);
                    }
                    // `regions` is a plot's own key, so it is named and kept
                    // out of the bag each plot fills its unset keys from; the
                    // spec's own `plotDefaults:` keeps it as written.
                    let mut inherited = defaults.clone();
                    if let Some(v) = inherited.0.shift_remove(REGIONS_KEY) {
                        self.warnings.push(ParseWarning::RegionsOnPlotDefaults {
                            value: written_value_text(&v),
                        });
                    }
                    // An axis attribute no resolver reads is named here, once,
                    // for the same reason: each plot that inherits it would
                    // otherwise drop it in silence.
                    for attribute in crate::axis_vocabulary::unread_axis_attributes(
                        defaults.iter().map(|(key, _)| key.as_str()),
                        crate::axis_vocabulary::SCHEMA_AXIS_ATTRIBUTES,
                    ) {
                        self.warnings.push(ParseWarning::UnreadAxisAttribute {
                            attribute: attribute.to_string(),
                            plot: ChartRef::PlotDefaults,
                        });
                    }
                    for name in defaults.keys() {
                        self.note_setting_left_out(name);
                        if crate::support::is_unread_plot_setting(name) {
                            self.warnings.push(ParseWarning::UnreadPlotSetting {
                                attribute: name.clone(),
                                plot: ChartRef::PlotDefaults,
                            });
                        }
                    }
                    self.plot_defaults = inherited;
                    spec.plot_defaults = defaults;
                }
                _ => {
                    // Anything else is a root-level component key (plot, vconcat,
                    // hconcat, hspace, vspace, legend, or a mark discriminator).
                    root_map.insert(k.clone(), val.clone());
                }
            }
        }

        self.params.clone_from(&spec.params);
        if !root_map.is_empty() {
            let root_value = serde_yaml::Value::Mapping(root_map);
            self.component_path.push("root".to_string());
            spec.root = Some(self.walk_component(&root_value)?);
            self.component_path.pop();
        }

        // Version mismatch warning (major.minor only).
        if let Some(meta) = &spec.meta {
            if let Some(declared) = &meta.version {
                if !version_matches(declared) {
                    self.warnings.push(ParseWarning::VersionMismatch {
                        declared: declared.clone(),
                        supported: crate::SUPPORTED_MOSAIC_VERSION,
                    });
                }
            }
        }

        Ok(spec)
    }

    fn walk_meta(&mut self, v: &serde_yaml::Value) -> Result<Meta, ParseError> {
        let map = match v {
            serde_yaml::Value::Mapping(m) => m,
            _ => {
                return Err(ParseError::SchemaViolation {
                    path: "meta".into(),
                    detail: "meta must be a mapping".into(),
                    span: None,
                })
            }
        };
        let mut meta = Meta::default();
        for (k, val) in map {
            let key = k.as_str().unwrap_or("");
            match key {
                "title" => meta.title = val.as_str().map(str::to_string),
                "description" => meta.description = val.as_str().map(str::to_string),
                "version" => meta.version = val.as_str().map(str::to_string),
                other => {
                    // Detour 2026-04-20: Corpus totality evidence (20/54 files
                    // declare `meta.credit`; one uses `meta.descriptions`)
                    // forced narrowing meta strictness further. We accept
                    // unknown meta keys as a non-fatal warning rather than
                    // fail the corpus. Typed accessors remain for
                    // title/description/version.
                    self.warnings.push(ParseWarning::UnknownOption {
                        path: "meta".into(),
                        key: other.to_string(),
                    });
                }
            }
            // Strict-context $param detection on string fields (applies to
            // both typed and unknown scalar fields under meta).
            if let Some(s) = val.as_str() {
                if let Some(name) = dollar_ident(s) {
                    return Err(ParseError::StrictContextUnresolvedRef {
                        field_path: format!("meta.{key}"),
                        name: name.to_string(),
                        span: None,
                    });
                }
            }
        }
        Ok(meta)
    }

    fn walk_open_map(
        &mut self,
        v: &serde_yaml::Value,
        head: &str,
    ) -> Result<IndexMap<String, SpecValue>, ParseError> {
        let map = match v {
            serde_yaml::Value::Mapping(m) => m,
            _ => {
                return Err(ParseError::SchemaViolation {
                    path: head.into(),
                    detail: format!("{head} must be a mapping"),
                    span: None,
                })
            }
        };
        let mut out = IndexMap::new();
        for (k, val) in map {
            let key = k
                .as_str()
                .ok_or_else(|| ParseError::SchemaViolation {
                    path: head.into(),
                    detail: "non-string key".into(),
                    span: None,
                })?
                .to_string();
            // Strict $param detection on scalar string fields under open heads
            // (constraint #4e still says strict-context detection fires on
            // string-typed fields under meta/config/plotDefaults).
            if let Some(s) = val.as_str() {
                if let Some(name) = dollar_ident(s) {
                    return Err(ParseError::StrictContextUnresolvedRef {
                        field_path: format!("{head}.{key}"),
                        name: name.to_string(),
                        span: None,
                    });
                }
            }
            out.insert(key, self.spec_value(val));
        }
        Ok(out)
    }

    fn walk_data_block(
        &mut self,
        v: &serde_yaml::Value,
    ) -> Result<IndexMap<String, DataSource>, ParseError> {
        let map = match v {
            serde_yaml::Value::Mapping(m) => m,
            _ => {
                return Err(ParseError::SchemaViolation {
                    path: "data".into(),
                    detail: "data must be a mapping".into(),
                    span: None,
                })
            }
        };
        let mut out = IndexMap::new();
        for (k, val) in map {
            let name = k
                .as_str()
                .ok_or_else(|| ParseError::MalformedDataDef {
                    span: None,
                    detail: "non-string data source name".into(),
                })?
                .to_string();
            out.insert(name, self.walk_data_source(val)?);
        }
        Ok(out)
    }

    fn walk_data_source(&mut self, v: &serde_yaml::Value) -> Result<DataSource, ParseError> {
        match v {
            serde_yaml::Value::String(s) => Ok(DataSource {
                kind: DataSourceKind::Shorthand(s.clone()),
                extras: IndexMap::new(),
            }),
            serde_yaml::Value::Sequence(seq) => Ok(DataSource {
                kind: DataSourceKind::InlineRows(seq.iter().map(|x| self.spec_value(x)).collect()),
                extras: IndexMap::new(),
            }),
            serde_yaml::Value::Mapping(m) => {
                let mut extras = IndexMap::new();
                let mut kind: Option<DataSourceKind> = None;
                for (k, val) in m {
                    let key = k.as_str().unwrap_or("").to_string();
                    match key.as_str() {
                        "file" => {
                            if let Some(s) = val.as_str() {
                                kind = Some(DataSourceKind::File(s.to_string()));
                            } else {
                                return Err(ParseError::MalformedDataDef {
                                    span: None,
                                    detail: "data.file must be a string".into(),
                                });
                            }
                        }
                        "query" => {
                            let s = match val {
                                serde_yaml::Value::String(s) => s.clone(),
                                _ => {
                                    return Err(ParseError::MalformedDataDef {
                                        span: None,
                                        detail: "data.query must be a string".into(),
                                    })
                                }
                            };
                            kind = Some(DataSourceKind::Query(s));
                        }
                        "type" => {
                            if let Some(s) = val.as_str() {
                                kind.get_or_insert(DataSourceKind::Typed(s.to_string()));
                            }
                            extras.insert(key, self.spec_value(val));
                        }
                        _ => {
                            extras.insert(key, self.spec_value(val));
                        }
                    }
                }
                // `{ data: [...] }`, alone or with `type: json`, is the long
                // form of an entry that is only its rows, with room for
                // options. Read here, after the loop, because the keys come in
                // any order.
                let holds_rows = match &kind {
                    None => true,
                    Some(DataSourceKind::Typed(name)) => name == "json",
                    Some(_) => false,
                };
                if holds_rows && matches!(extras.get("data"), Some(SpecValue::Array(_))) {
                    if let Some(SpecValue::Array(rows)) = extras.shift_remove("data") {
                        kind = Some(DataSourceKind::InlineRows(rows));
                    }
                }
                Ok(DataSource {
                    kind: kind.unwrap_or(DataSourceKind::Opaque),
                    extras,
                })
            }
            _ => Err(ParseError::MalformedDataDef {
                span: None,
                detail: "data source must be a string, array, or mapping".into(),
            }),
        }
    }

    fn walk_params_block(
        &mut self,
        v: &serde_yaml::Value,
    ) -> Result<IndexMap<String, ParamNode>, ParseError> {
        let map = match v {
            serde_yaml::Value::Mapping(m) => m,
            _ => {
                return Err(ParseError::SchemaViolation {
                    path: "params".into(),
                    detail: "params must be a mapping".into(),
                    span: None,
                })
            }
        };
        let mut out = IndexMap::new();
        for (k, val) in map {
            let name = k
                .as_str()
                .ok_or_else(|| ParseError::MalformedParamDef {
                    name: String::new(),
                    span: None,
                    detail: "non-string param name".into(),
                })?
                .to_string();
            out.insert(name.clone(), self.walk_param(&name, val)?);
        }
        refuse_circular_includes(&out)?;
        Ok(out)
    }

    fn walk_param(&mut self, name: &str, v: &serde_yaml::Value) -> Result<ParamNode, ParseError> {
        if let serde_yaml::Value::Mapping(m) = v {
            if let Some(sel) = m.get(serde_yaml::Value::String("select".into())) {
                let resolution_name =
                    sel.as_str().ok_or_else(|| ParseError::MalformedParamDef {
                        name: name.to_string(),
                        span: None,
                        detail: "select must be a string resolution name".into(),
                    })?;
                let (kind, status) = match SelectionResolution::from_wire(resolution_name) {
                    Some(k) => (k, k.status()),
                    None => {
                        return Err(ParseError::UnknownName {
                            name: resolution_name.to_string(),
                            surface: NameSurface::Interactor,
                            span: None,
                        });
                    }
                };
                let mut options = IndexMap::new();
                for (k, val) in m {
                    let key = k.as_str().unwrap_or("").to_string();
                    if key == "select" {
                        continue;
                    }
                    options.insert(key, self.spec_value(val));
                }
                return Ok(ParamNode::Selection(SelectionNode {
                    select: kind,
                    status,
                    options,
                }));
            }
        }
        Ok(ParamNode::Value(self.spec_value(v)))
    }

    fn walk_component(&mut self, v: &serde_yaml::Value) -> Result<Component, ParseError> {
        let map = match v {
            serde_yaml::Value::Mapping(m) => m,
            _ => {
                return Err(ParseError::SchemaViolation {
                    path: "<component>".into(),
                    detail: "component must be a mapping".into(),
                    span: None,
                })
            }
        };

        // Discriminator precedence per Mosaic: plot | vconcat | hconcat |
        // hspace | vspace | legend | mark | input | select (interactor).
        // `input` precedes `select` so a slider carrying `select: interval`
        // or `select: point` parses as an input widget with a page placement.
        let has = |k: &str| -> Option<&serde_yaml::Value> {
            map.get(serde_yaml::Value::String(k.into()))
        };

        if let Some(items) = has("plot") {
            return Ok(Component::Plot(self.walk_plot(items, map)?));
        }
        if let Some(items) = has("vconcat") {
            return Ok(Component::VConcat(self.walk_concat(items, map, "vconcat")?));
        }
        if let Some(items) = has("hconcat") {
            return Ok(Component::HConcat(self.walk_concat(items, map, "hconcat")?));
        }
        if let Some(val) = has("hspace") {
            return Ok(Component::HSpace(SpaceNode {
                value: self.spec_value(val),
            }));
        }
        if let Some(val) = has("vspace") {
            return Ok(Component::VSpace(SpaceNode {
                value: self.spec_value(val),
            }));
        }
        if let Some(channel_val) = has("legend") {
            return Ok(Component::Legend(self.walk_legend(channel_val, map)?));
        }
        if let Some(mark_name) = has("mark") {
            return Ok(Component::Mark(self.walk_mark(mark_name, map)?));
        }
        if let Some(input_name) = has("input") {
            return Ok(Component::Input(self.walk_input(input_name, map)?));
        }
        if let Some(select_name) = has("select") {
            return Ok(Component::Interactor(
                self.walk_interactor(select_name, map)?,
            ));
        }

        Err(ParseError::SchemaViolation {
            path: "<component>".into(),
            detail: "no recognised discriminator (plot, vconcat, hconcat, hspace, vspace, legend, mark, select, input)".into(),
            span: None,
        })
    }

    fn walk_plot(
        &mut self,
        items: &serde_yaml::Value,
        parent: &serde_yaml::Mapping,
    ) -> Result<PlotNode, ParseError> {
        let seq = match items {
            serde_yaml::Value::Sequence(s) => s,
            _ => {
                return Err(ParseError::SchemaViolation {
                    path: "plot".into(),
                    detail: "plot must be a sequence".into(),
                    span: None,
                })
            }
        };
        let mut plot_items = Vec::with_capacity(seq.len());
        let said_before = self.warnings.len();
        for item in seq {
            plot_items.push(self.walk_component(item)?);
        }
        // Plot-level inset attributes (axis-inset round). Distinct
        // from the mark-level `inset*` names in the attribute allowlist — these
        // resolve into positional-scale range insets.
        const PLOT_INSET_KEYS: [&str; 7] = [
            "inset",
            "xInset",
            "yInset",
            "xInsetLeft",
            "xInsetRight",
            "yInsetTop",
            "yInsetBottom",
        ];
        let mut attributes = IndexMap::new();
        for (k, val) in parent {
            let key = k.as_str().unwrap_or("").to_string();
            if key == "plot" {
                continue;
            }
            let value = self.spec_value(val);
            // A non-numeric inset value degrades to "absent" for range
            // insetting; name it so the author sees the typo. A lifted `$param`
            // is an intentional (recorded) deferral, not a typo — don't warn.
            if PLOT_INSET_KEYS.contains(&key.as_str())
                && !matches!(
                    value,
                    SpecValue::Integer(_) | SpecValue::Float(_) | SpecValue::Param(_)
                )
            {
                self.warnings.push(ParseWarning::NonNumericInset {
                    attribute: key.clone(),
                });
            }
            // A plot-level axis, colour-legend, or plot title attribute. A valid
            // label is a string (override), or `null` / `""` (suppress); a
            // lifted `$param` is a recorded deferral. Anything else (number,
            // boolean, …) degrades to the derived title — name it so the author
            // sees the typo rather than silently losing the label.
            if PLOT_LABEL_KEYS.contains(&key.as_str())
                && !matches!(
                    value,
                    SpecValue::String(_) | SpecValue::Null | SpecValue::Param(_)
                )
            {
                self.warnings.push(ParseWarning::NonStringLabel {
                    attribute: key.clone(),
                });
            }
            // A plot-level tick-count attribute (`xTicks`, `yTicks`) that is
            // not a literal whole number above zero degrades to the axis's
            // default tick count; name it so the author sees the typo. A
            // lifted `$param` is a recorded deferral, not a typo — don't warn,
            // mirroring the inset and label checks above.
            if PLOT_TICK_COUNT_KEYS.contains(&key.as_str()) && !is_tick_count_or_deferred(&value) {
                self.warnings.push(ParseWarning::InvalidTickCount {
                    attribute: key.clone(),
                });
            }
            // A plot-level tick-format attribute (`xTickFormat`, `yTickFormat`)
            // that is no number format and no date format, or a date format with
            // a directive this build does not read, degrades to the axis's
            // default tick text; name it, with what was written. A `$param` and
            // `null` are deferrals, not typos.
            if PLOT_TICK_FORMAT_KEYS.contains(&key.as_str()) {
                self.warn_tick_format(&key, &value);
            }
            // A plot-level colour attribute (`colorScheme`, `colorScale`,
            // `colorPivot`, `colorReverse`, `colorN`) this build cannot draw is
            // drawn as if it were absent; name it, with what was written. A
            // `$param` and `null` are deferrals, not typos.
            if PLOT_COLOUR_KEYS.contains(&key.as_str()) {
                self.warn_colour_key(&key, &value);
            }
            // `log`, `quantile`, a power, a symmetric logarithm and the scales
            // that diverge along one of them are drawn by a dot and the specialist
            // marks that take a dot's colours, and by a geo mark but for the
            // diverging ones; a plot whose marks are
            // others (a raster, a heatmap, a cell, a hexbin) keeps
            // its linear ramp, so name the value there as before it was drawn.
            if key == "colorScale"
                && matches!(&value, SpecValue::String(name) if bends_a_colour_scale(name))
            {
                let marks: Vec<MarkKind> = plot_items
                    .iter()
                    .filter_map(|c| match c {
                        Component::Mark(m) => Some(m.kind),
                        _ => None,
                    })
                    .collect();
                let hexbin_too = !matches!(&value, SpecValue::String(name)
                    if name == "log" || name == "quantile" || name.starts_with("diverging"));
                let diverges =
                    matches!(&value, SpecValue::String(name) if name.starts_with("diverging"));
                let draws = marks.iter().any(|k| {
                    (hexbin_too && *k == MarkKind::Hexbin)
                        || (!diverges && *k == MarkKind::Geo)
                        || matches!(
                            k,
                            MarkKind::Dot
                                | MarkKind::DotX
                                | MarkKind::DotY
                                | MarkKind::Circle
                                | MarkKind::Hexagon
                                | MarkKind::WaffleX
                                | MarkKind::WaffleY
                                | MarkKind::Vector
                                | MarkKind::VectorX
                                | MarkKind::VectorY
                                | MarkKind::Spike
                                | MarkKind::Voronoi
                                | MarkKind::VoronoiMesh
                                | MarkKind::DelaunayMesh
                                | MarkKind::DelaunayLink
                                | MarkKind::Hull
                                | MarkKind::DenseLine
                                | MarkKind::RasterTile
                        )
                });
                if !marks.is_empty() && !draws {
                    self.warnings.push(ParseWarning::UnreadColourKey {
                        attribute: key.clone(),
                        value: written_value_text(&value),
                    });
                }
            }
            // A plot-level gridline attribute (`grid`, `xGrid`, `yGrid`) that is
            // no literal `true` or `false` is ignored and the plot draws its
            // default gridlines; name it so the author sees the typo. A lifted
            // `$param` is a recorded deferral, not a typo — don't warn.
            if PLOT_GRID_KEYS.contains(&key.as_str()) && !is_grid_switch_or_deferred(&value) {
                self.warnings.push(ParseWarning::InvalidGridSwitch {
                    attribute: key.clone(),
                });
            }
            // A plot-level axis-end attribute (`xZero`, `xNice`, `yZero`,
            // `yNice`) that is no literal `true` or `false` is ignored and the
            // axis starts and ends where it does without it; name it so the
            // author sees the typo. A lifted `$param` is a recorded deferral,
            // not a typo — don't warn.
            if PLOT_AXIS_END_KEYS.contains(&key.as_str()) && !is_axis_end_switch_or_deferred(&value)
            {
                self.warnings.push(ParseWarning::InvalidAxisEndSwitch {
                    attribute: key.clone(),
                });
            }
            // A plot-level axis-reverse attribute (`xReverse`, `yReverse`) that
            // is no literal `true` or `false` is ignored and the axis runs the
            // way it does without it; name it so the author sees the typo. A
            // lifted `$param` is a recorded deferral, not a typo — don't warn.
            if PLOT_AXIS_REVERSE_KEYS.contains(&key.as_str())
                && !is_axis_reverse_switch_or_deferred(&value)
            {
                self.warnings.push(ParseWarning::InvalidAxisReverseSwitch {
                    attribute: key.clone(),
                });
            }
            self.warn_scale_setting(&key, &value);
            // A plot-level `projectionType` that names a projection v1 can't
            // render (or a non-string value) is not drawn through: a `geo` mark
            // falls back to the default equirectangular fit and a `dot` mark to
            // an unprojected scatter — name it so the author sees the
            // unsupported projection. A lifted `$param` is a recorded deferral.
            if key == "projectionType" {
                self.warn_unknown_projection(&value);
            }
            if key == REGIONS_KEY {
                self.warn_regions_switch(&value);
            }
            attributes.insert(key, value);
        }
        // The axis attributes this plot sets itself and no resolver reads,
        // taken before `plotDefaults:` fills in the rest: an inherited key was
        // named once, under `plotDefaults:`, and is not named again here.
        let unread: Vec<String> = crate::axis_vocabulary::unread_axis_attributes(
            attributes.keys().map(String::as_str),
            crate::axis_vocabulary::SCHEMA_AXIS_ATTRIBUTES,
        )
        .into_iter()
        .map(str::to_string)
        .collect();
        let unread_settings: Vec<String> = attributes
            .keys()
            .filter(|key| crate::support::is_unread_plot_setting(key))
            .cloned()
            .collect();
        for key in attributes.keys() {
            self.note_setting_left_out(key);
        }
        let own_margins: Vec<String> = attributes
            .keys()
            .filter(|key| key.starts_with("margin"))
            .cloned()
            .collect();
        // `plotDefaults:` fills in whatever this plot left unset — key-agnostic,
        // the whole bag, not a chosen few — so a value already on the plot
        // always wins over the same key's default.
        for (key, value) in self.plot_defaults.iter() {
            attributes
                .entry(key.clone())
                .or_insert_with(|| value.clone());
        }
        // A margin has two spellings, and the later in one block stands. The
        // inherited ones go before the plot's own, whose sides then stand.
        for (key, value) in self.plot_defaults.iter().rev() {
            if key.starts_with("margin") && !own_margins.contains(key) {
                attributes.shift_insert(0, key.clone(), value.clone());
            }
        }
        let node = PlotNode {
            items: plot_items,
            attributes,
        };
        self.keep_quiet_of_picked_channels(&node, said_before);
        // Named once the walk is done, when the plot's place among the file's
        // plots is known and it can be called by its label. The origin written
        // here is a placeholder `resolve_unread_axis_origins` replaces.
        if !unread.is_empty() || !unread_settings.is_empty() {
            let path = self.component_path.join("/");
            for attribute in unread_settings {
                self.pending_unread_axis
                    .push((self.warnings.len(), path.clone()));
                self.warnings.push(ParseWarning::UnreadPlotSetting {
                    attribute,
                    plot: ChartRef::ThisChart,
                });
            }
            for attribute in unread {
                self.pending_unread_axis
                    .push((self.warnings.len(), path.clone()));
                self.warnings.push(ParseWarning::UnreadAxisAttribute {
                    attribute,
                    plot: ChartRef::ThisChart,
                });
            }
        }
        self.warn_plot_projection(&node);
        self.warn_plot_split(&node);
        Ok(node)
    }

    /// Take back, from the warnings after the first `said_before`, that a mark's
    /// channel is not read where a click, a hover or a region of the same plot
    /// reads it: `z: shop` on a dot is the column a region with `channels: [z]`
    /// filters by.
    fn keep_quiet_of_picked_channels(&mut self, plot: &PlotNode, said_before: usize) {
        let picked: Vec<String> = plot
            .items
            .iter()
            .filter_map(|item| match item {
                Component::Interactor(i)
                    if crate::analysis::BrushKind::from_interactor_kind(i.kind)
                        .is_some_and(crate::analysis::BrushKind::picks_elements) =>
                {
                    crate::analysis::pick_channels(i)
                }
                _ => None,
            })
            .flatten()
            .collect();
        let said = self.warnings.split_off(said_before);
        self.warnings.extend(said.into_iter().filter(|warning| {
            let ParseWarning::UnconsumedMarkOption { mark, key } = warning else {
                return true;
            };
            let read = picked.contains(key)
                && plot.items.iter().any(|item| {
                    matches!(item, Component::Mark(m) if m.kind.wire_name() == mark.as_str()
                        && crate::analysis::picked_field(
                            m,
                            key,
                            &crate::layout::resolve_mark_facets(m, plot),
                        )
                        .is_some())
                });
            !read
        }));
    }

    /// Name what a plot's `fx` / `fy` split does not do: the split itself, on
    /// a plot that cannot be drawn as small charts
    /// ([`crate::layout::plot_can_split`]), and otherwise the drag or click
    /// that filters, which `crate::analysis::build_brushable_bindings` leaves
    /// out of a split plot.
    fn warn_plot_split(&mut self, node: &PlotNode) {
        if !crate::layout::plot_can_split(node) {
            for item in &node.items {
                let Component::Mark(mark) = item else {
                    continue;
                };
                if mark.status != ImplStatus::Implemented {
                    continue;
                }
                let named = crate::layout::named_mark_facets(mark);
                for (key, column) in [("fx", named.fx), ("fy", named.fy)] {
                    if column.is_some() {
                        self.warnings.push(ParseWarning::UnconsumedMarkOption {
                            mark: mark.kind.wire_name().to_string(),
                            key: key.to_string(),
                        });
                    }
                }
            }
            return;
        }
        if !crate::layout::plot_is_split(node) {
            return;
        }
        for item in &node.items {
            if let Component::Interactor(interactor) = item {
                if crate::analysis::BrushKind::from_interactor_kind(interactor.kind).is_some() {
                    self.warnings.push(ParseWarning::BrushOnSplitPlot {
                        interactor: interactor.kind.wire_name().to_string(),
                    });
                }
            }
        }
    }

    /// Name what a plot's `projectionType` costs the items inside it.
    ///
    /// A projection is a PLOT attribute and it replaces the plot's x and y
    /// scales, so it is not a per-mark decision and the marks cannot each answer
    /// it differently. Three consequences, and an author is told about each
    /// rather than shown a picture that quietly means something else:
    ///
    /// - a mark whose kind cannot project ([`MarkKind::draws_through_a_projection`])
    ///   is not drawn, because its degrees would land arbitrarily on axes in the
    ///   projection's planar units;
    /// - a mark asking for `aspectRatio: 1` has already had that question
    ///   answered, better, by the projection;
    /// - an interval brush over a projection whose axes do not invert
    ///   separately is not installed, because its `BETWEEN` bounds would be
    ///   bounds nobody swept.
    ///
    /// Runs over the built [`PlotNode`] rather than over the YAML, so it asks
    /// [`crate::layout::resolve_projection`] — the same function the renderer
    /// asks — instead of re-reading the attribute here.
    fn warn_plot_projection(&mut self, node: &PlotNode) {
        let Some(projection) = crate::layout::resolve_projection(node) else {
            return;
        };
        let name = match node.attributes.get("projectionType") {
            Some(SpecValue::String(s)) => s.clone(),
            _ => String::new(),
        };
        for item in &node.items {
            match item {
                Component::Mark(mark) => {
                    if mark.status != ImplStatus::Implemented {
                        continue;
                    }
                    if !mark.kind.draws_through_a_projection() {
                        self.warnings.push(ParseWarning::MarkCannotProject {
                            mark: mark.kind.wire_name().to_string(),
                            projection: name.clone(),
                        });
                        continue;
                    }
                    let asks_aspect = matches!(
                        mark.options.get("aspectRatio"),
                        Some(ValueOrParamRef::Value(SpecValue::Integer(1)))
                    ) || matches!(
                        mark.options.get("aspectRatio"),
                        Some(ValueOrParamRef::Value(SpecValue::Float(f))) if (*f - 1.0).abs() < f64::EPSILON
                    );
                    if asks_aspect {
                        self.warnings.push(ParseWarning::AspectRatioWithProjection {
                            mark: mark.kind.wire_name().to_string(),
                        });
                    }
                }
                Component::Interactor(interactor) => {
                    let is_interval = matches!(
                        interactor.kind,
                        InteractorKind::IntervalX
                            | InteractorKind::IntervalY
                            | InteractorKind::IntervalXY
                    );
                    if is_interval && !projection.axes_invert_separately() {
                        self.warnings
                            .push(ParseWarning::IntervalBrushUnderCurvedProjection {
                                interactor: interactor.kind.wire_name().to_string(),
                                projection: name.clone(),
                            });
                    }
                }
                _ => {}
            }
        }
    }

    fn walk_concat(
        &mut self,
        items: &serde_yaml::Value,
        parent: &serde_yaml::Mapping,
        kind: &str,
    ) -> Result<ConcatNode, ParseError> {
        let seq = match items {
            serde_yaml::Value::Sequence(s) => s,
            _ => {
                return Err(ParseError::SchemaViolation {
                    path: "vconcat|hconcat".into(),
                    detail: "concat value must be a sequence".into(),
                    span: None,
                })
            }
        };
        let title = match parent.get(serde_yaml::Value::String("title".into())) {
            None => None,
            Some(val) => match self.spec_value(val) {
                SpecValue::String(s) if !s.is_empty() => Some(s),
                SpecValue::String(_) | SpecValue::Null | SpecValue::Param(_) => None,
                _ => {
                    self.warnings.push(ParseWarning::NonStringLabel {
                        attribute: "title".to_string(),
                    });
                    None
                }
            },
        };
        let mut out = Vec::with_capacity(seq.len());
        for (i, item) in seq.iter().enumerate() {
            self.component_path.push(format!("{kind}[{i}]"));
            out.push(self.walk_component(item)?);
            self.component_path.pop();
        }
        Ok(ConcatNode { items: out, title })
    }

    fn walk_legend(
        &mut self,
        channel_val: &serde_yaml::Value,
        parent: &serde_yaml::Mapping,
    ) -> Result<LegendNode, ParseError> {
        let name = channel_val
            .as_str()
            .ok_or_else(|| ParseError::SchemaViolation {
                path: "legend".into(),
                detail: "legend value must be a channel name".into(),
                span: None,
            })?;
        let channel = LegendChannel::from_wire(name).ok_or_else(|| ParseError::UnknownName {
            name: name.to_string(),
            surface: NameSurface::LegendChannel,
            span: None,
        })?;
        let status = channel.status();
        if status != ImplStatus::Implemented {
            self.warnings.push(ParseWarning::Unimplemented {
                name: name.to_string(),
                surface: NameSurface::LegendChannel,
                status,
            });
        }
        let mut options = IndexMap::new();
        for (k, val) in parent {
            let key = k.as_str().unwrap_or("").to_string();
            if key == "legend" {
                continue;
            }
            let lifted = self.lift_field(&key, val);
            options.insert(key, lifted);
        }
        Ok(LegendNode {
            channel,
            status,
            options,
        })
    }

    fn walk_mark(
        &mut self,
        mark_name_v: &serde_yaml::Value,
        parent: &serde_yaml::Mapping,
    ) -> Result<Mark, ParseError> {
        let name = mark_name_v
            .as_str()
            .ok_or_else(|| ParseError::SchemaViolation {
                path: "mark".into(),
                detail: "mark discriminator must be a string".into(),
                span: None,
            })?;
        let kind = MarkKind::from_wire(name).ok_or_else(|| ParseError::UnknownName {
            name: name.to_string(),
            surface: NameSurface::Mark,
            span: None,
        })?;
        let status = kind.status();
        if status != ImplStatus::Implemented {
            self.warnings.push(ParseWarning::Unimplemented {
                name: name.to_string(),
                surface: NameSurface::Mark,
                status,
            });
        }

        // Resolved BEFORE the per-key loop, because it is a property of the
        // PAIR: a `bin` is lifted as a histogram's only when the opposite
        // positional channel counts, and vice versa. A half on its own is read
        // by [`Self::lift_transform`] as any other transform. The shadow check sits outside [`binned_histogram`]
        // because it only reports and never changes the lift.
        let histogram = binned_histogram(kind, parent);
        if histogram.is_some() {
            if let Some(shadow) = shadowed_colour(parent, &self.inline_columns) {
                self.warnings.push(ParseWarning::ColourNameShadowsColumn {
                    field: shadow.field.to_string(),
                    name: shadow.name,
                    source: shadow.source,
                });
            }
        }

        // Resolved BEFORE the per-key loop for the same reason the histogram
        // is: an aggregate on `x` is only computable when `y` names a category
        // to group it by, so the decision belongs to the PAIR. The two idioms
        // are disjoint by mark kind — no kind both bins positionally and has a
        // band axis — but the histogram is asked first so that stays true by
        // construction rather than by coincidence.
        let banded = match histogram {
            Some(_) => None,
            None => banded_aggregate(kind, parent),
        };

        // Resolved here rather than in the per-key loop for the same reason:
        // whether `sort: {y: -x}` is computable is decided by the mark KIND,
        // which names which axis is the band and which the value.
        let sort = mark_sort(kind, parent);

        let mut data: Option<MarkData> = None;
        let mut options = IndexMap::new();
        for (k, val) in parent {
            let key = k.as_str().unwrap_or("").to_string();
            if key == "mark" {
                continue;
            }
            if key == "data" {
                data = Some(self.walk_mark_data(val)?);
                continue;
            }
            if let Some(h) = &histogram {
                if key == h.bin_channel {
                    options.insert(
                        key.clone(),
                        ValueOrParamRef::Value(SpecValue::Bin {
                            operand: h.operand.clone(),
                            steps: h.steps,
                        }),
                    );
                    continue;
                }
                if key == h.count_channel {
                    options.insert(
                        key.clone(),
                        ValueOrParamRef::Value(SpecValue::Aggregate {
                            func: AggregateFunc::Count,
                            column: None,
                        }),
                    );
                    continue;
                }
            }
            if let Some(b) = &banded {
                if key == b.value_channel {
                    options.insert(
                        key.clone(),
                        ValueOrParamRef::Value(SpecValue::Aggregate {
                            func: b.func,
                            column: b.column.clone(),
                        }),
                    );
                    continue;
                }
                if let ("text", Some((func, column))) = (key.as_str(), &b.label) {
                    options.insert(
                        key.clone(),
                        ValueOrParamRef::Value(SpecValue::Aggregate {
                            func: *func,
                            column: column.clone(),
                        }),
                    );
                    continue;
                }
            }
            if let Some(s) = &sort {
                if key == "sort" {
                    options.insert(
                        key.clone(),
                        ValueOrParamRef::Value(SpecValue::Sort {
                            channel: s.channel.to_string(),
                            by: s.by.to_string(),
                            descending: s.descending,
                            limit: s.limit,
                        }),
                    );
                    continue;
                }
            }
            if let Some(lifted) = self.maybe_aggregate_channel(kind, &key, val) {
                options.insert(key.clone(), lifted);
                continue;
            }
            let lifted = self.lift_field(&key, val);
            let said = self.warnings.len();
            let lifted = self.lift_transform(&key, lifted);
            let computed = matches!(
                &lifted,
                ValueOrParamRef::Value(SpecValue::Transform(t))
                    if !t.expr.aggregates() || takes_aggregate(kind, &key)
            );
            // One line a channel: a transform that could not be read has had
            // its own.
            if !computed && self.warnings.len() == said {
                self.warn_unconsumed_channel_transform(&key, val);
            }
            options.insert(key.clone(), lifted);
        }
        let mark = Mark {
            kind,
            status,
            data,
            options,
        };
        if status == ImplStatus::Implemented {
            self.warn_unconsumed_mark_options(&mark, name, parent);
            if sort.is_none()
                && !row_sort_is_readable(kind, parent)
                && crate::support::mark_exception_for(name, "sort").is_none()
                && parent.contains_key(serde_yaml::Value::String("sort".into()))
            {
                self.warnings
                    .push(ParseWarning::UnconsumedSort { mark: name.into() });
            }
        }
        Ok(mark)
    }

    /// Name a map on a drawn channel that nothing computes, so an author looking
    /// at a blank layer is told which channel and which key emptied it.
    ///
    /// The caller tries the lifts first ([`binned_histogram`],
    /// [`banded_aggregate`], [`Self::maybe_aggregate_channel`]) and then
    /// [`Self::lift_transform`], so what reaches here could not be read as a
    /// transform, or is an aggregate on a mark that cannot take one
    /// ([`crate::transform::takes_aggregate`]).
    ///
    /// The leading key is the one named: a map's options follow its transform.
    fn warn_unconsumed_channel_transform(&mut self, field: &str, v: &serde_yaml::Value) {
        if !RENDERED_CHANNEL_FIELDS.contains(&field) && !AGGREGATE_CHANNEL_FIELDS.contains(&field) {
            return;
        }
        // `{param: name}` / `{selection: name}` is a param lift the lowerer
        // does read — ordinary lifting handles it.
        if maybe_lift(v).is_some() {
            return;
        }
        let serde_yaml::Value::Mapping(m) = v else {
            return;
        };
        // An empty map asks for nothing and is not a transform.
        if m.is_empty() {
            return;
        }
        let Some(key) = m.iter().next().and_then(|(k, _)| k.as_str()) else {
            return;
        };
        if CHANNEL_TRANSFORM_KEYS.contains(&key) {
            return;
        }
        self.warnings
            .push(ParseWarning::UnconsumedChannelTransform {
                channel: field.to_string(),
                transform: key.to_string(),
            });
    }

    /// Read a lifted value as an expression or a transform, when it is one. A
    /// map that names a transform and cannot be read as it is kept as written,
    /// and said.
    fn lift_transform(
        &mut self,
        field: &str,
        lifted: ValueOrParamRef<SpecValue>,
    ) -> ValueOrParamRef<SpecValue> {
        let ValueOrParamRef::Value(written) = lifted else {
            return lifted;
        };
        if NOT_CHANNEL_FIELDS.contains(&field) {
            return ValueOrParamRef::Value(written);
        }
        match read_channel(&written) {
            ChannelMap::Computed(expr) => {
                ValueOrParamRef::Value(SpecValue::Transform(Box::new(ComputedChannel {
                    expr: *expr,
                    written,
                })))
            }
            ChannelMap::Malformed(transform) => {
                self.warnings.push(ParseWarning::MalformedTransform {
                    channel: field.to_string(),
                    transform: transform.to_string(),
                });
                ValueOrParamRef::Value(written)
            }
            ChannelMap::Other => ValueOrParamRef::Value(written),
        }
    }

    /// Raise the warning a `xTickFormat` / `yTickFormat` value earns, if any.
    ///
    /// ONE function for the plot attribute and `plotDefaults`, asking
    /// [`crate::layout::read_tick_format`] — the same question the resolver
    /// asks — so a value the axis drops is a value that was named. A format this
    /// build reads, `null` and a lifted `$param` say nothing.
    fn warn_tick_format(&mut self, key: &str, value: &SpecValue) {
        use crate::layout::{read_tick_format, TickFormatReading};
        match read_tick_format(value) {
            TickFormatReading::Format(_) | TickFormatReading::Deferred => {}
            TickFormatReading::Invalid => self.warnings.push(ParseWarning::InvalidTickFormat {
                attribute: key.to_string(),
                value: written_value_text(value),
            }),
            TickFormatReading::UnreadDirective(directive) => {
                self.warnings.push(ParseWarning::UnreadDateDirective {
                    attribute: key.to_string(),
                    value: written_value_text(value),
                    directive,
                });
            }
        }
    }

    /// Raise [`ParseWarning::UnreadColourKey`] when a plot's colour attribute
    /// holds a value this build cannot draw.
    ///
    /// ONE function for the plot attribute and `plotDefaults`, asking
    /// [`crate::layout::read_colour_scheme`] — the same list the renderer draws
    /// from — so a value the plot draws as absent is a value that was named. A
    /// scheme this build draws, `null` and a lifted `$param` say nothing.
    fn warn_colour_key(&mut self, key: &str, value: &SpecValue) {
        use crate::layout::{
            colour_pivot, colour_reverse_switch, read_colour_scale, read_colour_scheme,
            read_colour_steps, ColourScaleReading, ColourSchemeReading, ColourStepsReading,
        };
        let unread = match key {
            "colorScheme" => read_colour_scheme(value) == ColourSchemeReading::Unknown,
            "colorScale" => read_colour_scale(value) == ColourScaleReading::Unknown,
            // A pivot is a number; `null` and a `$param` are deferrals.
            "colorPivot" => {
                colour_pivot(value).is_none()
                    && !matches!(value, SpecValue::Param(_) | SpecValue::Null)
            }
            // A step count is a whole number from one up; `null` and a `$param`
            // are deferrals. A count no `quantize` scale reads is named whether
            // or not the plot writes `colorScale: quantize`, as a pivot is.
            "colorN" => read_colour_steps(value) == ColourStepsReading::Unknown,
            // A reverse is a literal `true` or `false`; `null` and a `$param`
            // are deferrals.
            "colorReverse" => {
                colour_reverse_switch(value).is_none()
                    && !matches!(value, SpecValue::Param(_) | SpecValue::Null)
            }
            _ => false,
        };
        if unread {
            self.warnings.push(ParseWarning::UnreadColourKey {
                attribute: key.to_string(),
                value: written_value_text(value),
            });
        }
    }

    /// Raise [`ParseWarning::InvalidScaleSetting`] when `value` is no value the
    /// scale, axis or frame setting `key` takes. A lifted `$param` is judged by what it holds,
    /// in [`crate::layout::param_held_axis_warnings`].
    fn warn_scale_setting(&mut self, key: &str, value: &SpecValue) {
        if matches!(value, SpecValue::Param(_)) {
            return;
        }
        if let Some(needs) = crate::layout::plot_setting_needs(key, value) {
            self.warnings.push(ParseWarning::InvalidScaleSetting {
                attribute: key.to_string(),
                value: written_value_text(value),
                needs: needs.to_string(),
            });
        }
    }

    /// Raise [`ParseWarning::InvalidRegionsSwitch`] when a plot's `regions`
    /// value is not `off` (`an_unknown_regions_value_warns`).
    fn warn_regions_switch(&mut self, value: &SpecValue) {
        if !is_regions_off(value) {
            self.warnings.push(ParseWarning::InvalidRegionsSwitch {
                value: written_value_text(value),
            });
        }
    }

    /// Raise [`ParseWarning::UnknownProjection`] when `value` is a
    /// `projectionType` this build cannot draw.
    ///
    /// ONE function for the plot attribute and the mark option, asking
    /// [`crate::layout::ResolvedProjection::from_wire`] — the same question the
    /// renderer's resolution asks. A lifted `$param` is a recorded deferral and
    /// not a bad name, so it does not warn; a value that is not a string cannot
    /// name a projection.
    fn warn_unknown_projection(&mut self, value: &SpecValue) {
        let unsupported = match value {
            SpecValue::String(s) => crate::layout::ResolvedProjection::from_wire(s).is_none(),
            SpecValue::Param(_) => false,
            _ => true,
        };
        if !unsupported {
            return;
        }
        let shown = match value {
            SpecValue::String(s) => s.clone(),
            _ => "<non-string>".to_string(),
        };
        self.warnings
            .push(ParseWarning::UnknownProjection { value: shown });
    }

    /// Say, once in a file for each name, that a setting is left out on purpose
    /// ([`crate::support::exception_for`]).
    fn note_setting_left_out(&mut self, name: &str) {
        if let Some(reason) = crate::support::exception_for(name) {
            self.note_left_out(name, reason);
        }
    }

    fn note_left_out(&mut self, name: &str, reason: crate::support::ExceptionReason) {
        let note = ParseWarning::SettingLeftOut {
            setting: name.to_string(),
            reason,
        };
        if !self.warnings.contains(&note) {
            self.warnings.push(note);
        }
    }

    /// Name every option key on `mark_name`'s node that no lowerer and no
    /// renderer reads — see [`crate::vocab::CONSUMED_MARK_OPTION_KEYS`].
    ///
    /// Walked over the SOURCE mapping rather than the lifted option bag,
    /// because a key nested inside an ignored map (`sort: { y: -x, limit: 10 }`)
    /// is a distinct ignored knob and deserves its own line: an author who
    /// reads "`sort` has no effect" still does not know that the `limit: 10`
    /// they wrote is gone too. One level of nesting only — deeper than that
    /// and the path stops being something a person can find by eye.
    ///
    /// A calculated opacity or stroke width needs a row to belong to. A mark that
    /// draws a summary has none, nor has one that cannot group its rows for an
    /// aggregate, and each is said here in one line. So is an aggregate on any
    /// other option of such a mark, as `z` on a dense line.
    fn warn_unconsumed_mark_options(
        &mut self,
        mark: &Mark,
        mark_name: &str,
        parent: &serde_yaml::Mapping,
    ) {
        for (k, val) in parent {
            let Some(key) = k.as_str() else { continue };
            let calculated = match mark.options.get(key) {
                Some(ValueOrParamRef::Value(SpecValue::Transform(t))) => Some(&t.expr),
                _ => None,
            };
            let ungrouped =
                calculated.is_some_and(|e| e.aggregates() && !takes_aggregate(mark.kind, key));
            let summarised = calculated.is_some() && mark.kind.draws_a_summary();
            let paints = matches!(
                key,
                "opacity" | "fillOpacity" | "strokeOpacity" | "strokeWidth"
            );
            // `warn_unconsumed_channel_transform` has named these, unless they
            // were written as SQL.
            let named = val.get("sql").is_none()
                && (RENDERED_CHANNEL_FIELDS.contains(&key)
                    || AGGREGATE_CHANNEL_FIELDS.contains(&key));
            if (paints && summarised) || ungrouped {
                if !named {
                    self.warnings.push(ParseWarning::UnconsumedMarkOption {
                        mark: mark_name.to_string(),
                        key: key.to_string(),
                    });
                }
                continue;
            }
            // `mark` is the discriminator and `data` is lifted into MarkData;
            // neither is an option. A consumed option written in a shape the
            // renderer drops (for example `dot` `r: {radius: 4}`, `fontSize: large`,
            // `dx: '5'`, or `opacity: '50%'`) still emits `UnconsumedMarkOption`
            // (`dot_r_reads_transforms_and_still_warns_on_a_map_that_names_none`).
            // For `filter:`, ask `resolve_mark_filter` directly so parser warnings
            // and downstream lowering/rendering stay aligned
            // (`aggregating_marks_and_unreadable_filter_shapes_still_warn`).
            let consumed = if key == crate::layout::MARK_FILTER_KEY {
                crate::layout::resolve_mark_filter(mark).is_some()
            } else {
                crate::vocab::mark_option_is_consumed_by(mark_name, key)
                    && consumed_option_shape_is_readable(mark_name, key, val)
                    && !crate::layout::density_option_is_refused(mark, key, &self.params)
            };
            // A tip's own settings are read one by one.
            if let ("tip", true, Some(ValueOrParamRef::Value(tip))) =
                (key, consumed, mark.options.get(key))
            {
                for key in crate::layout::unread_tip_parts(tip) {
                    self.warnings.push(ParseWarning::UnconsumedMarkOption {
                        mark: mark_name.to_string(),
                        key,
                    });
                }
                continue;
            }
            let excepted = crate::support::mark_exception_for(mark_name, key);
            // `sort` has a diagnostic of its own, `UnconsumedSort`.
            if excepted.is_none() && matches!(key, "mark" | "data" | "sort")
                || consumed
                || is_drawn_unasked(mark_name, key, val)
            {
                continue;
            }
            if let Some(reason) = excepted {
                self.note_left_out(key, reason);
                continue;
            }
            self.warnings.push(ParseWarning::UnconsumedMarkOption {
                mark: mark_name.to_string(),
                key: key.to_string(),
            });
            if let serde_yaml::Value::Mapping(nested) = val {
                for (nk, _) in nested {
                    let Some(nested_key) = nk.as_str() else {
                        continue;
                    };
                    self.warnings.push(ParseWarning::UnconsumedMarkOption {
                        mark: mark_name.to_string(),
                        key: format!("{key}.{nested_key}"),
                    });
                }
            }
        }
    }

    fn walk_mark_data(&mut self, v: &serde_yaml::Value) -> Result<MarkData, ParseError> {
        match v {
            serde_yaml::Value::Sequence(seq) => Ok(MarkData::Inline(
                seq.iter().map(|x| self.spec_value(x)).collect(),
            )),
            serde_yaml::Value::Mapping(m) => {
                let mut source: Option<String> = None;
                let mut filter_by: Option<ParamRef> = None;
                let mut extras = IndexMap::new();
                for (k, val) in m {
                    let key = k.as_str().unwrap_or("").to_string();
                    match key.as_str() {
                        "from" => source = val.as_str().map(str::to_string),
                        "filterBy" => {
                            filter_by = maybe_lift(val);
                            if filter_by.is_none() {
                                // Preserve under extras if it wasn't liftable.
                                extras.insert(key, self.spec_value(val));
                            }
                        }
                        _ => {
                            extras.insert(key, self.spec_value(val));
                        }
                    }
                }
                match source {
                    Some(name) => Ok(MarkData::From {
                        source: name,
                        filter_by,
                        extras,
                    }),
                    None => Err(ParseError::SchemaViolation {
                        path: "mark.data".into(),
                        detail: "mark.data mapping must include `from:`".into(),
                        span: None,
                    }),
                }
            }
            _ => Err(ParseError::SchemaViolation {
                path: "mark.data".into(),
                detail: "mark.data must be a sequence or mapping".into(),
                span: None,
            }),
        }
    }

    fn walk_interactor(
        &mut self,
        kind_val: &serde_yaml::Value,
        parent: &serde_yaml::Mapping,
    ) -> Result<Interactor, ParseError> {
        let name = kind_val
            .as_str()
            .ok_or_else(|| ParseError::SchemaViolation {
                path: "select".into(),
                detail: "select discriminator must be a string".into(),
                span: None,
            })?;
        let kind = InteractorKind::from_wire(name).ok_or_else(|| ParseError::UnknownName {
            name: name.to_string(),
            surface: NameSurface::Interactor,
            span: None,
        })?;
        let status = kind.status();
        if status != ImplStatus::Implemented {
            self.warnings.push(ParseWarning::Unimplemented {
                name: name.to_string(),
                surface: NameSurface::Interactor,
                status,
            });
        }
        let mut options = IndexMap::new();
        for (k, val) in parent {
            let key = k.as_str().unwrap_or("").to_string();
            if key == "select" {
                continue;
            }
            options.insert(key.clone(), self.lift_field(&key, val));
        }
        Ok(Interactor {
            kind,
            status,
            options,
        })
    }

    fn walk_input(
        &mut self,
        kind_val: &serde_yaml::Value,
        parent: &serde_yaml::Mapping,
    ) -> Result<Input, ParseError> {
        let name = kind_val
            .as_str()
            .ok_or_else(|| ParseError::SchemaViolation {
                path: "input".into(),
                detail: "input discriminator must be a string".into(),
                span: None,
            })?;
        let kind = InputKind::from_wire(name).ok_or_else(|| ParseError::UnknownName {
            name: name.to_string(),
            surface: NameSurface::Input,
            span: None,
        })?;
        let status = kind.status();
        if status != ImplStatus::Implemented {
            self.warnings.push(ParseWarning::Unimplemented {
                name: name.to_string(),
                surface: NameSurface::Input,
                status,
            });
        }
        let mut options = IndexMap::new();
        let mut as_param: Option<ParamRef> = None;
        let mut from_source: Option<String> = None;
        let mut filter_by: Option<ParamRef> = None;
        for (k, val) in parent {
            let key = k.as_str().unwrap_or("").to_string();
            if key == "input" {
                continue;
            }
            match key.as_str() {
                "as" => {
                    let lifted = self.lift_field(&key, val);
                    if let ValueOrParamRef::Param(pr) = lifted {
                        as_param = Some(pr);
                    } else {
                        // Non-param `as:` value — store in options for compatibility
                        options.insert(key, lifted);
                    }
                }
                "filterBy" => {
                    let lifted = self.lift_field(&key, val);
                    if let ValueOrParamRef::Param(pr) = lifted {
                        filter_by = Some(pr);
                    } else {
                        options.insert(key, lifted);
                    }
                }
                "from" => {
                    if let Some(s) = val.as_str() {
                        from_source = Some(s.to_string());
                    } else {
                        let lifted = self.lift_field(&key, val);
                        options.insert(key, lifted);
                    }
                }
                _ => {
                    options.insert(key.clone(), self.lift_field(&key, val));
                }
            }
        }
        Ok(Input {
            kind,
            status,
            as_param,
            from_source,
            filter_by,
            options,
        })
    }

    /// Lift a self-aggregating channel transform (`fill: {count:}`,
    /// `fill: {avg: col}`, `r: {count:}`) at a mark channel position into a
    /// typed [`SpecValue::Aggregate`]. Returns `None` when the field is not an
    /// aggregate-capable channel or the value is not a single-key map — the
    /// caller then falls back to ordinary lifting, so plain column / literal /
    /// param channels are untouched.
    ///
    /// A single-key map on an aggregate channel whose key is NOT a recognised
    /// aggregate degrades: it warns ([`ParseWarning::UnknownAggregate`]) and is
    /// kept as a plain object (which the renderer's channel extraction ignores),
    /// so it is never silently read as a column named after the key.
    ///
    /// Only for the marks whose own lowerer reads one: a cell, and the marks
    /// that make their own groups. On any other mark the same map is a
    /// transform, and groups by the mark's other channels.
    fn maybe_aggregate_channel(
        &mut self,
        kind: MarkKind,
        field: &str,
        v: &serde_yaml::Value,
    ) -> Option<ValueOrParamRef<SpecValue>> {
        if !AGGREGATE_CHANNEL_FIELDS.contains(&field) {
            return None;
        }
        // A `{param: name}` / `{selection: name}` shorthand is a param lift, not
        // an aggregate — defer to ordinary lifting.
        if maybe_lift(v).is_some() {
            return None;
        }
        let serde_yaml::Value::Mapping(m) = v else {
            return None;
        };
        if m.len() != 1 {
            return None;
        }
        let (k, inner) = m.iter().next()?;
        let key = k.as_str()?;
        // A recognised channel transform (e.g. `{sql: …}`) is not an aggregate
        // and not a typo — defer to ordinary lifting (stored as a plain object),
        // no warning.
        if CHANNEL_TRANSFORM_KEYS.contains(&key) {
            return None;
        }
        // What the simple form cannot hold is read as a transform: an aggregate
        // of an expression, or one of the aggregates outside the simple five.
        let simple = matches!(
            inner,
            serde_yaml::Value::Null | serde_yaml::Value::String(_)
        ) && maybe_lift(inner).is_none();
        if TransformName::from_wire(key).is_some()
            && !(simple && AggregateFunc::from_wire(key).is_some())
        {
            return None;
        }
        // A heatmap, a contour and a density draw the count of rows, so that is
        // the one they have.
        let reads_one = matches!(kind, MarkKind::Cell | MarkKind::CellX | MarkKind::CellY)
            || (!takes_aggregate(kind, "y") && (takes_aggregate(kind, "fill") || key == "count"));
        if !reads_one && TransformName::from_wire(key).is_some() {
            return None;
        }
        match AggregateFunc::from_wire(key) {
            Some(func) => {
                // `{count:}` carries a null value → no column; `{avg: col}`
                // carries the source column name. A non-string, non-null inner
                // (e.g. a nested object) leaves the column `None`.
                let column = match inner {
                    serde_yaml::Value::Null => None,
                    other => other.as_str().map(str::to_string),
                };
                Some(ValueOrParamRef::Value(SpecValue::Aggregate {
                    func,
                    column,
                }))
            }
            None => {
                self.warnings.push(ParseWarning::UnknownAggregate {
                    field: field.to_string(),
                    name: key.to_string(),
                });
                // Degrade to a plain object — never a column lookup.
                Some(ValueOrParamRef::Value(self.spec_value(v)))
            }
        }
    }

    /// Produce a [`ValueOrParamRef`] for a field value. If the field name is
    /// on [`LIFT_SURFACE_FIELDS`] and the value is a lift-shaped form, the
    /// outer wrapper becomes [`ValueOrParamRef::Param`]; otherwise a
    /// [`SpecValue`] is stored.
    fn lift_field(&mut self, field: &str, v: &serde_yaml::Value) -> ValueOrParamRef<SpecValue> {
        if LIFT_SURFACE_FIELDS.contains(&field) {
            if let Some(r) = maybe_lift(v) {
                return ValueOrParamRef::Param(r);
            }
        }
        ValueOrParamRef::Value(self.spec_value(v))
    }

    /// Convert a raw YAML value to a [`SpecValue`]. Interior `"$ident"`
    /// strings lift to [`SpecValue::Param`]; SQL-like strings that contain a
    /// `$ident` outside literal contexts lift to [`SpecValue::Expression`].
    fn spec_value(&mut self, v: &serde_yaml::Value) -> SpecValue {
        match v {
            serde_yaml::Value::Null => SpecValue::Null,
            serde_yaml::Value::Bool(b) => SpecValue::Bool(*b),
            serde_yaml::Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    SpecValue::Integer(i)
                } else if let Some(f) = n.as_f64() {
                    SpecValue::Float(f)
                } else {
                    SpecValue::Null
                }
            }
            serde_yaml::Value::String(s) => string_to_spec_value(s),
            serde_yaml::Value::Sequence(seq) => {
                SpecValue::Array(seq.iter().map(|x| self.spec_value(x)).collect())
            }
            serde_yaml::Value::Mapping(m) => {
                // `{param: name}` / `{selection: name}` interior shorthands
                // lift to SpecValue::Param.
                if let Some(r) = maybe_lift(v) {
                    return SpecValue::Param(r);
                }
                let mut out = IndexMap::new();
                for (k, val) in m {
                    let key = k.as_str().unwrap_or("").to_string();
                    out.insert(key, self.spec_value(val));
                }
                SpecValue::Object(out)
            }
            serde_yaml::Value::Tagged(tv) => self.spec_value(&tv.value),
        }
    }
}

/// The plot attributes that set the label of an axis, a legend, a tip's radius or
/// the plot.
const PLOT_LABEL_KEYS: [&str; 9] = [
    "xLabel",
    "yLabel",
    "fxLabel",
    "fyLabel",
    "facetLabel",
    "colorLabel",
    "opacityLabel",
    "rLabel",
    "title",
];

/// The plot attributes that set an axis's target tick count.
const PLOT_TICK_COUNT_KEYS: [&str; 4] = ["xTicks", "yTicks", "fxTicks", "fyTicks"];

/// Whether `name` is a colour scale Brightfield draws that is neither straight
/// nor stepped in equal widths.
fn bends_a_colour_scale(name: &str) -> bool {
    !matches!(name, "linear" | "diverging" | "quantize")
        && crate::layout::DRAWN_COLOUR_SCALES.contains(&name)
}

/// The plot attributes that set the tick format of an axis or a legend.
const PLOT_TICK_FORMAT_KEYS: [&str; 6] = [
    "xTickFormat",
    "yTickFormat",
    "fxTickFormat",
    "fyTickFormat",
    "colorTickFormat",
    "opacityTickFormat",
];

/// The plot attributes that set a colour, whose values
/// [`ParseWarning::UnreadColourKey`] judges.
const PLOT_COLOUR_KEYS: [&str; 5] = [
    "colorScheme",
    "colorScale",
    "colorPivot",
    "colorReverse",
    "colorN",
];

/// The plot attributes that switch gridlines on or off: the bare `grid` for
/// both axes, `facetGrid` for both sides of small charts, and each one's own key.
const PLOT_GRID_KEYS: [&str; 6] = ["grid", "xGrid", "yGrid", "facetGrid", "fxGrid", "fyGrid"];

/// The plot attributes that carry an axis to zero or to round ends: each
/// axis's own `Zero` and `Nice` key.
const PLOT_AXIS_END_KEYS: [&str; 4] = ["xZero", "xNice", "yZero", "yNice"];

/// The plot attributes that run an axis from high to low: each axis's own
/// `Reverse` key.
const PLOT_AXIS_REVERSE_KEYS: [&str; 4] = ["xReverse", "yReverse", "fxReverse", "fyReverse"];

/// Whether a `xTicks` / `yTicks` value is one [`ParseWarning::InvalidTickCount`]
/// should stay silent about: a count or a list of values, as
/// [`crate::layout::read_axis_ticks`] judges it, or a lifted `$param`, a
/// recorded deferral rather than a typo. Anything else is the malformed case
/// the warning names.
fn is_tick_count_or_deferred(value: &SpecValue) -> bool {
    matches!(value, SpecValue::Param(_)) || crate::layout::read_axis_ticks(value).is_some()
}

/// Whether a `grid` / `xGrid` / `yGrid` value is one
/// [`ParseWarning::InvalidGridSwitch`] should stay silent about: a switch, as
/// [`crate::layout::grid_switch`] judges it, or a lifted `$param`, a recorded
/// deferral rather than a typo. Anything else is the malformed case the
/// warning names.
fn is_grid_switch_or_deferred(value: &SpecValue) -> bool {
    matches!(value, SpecValue::Param(_)) || crate::layout::grid_switch(value).is_some()
}

/// Whether an `xZero` / `xNice` / `yZero` / `yNice` value is one
/// [`ParseWarning::InvalidAxisEndSwitch`] should stay silent about: a switch, as
/// [`crate::layout::axis_end_switch`] judges it, or a lifted `$param`, a
/// recorded deferral rather than a typo. Anything else is the malformed case
/// the warning names.
fn is_axis_end_switch_or_deferred(value: &SpecValue) -> bool {
    matches!(value, SpecValue::Param(_)) || crate::layout::axis_end_switch(value).is_some()
}

/// Whether an `xReverse` / `yReverse` value is one
/// [`ParseWarning::InvalidAxisReverseSwitch`] should stay silent about: a
/// switch, as [`crate::layout::axis_reverse_switch`] judges it, or a lifted
/// `$param`, a recorded deferral rather than a typo. Anything else is the
/// malformed case the warning names.
fn is_axis_reverse_switch_or_deferred(value: &SpecValue) -> bool {
    matches!(value, SpecValue::Param(_)) || crate::layout::axis_reverse_switch(value).is_some()
}

/// Refuse selections that include each other. Each would be given the other's
/// clauses for ever, so the pair has no reading to fall back on.
fn refuse_circular_includes(params: &IndexMap<String, ParamNode>) -> Result<(), ParseError> {
    for (name, node) in params {
        let ParamNode::Selection(node) = node else {
            continue;
        };
        let holding = selections_holding(params, name);
        if let Some(included) = node
            .includes()
            .into_iter()
            .find(|included| holding.iter().any(|holder| holder == included))
        {
            return Err(ParseError::MalformedParamDef {
                name: name.clone(),
                span: None,
                detail: format!("`{name}` and `{included}` each include the other"),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{parse_spec, Format, ParseOutput, ParseWarning};
    use crate::ast::{Component, SpecValue, ValueOrParamRef};
    use crate::vocab::InteractorKind;

    /// On a map, which is drawn whole: a column asked for is named once, an
    /// empty name once, and a mark that switched its split off not at all.
    #[test]
    fn a_split_a_map_cannot_draw_is_named_once() {
        let noted = |mark: &str| {
            let yaml = format!(
                "plot:\n- {{ mark: dot, data: {{ from: t }}, x: a, y: b, {mark} }}\n\
                 projectionType: mercator\n"
            );
            let out = parse_spec(&yaml, Format::Yaml).expect("parses");
            out.warnings
                .iter()
                .filter(
                    |w| matches!(w, ParseWarning::UnconsumedMarkOption { key, .. } if key == "fx"),
                )
                .count()
        };
        assert_eq!(noted("fx: region"), 1);
        assert_eq!(noted("fx: ''"), 1);
        assert_eq!(noted("fx: region, facet: null"), 0);
    }

    #[test]
    fn nonnumeric_plot_inset_warns_but_param_defers() {
        // A non-numeric plot inset degrades to absent AND names itself (not a
        // silent drop) — the "malformed" case.
        let bad = "data:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\ninset: nope\n";
        let out = parse_spec(bad, Format::Yaml).expect("parses despite a bad inset");
        let n = out
            .warnings
            .iter()
            .filter(|w| matches!(w, ParseWarning::NonNumericInset { attribute } if attribute == "inset"))
            .count();
        assert_eq!(
            n, 1,
            "one NonNumericInset naming `inset`; got {:?}",
            out.warnings
        );

        // Numeric inset: silent.
        let good = "data:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\ninset: 5\n";
        let out2 = parse_spec(good, Format::Yaml).expect("parses");
        assert!(
            !out2
                .warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::NonNumericInset { .. })),
            "a numeric inset must not warn; got {:?}",
            out2.warnings
        );

        // A lifted $param is a recorded deferral, not a typo — no warning.
        let param = "params:\n  pad: 5\ndata:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\nxInset: $pad\n";
        let out3 = parse_spec(param, Format::Yaml).expect("parses");
        assert!(
            !out3
                .warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::NonNumericInset { .. })),
            "a $param inset defers silently; got {:?}",
            out3.warnings
        );
    }

    #[test]
    fn nonstring_label_warns_but_string_null_param_defer() {
        // A number for an axis label degrades to the derived title AND names
        // itself — mirroring the NonNumericInset parse-time check.
        let bad = "data:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\nxLabel: 42\n";
        let out = parse_spec(bad, Format::Yaml).expect("parses despite a bad label");
        let n = out
            .warnings
            .iter()
            .filter(|w| matches!(w, ParseWarning::NonStringLabel { attribute } if attribute == "xLabel"))
            .count();
        assert_eq!(
            n, 1,
            "one NonStringLabel naming `xLabel`; got {:?}",
            out.warnings
        );

        // A string override, an explicit null (suppress), and a lifted $param
        // (recorded deferral) all pass silently — for xLabel/yLabel AND title.
        // The `$p` cases exercise the `SpecValue::Param(_)` exclusion arm: a
        // lifted param defers without a warning (they'd spuriously warn if the
        // exclusion were dropped).
        for ok in [
            "yLabel: Travelers",
            "yLabel: null",
            "title: Weather",
            "title: null",
            "xLabel: $p",
            "title: $p",
        ] {
            let src = format!(
                "params:\n  p: 1\ndata:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{ok}\n"
            );
            let o = parse_spec(&src, Format::Yaml).expect("parses");
            assert!(
                !o.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::NonStringLabel { .. })),
                "`{ok}` must not warn; got {:?}",
                o.warnings
            );
        }
        // A boolean title degrades and warns, naming `title`.
        let bt = "data:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\ntitle: true\n";
        let obt = parse_spec(bt, Format::Yaml).expect("parses");
        assert!(
            obt.warnings.iter().any(
                |w| matches!(w, ParseWarning::NonStringLabel { attribute } if attribute == "title")
            ),
            "a boolean title warns naming `title`; got {:?}",
            obt.warnings
        );

        // `colorLabel` follows the same rule: non-string warns, while string,
        // `null`, empty string and `$param` pass without warning, and a
        // malformed `plotDefaults` entry warns once across multiple plots.
        let bad_cl = "data:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\ncolorLabel: 42\n";
        let obcl = parse_spec(bad_cl, Format::Yaml).expect("parses");
        assert_eq!(
            obcl.warnings
                .iter()
                .filter(
                    |w| matches!(w, ParseWarning::NonStringLabel { attribute } if attribute == "colorLabel")
                )
                .count(),
            1,
            "one NonStringLabel naming `colorLabel`; got {:?}",
            obcl.warnings
        );
        for ok in [
            "colorLabel: quakes (capped at 110)",
            "colorLabel: null",
            "colorLabel: \"\"",
            "colorLabel: $p",
        ] {
            let src = format!(
                "params:\n  p: 1\ndata:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{ok}\n"
            );
            let o = parse_spec(&src, Format::Yaml).expect("parses");
            assert!(
                !o.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::NonStringLabel { .. })),
                "`{ok}` must not warn; got {:?}",
                o.warnings
            );
        }
        let bad_defaults = "data:\n  t:\n    - { x: 1, y: 2 }\nplotDefaults:\n  colorLabel: 42\nvconcat:\n  - plot:\n      - { mark: dot, data: { from: t }, x: x, y: y }\n  - plot:\n      - { mark: dot, data: { from: t }, x: x, y: y }\n";
        let obd = parse_spec(bad_defaults, Format::Yaml).expect("parses");
        assert_eq!(
            obd.warnings
                .iter()
                .filter(
                    |w| matches!(w, ParseWarning::NonStringLabel { attribute } if attribute == "colorLabel")
                )
                .count(),
            1,
            "a malformed plotDefaults colorLabel warns once; got {:?}",
            obd.warnings
        );
    }

    #[test]
    fn invalid_tick_count_warns_but_valid_and_param_defer() {
        // A tick count that is not a whole number above zero degrades to
        // the default count AND names itself — mirroring the NonNumericInset /
        // NonStringLabel parse-time checks. `xTicks: -3` is the card's own
        // example.
        let bad = "data:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\nxTicks: -3\n";
        let out = parse_spec(bad, Format::Yaml).expect("parses despite a bad tick count");
        let n = out
            .warnings
            .iter()
            .filter(|w| matches!(w, ParseWarning::InvalidTickCount { attribute } if attribute == "xTicks"))
            .count();
        assert_eq!(
            n, 1,
            "one InvalidTickCount naming `xTicks`; got {:?}",
            out.warnings
        );

        // A valid whole number above zero, on either axis: silent.
        for ok in ["xTicks: 10", "yTicks: 4", "xTicks: 2.0", "xTicks: 1000"] {
            let src = format!(
                "data:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{ok}\n"
            );
            let o = parse_spec(&src, Format::Yaml).expect("parses");
            assert!(
                !o.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::InvalidTickCount { .. })),
                "`{ok}` must not warn; got {:?}",
                o.warnings
            );
        }

        // A list names the ticks themselves; one holding anything but numbers
        // and words does not.
        for (list, warns) in [("xTicks: [0, 50, a]", false), ("xTicks: [[1], 2]", true)] {
            let src = format!(
                "data:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{list}\n"
            );
            let o = parse_spec(&src, Format::Yaml).expect("parses");
            assert_eq!(
                o.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::InvalidTickCount { .. })),
                warns,
                "`{list}`: {:?}",
                o.warnings
            );
        }

        // A lifted $param is a recorded deferral, not a typo — no warning.
        let param = "params:\n  n: 5\ndata:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\nxTicks: $n\n";
        let out3 = parse_spec(param, Format::Yaml).expect("parses");
        assert!(
            !out3
                .warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::InvalidTickCount { .. })),
            "a $param tick count defers silently; got {:?}",
            out3.warnings
        );

        // Zero, a fraction and a count past the bound each warn too, not just a
        // negative literal; the bound itself is a count and stays silent.
        for bad_value in ["xTicks: 0", "yTicks: 2.5", "xTicks: 1001"] {
            let src = format!(
                "data:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{bad_value}\n"
            );
            let o = parse_spec(&src, Format::Yaml).expect("parses despite a bad tick count");
            assert!(
                o.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::InvalidTickCount { .. })),
                "`{bad_value}` must warn; got {:?}",
                o.warnings
            );
        }
    }

    /// A malformed tick count under `plotDefaults` is named once, where it is
    /// declared, however many plots inherit it: the merge into each plot runs
    /// after `walk_plot`'s own check, so a bad default would otherwise be
    /// dropped without a word on the plots that inherit it.
    #[test]
    fn a_bad_plot_defaults_tick_count_warns_once_however_many_plots_inherit_it() {
        let two_plots = |defaults: &str| {
            format!(
                "data:\n  t:\n    - {{ x: 1, y: 2 }}\nplotDefaults:\n  {defaults}\nvconcat:\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n"
            )
        };
        let bad = parse_spec(&two_plots("xTicks: -3"), Format::Yaml).expect("parses");
        let named = bad
            .warnings
            .iter()
            .filter(|w| matches!(w, ParseWarning::InvalidTickCount { attribute } if attribute == "xTicks"))
            .count();
        assert_eq!(
            named, 1,
            "one InvalidTickCount for the one default; got {:?}",
            bad.warnings
        );

        let good = parse_spec(&two_plots("xTicks: 3"), Format::Yaml).expect("parses");
        assert!(
            !good
                .warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::InvalidTickCount { .. })),
            "a valid default must not warn; got {:?}",
            good.warnings
        );
    }

    fn axis_end_switch_warnings(out: &ParseOutput) -> Vec<&str> {
        out.warnings
            .iter()
            .filter_map(|w| match w {
                ParseWarning::InvalidAxisEndSwitch { attribute } => Some(attribute.as_str()),
                _ => None,
            })
            .collect()
    }

    /// An axis-end attribute that is no literal `true` or `false` is ignored by
    /// the resolver and named by the parser, so a plot that meant to start its
    /// axis at zero and wrote `"yes"` hears that the key was dropped. A literal
    /// switch and a lifted `$param` stay silent.
    #[test]
    fn an_invalid_axis_end_switch_warns_but_a_switch_and_a_param_stay_silent() {
        let spec = |attr: &str| {
            format!(
                "params:\n  z: true\ndata:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{attr}\n"
            )
        };
        for (attr, key) in [
            ("yZero: 'yes'", "yZero"),
            ("xZero: 1", "xZero"),
            ("yNice: 5", "yNice"),
            ("xNice: null", "xNice"),
            ("yNice: [1, 2]", "yNice"),
        ] {
            let out = parse_spec(&spec(attr), Format::Yaml).expect("parses despite a bad switch");
            assert_eq!(
                axis_end_switch_warnings(&out),
                vec![key],
                "`{attr}` must warn once, naming `{key}`; got {:?}",
                out.warnings
            );
        }
        for silent in [
            "yZero: true",
            "yZero: false",
            "xNice: true",
            "xNice: false",
            "yNice: $z",
        ] {
            let out = parse_spec(&spec(silent), Format::Yaml).expect("parses");
            assert!(
                axis_end_switch_warnings(&out).is_empty(),
                "`{silent}` must not warn; got {:?}",
                out.warnings
            );
        }
    }

    /// A malformed axis-end switch under `plotDefaults` is named once, where it
    /// is declared, however many plots inherit it — the same reasoning as
    /// [`a_bad_plot_defaults_grid_switch_warns_once_however_many_plots_inherit_it`].
    #[test]
    fn a_bad_plot_defaults_axis_end_switch_warns_once_however_many_plots_inherit_it() {
        let two_plots = |defaults: &str| {
            format!(
                "data:\n  t:\n    - {{ x: 1, y: 2 }}\nplotDefaults:\n  {defaults}\nvconcat:\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n"
            )
        };
        let bad = parse_spec(&two_plots("yNice: 'yes'"), Format::Yaml).expect("parses");
        assert_eq!(
            axis_end_switch_warnings(&bad),
            vec!["yNice"],
            "one InvalidAxisEndSwitch for the one default; got {:?}",
            bad.warnings
        );

        let good = parse_spec(&two_plots("yNice: true"), Format::Yaml).expect("parses");
        assert!(
            axis_end_switch_warnings(&good).is_empty(),
            "a valid default must not warn; got {:?}",
            good.warnings
        );
    }

    fn axis_reverse_switch_warnings(out: &ParseOutput) -> Vec<&str> {
        out.warnings
            .iter()
            .filter_map(|w| match w {
                ParseWarning::InvalidAxisReverseSwitch { attribute } => Some(attribute.as_str()),
                _ => None,
            })
            .collect()
    }

    /// An axis-reverse attribute that is no literal `true` or `false` is ignored
    /// by the resolver and named by the parser, so a plot that meant to flip its
    /// axis and wrote `"yes"` hears that the key was dropped. A literal switch
    /// and a lifted `$param` stay silent.
    #[test]
    fn an_invalid_axis_reverse_switch_warns_but_a_switch_and_a_param_stay_silent() {
        let spec = |attr: &str| {
            format!(
                "params:\n  z: true\ndata:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{attr}\n"
            )
        };
        for (attr, key) in [
            ("yReverse: 'yes'", "yReverse"),
            ("xReverse: 1", "xReverse"),
            ("yReverse: null", "yReverse"),
            ("xReverse: [1, 2]", "xReverse"),
        ] {
            let out = parse_spec(&spec(attr), Format::Yaml).expect("parses despite a bad switch");
            assert_eq!(
                axis_reverse_switch_warnings(&out),
                vec![key],
                "`{attr}` must warn once, naming `{key}`; got {:?}",
                out.warnings
            );
        }
        for silent in [
            "yReverse: true",
            "yReverse: false",
            "xReverse: true",
            "xReverse: false",
            "yReverse: $z",
        ] {
            let out = parse_spec(&spec(silent), Format::Yaml).expect("parses");
            assert!(
                axis_reverse_switch_warnings(&out).is_empty(),
                "`{silent}` must not warn; got {:?}",
                out.warnings
            );
        }
    }

    /// A malformed axis-reverse switch under `plotDefaults` is named once, where
    /// it is declared, however many plots inherit it — the same reasoning as
    /// [`a_bad_plot_defaults_axis_end_switch_warns_once_however_many_plots_inherit_it`].
    #[test]
    fn a_bad_plot_defaults_axis_reverse_switch_warns_once_however_many_plots_inherit_it() {
        let two_plots = |defaults: &str| {
            format!(
                "data:\n  t:\n    - {{ x: 1, y: 2 }}\nplotDefaults:\n  {defaults}\nvconcat:\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n"
            )
        };
        let bad = parse_spec(&two_plots("yReverse: 'yes'"), Format::Yaml).expect("parses");
        assert_eq!(
            axis_reverse_switch_warnings(&bad),
            vec!["yReverse"],
            "one InvalidAxisReverseSwitch for the one default; got {:?}",
            bad.warnings
        );

        let good = parse_spec(&two_plots("yReverse: true"), Format::Yaml).expect("parses");
        assert!(
            axis_reverse_switch_warnings(&good).is_empty(),
            "a valid default must not warn; got {:?}",
            good.warnings
        );
    }

    fn grid_switch_warnings(out: &ParseOutput) -> Vec<&str> {
        out.warnings
            .iter()
            .filter_map(|w| match w {
                ParseWarning::InvalidGridSwitch { attribute } => Some(attribute.as_str()),
                _ => None,
            })
            .collect()
    }

    /// A gridline attribute that is no literal `true` or `false` is ignored by
    /// the resolver and named by the parser, so a plot that meant to leave its
    /// gridlines out and wrote `"off"` hears that the key was dropped. A literal
    /// switch and a lifted `$param` stay silent.
    #[test]
    fn an_invalid_grid_switch_warns_but_a_switch_and_a_param_stay_silent() {
        let spec = |attr: &str| {
            format!(
                "params:\n  g: true\ndata:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{attr}\n"
            )
        };
        for (attr, key) in [
            ("yGrid: 'off'", "yGrid"),
            ("xGrid: 0", "xGrid"),
            ("grid: null", "grid"),
            ("grid: '#eeeeee'", "grid"),
            ("yGrid: [1, 2]", "yGrid"),
        ] {
            let out = parse_spec(&spec(attr), Format::Yaml).expect("parses despite a bad switch");
            assert_eq!(
                grid_switch_warnings(&out),
                vec![key],
                "`{attr}` must warn once, naming `{key}`; got {:?}",
                out.warnings
            );
        }
        for silent in [
            "grid: true",
            "grid: false",
            "xGrid: false",
            "yGrid: true",
            "yGrid: $g",
        ] {
            let out = parse_spec(&spec(silent), Format::Yaml).expect("parses");
            assert!(
                grid_switch_warnings(&out).is_empty(),
                "`{silent}` must not warn; got {:?}",
                out.warnings
            );
        }
    }

    /// A malformed gridline switch under `plotDefaults` is named once, where it
    /// is declared, however many plots inherit it — the same reasoning as
    /// [`a_bad_plot_defaults_tick_count_warns_once_however_many_plots_inherit_it`].
    #[test]
    fn a_bad_plot_defaults_grid_switch_warns_once_however_many_plots_inherit_it() {
        let two_plots = |defaults: &str| {
            format!(
                "data:\n  t:\n    - {{ x: 1, y: 2 }}\nplotDefaults:\n  {defaults}\nvconcat:\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n"
            )
        };
        let bad = parse_spec(&two_plots("yGrid: 'off'"), Format::Yaml).expect("parses");
        assert_eq!(
            grid_switch_warnings(&bad),
            vec!["yGrid"],
            "one InvalidGridSwitch for the one default; got {:?}",
            bad.warnings
        );

        let good = parse_spec(&two_plots("yGrid: false"), Format::Yaml).expect("parses");
        assert!(
            grid_switch_warnings(&good).is_empty(),
            "a valid default must not warn; got {:?}",
            good.warnings
        );
    }

    fn tick_format_warnings(out: &ParseOutput) -> Vec<(&str, &str)> {
        out.warnings
            .iter()
            .filter_map(|w| match w {
                ParseWarning::InvalidTickFormat { attribute, value } => {
                    Some((attribute.as_str(), value.as_str()))
                }
                _ => None,
            })
            .collect()
    }

    /// A tick format that is neither a number format nor a date format degrades
    /// to the axis's default text AND names the key and the value:
    /// `xTickFormat: "~~"` is the card's own example. A format the reader takes,
    /// a date format, `null` and a lifted `$param` say nothing.
    #[test]
    fn invalid_tick_format_warns_but_a_format_a_date_and_a_param_defer() {
        let spec = |attr: &str| {
            format!(
                "params:\n  f: s\ndata:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{attr}\n"
            )
        };

        let out = parse_spec(&spec("xTickFormat: \"~~\""), Format::Yaml).expect("parses");
        assert_eq!(
            tick_format_warnings(&out),
            [("xTickFormat", "~~")],
            "one warning naming the key and the value; got {:?}",
            out.warnings
        );

        // Either axis, and a value that is not a string.
        let out = parse_spec(&spec("yTickFormat: 5"), Format::Yaml).expect("parses");
        assert_eq!(tick_format_warnings(&out), [("yTickFormat", "5")]);
        let out = parse_spec(&spec("xTickFormat: [s]"), Format::Yaml).expect("parses");
        assert_eq!(
            tick_format_warnings(&out),
            [("xTickFormat", "<non-string>")]
        );

        // The formats of the vendored corpus, the specifiers d3-format reads
        // that it does not, the date formats this build reads, `null` and a
        // `$param`: silent.
        for ok in [
            "xTickFormat: s",
            "yTickFormat: d",
            "yTickFormat: '%'",
            "yTickFormat: '+f'",
            "xTickFormat: '.2s'",
            "xTickFormat: ',d'",
            "xTickFormat: '$,.2f'",
            "xTickFormat: '%b'",
            "xTickFormat: '%Y-%m-%d'",
            "xTickFormat: null",
            "xTickFormat: $f",
        ] {
            let out = parse_spec(&spec(ok), Format::Yaml).expect("parses");
            assert!(
                tick_format_warnings(&out).is_empty(),
                "`{ok}` must not warn; got {:?}",
                out.warnings
            );
        }

        // Other unreadable specifiers warn too, not just the one in the card.
        for bad in [".f", "d3", "++f", "1,0d"] {
            let out =
                parse_spec(&spec(&format!("xTickFormat: '{bad}'")), Format::Yaml).expect("parses");
            assert_eq!(
                tick_format_warnings(&out),
                [("xTickFormat", bad)],
                "`{bad}` must warn"
            );
        }
    }

    fn unread_directive_warnings(out: &ParseOutput) -> Vec<(&str, &str, &str)> {
        out.warnings
            .iter()
            .filter_map(|w| match w {
                ParseWarning::UnreadDateDirective {
                    attribute,
                    value,
                    directive,
                } => Some((attribute.as_str(), value.as_str(), directive.as_str())),
                _ => None,
            })
            .collect()
    }

    /// A date format with a directive this build does not read degrades to the
    /// axis's default text AND names the key, the value and the directive. It
    /// is a different warning from a value that is no format at all, and the two
    /// never both fire for one value.
    #[test]
    fn a_date_format_with_an_unread_directive_names_the_key_the_value_and_the_directive() {
        let spec = |attr: &str| {
            format!(
                "data:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{attr}\n"
            )
        };

        for (written, directive) in [
            ("%K", "%K"),
            ("%Y-%-K", "%-K"),
            ("%b %", "%"),
            ("%Y-%m-%F", "%F"),
        ] {
            let out = parse_spec(&spec(&format!("yTickFormat: '{written}'")), Format::Yaml)
                .expect("parses");
            assert_eq!(
                unread_directive_warnings(&out),
                [("yTickFormat", written, directive)],
                "`{written}` must name `{directive}`; got {:?}",
                out.warnings
            );
            assert!(
                tick_format_warnings(&out).is_empty(),
                "`{written}` is a date format and not `InvalidTickFormat`: {:?}",
                out.warnings
            );
        }

        // A value that names no directive at all is the other warning.
        let out = parse_spec(&spec("xTickFormat: 'abc'"), Format::Yaml).expect("parses");
        assert!(unread_directive_warnings(&out).is_empty());
        assert_eq!(tick_format_warnings(&out), [("xTickFormat", "abc")]);
    }

    /// A malformed tick format under `plotDefaults` is named once, where it is
    /// declared, however many plots inherit it, for the reason a bad tick count
    /// is: the merge into each plot runs after `walk_plot`'s own check.
    #[test]
    fn a_bad_plot_defaults_tick_format_warns_once_however_many_plots_inherit_it() {
        let two_plots = |defaults: &str| {
            format!(
                "data:\n  t:\n    - {{ x: 1, y: 2 }}\nplotDefaults:\n  {defaults}\nvconcat:\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n"
            )
        };
        let bad = parse_spec(&two_plots("yTickFormat: \"~~\""), Format::Yaml).expect("parses");
        assert_eq!(
            tick_format_warnings(&bad),
            [("yTickFormat", "~~")],
            "one warning for the one default; got {:?}",
            bad.warnings
        );

        let good = parse_spec(&two_plots("yTickFormat: s"), Format::Yaml).expect("parses");
        assert!(
            tick_format_warnings(&good).is_empty(),
            "a valid default must not warn; got {:?}",
            good.warnings
        );
    }

    #[test]
    fn unknown_projection_warns_but_supported_defer() {
        // A name outside Mosaic's `ProjectionName` vocabulary resolves to no
        // projection, so the `dot` below draws as an unprojected scatter, AND
        // names itself — mirroring the NonStringLabel check. `mollweide` is a real d3 EXTENSION projection
        // rather than a typo, which is the case worth naming: it is the shape of
        // request this warning exists to answer.
        let bad = "data:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\nprojectionType: mollweide\n";
        let out = parse_spec(bad, Format::Yaml).expect("parses despite unsupported projection");
        assert!(
            out.warnings.iter().any(
                |w| matches!(w, ParseWarning::UnknownProjection { value } if value == "mollweide")
            ),
            "one UnknownProjection naming `mollweide`; got {:?}",
            out.warnings
        );

        // Supported projections and a lifted $param pass silently.
        for ok in [
            "projectionType: albers",
            "projectionType: albers-usa",
            "projectionType: equirectangular",
            "projectionType: mercator",
            "projectionType: orthographic",
            "projectionType: equal-earth",
            "projectionType: transverse-mercator",
            "projectionType: $p",
        ] {
            let src = format!(
                "params:\n  p: 1\ndata:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{ok}\n"
            );
            let o = parse_spec(&src, Format::Yaml).expect("parses");
            assert!(
                !o.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::UnknownProjection { .. })),
                "`{ok}` must not warn; got {:?}",
                o.warnings
            );
        }
    }

    /// **`projectionType` on a MARK is a key no lowerer and no renderer reads.**
    /// Mosaic has no mark-level projection: a projection is a plot attribute and
    /// it replaces the plot's x and y scales, so a mark cannot ask for a
    /// different one. This
    /// build read one for a while, which made the mark option and the plot
    /// attribute two mechanisms with nothing arbitrating between them.
    ///
    /// It now reports as `UnconsumedMarkOption` like `curve` does — including
    /// when the value IS one of Mosaic's names, which is the case a reader would
    /// otherwise expect to work.
    #[test]
    fn a_mark_level_projection_is_a_key_nothing_reads() {
        let mark = |opts: &str| {
            format!("data:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, {opts} }}\n")
        };
        for value in ["mercator", "equal-earth", "mollweide"] {
            let out = parse_spec(&mark(&format!("projectionType: {value}")), Format::Yaml)
                .expect("parses");
            assert!(
                out.warnings.iter().any(|w| matches!(
                    w,
                    ParseWarning::UnconsumedMarkOption { mark, key }
                        if mark == "dot" && key == "projectionType"
                )),
                "`projectionType: {value}` on a mark must report as unconsumed; got {:?}",
                out.warnings
            );
            // And it is NOT judged as a projection name — the vocabulary check
            // is the plot attribute's alone, so a mark-level name neither
            // resolves nor warns about resolving.
            assert!(
                !out.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::UnknownProjection { .. })),
                "a mark-level value is not judged as a projection name; got {:?}",
                out.warnings
            );
        }
    }

    /// A mark that asks for `aspectRatio: 1` on a plot that names a
    /// `projectionType` is refused the combination. The warning is what tells the
    /// author; `ChannelMap::equal_aspect` is what makes it true, and
    /// `crates/brightfield-render/tests/projected_point_map.rs` holds that half.
    #[test]
    fn aspect_ratio_alongside_a_projection_warns() {
        let plot = |mark_opts: &str, attrs: &str| {
            format!("data:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y{mark_opts} }}\n{attrs}")
        };
        let out = parse_spec(
            &plot(", aspectRatio: 1", "projectionType: mercator\n"),
            Format::Yaml,
        )
        .expect("parses");
        assert!(
            out.warnings.iter().any(
                |w| matches!(w, ParseWarning::AspectRatioWithProjection { mark } if mark == "dot")
            ),
            "asking for both warns naming the mark; got {:?}",
            out.warnings
        );

        // Each alone is silent — the warning is about the COMBINATION, and
        // without these two a warning that fired on `aspectRatio` alone would
        // pass the assertion above.
        for (mark_opts, attrs) in [(", aspectRatio: 1", ""), ("", "projectionType: mercator\n")] {
            let out = parse_spec(&plot(mark_opts, attrs), Format::Yaml).expect("parses");
            assert!(
                !out.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::AspectRatioWithProjection { .. })),
                "`{mark_opts}` / `{attrs}` alone must not warn; got {:?}",
                out.warnings
            );
        }

        // An `aspectRatio` on a plot naming a projection this build cannot draw
        // is not the refusal — the plot names no projection, so the mark keeps
        // its equal-aspect frame and hears about the name instead.
        let out = parse_spec(
            &plot(", aspectRatio: 1", "projectionType: mollweide\n"),
            Format::Yaml,
        )
        .expect("parses");
        assert!(
            !out.warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::AspectRatioWithProjection { .. })),
            "an unrecognised projection does not displace `aspectRatio`; got {:?}",
            out.warnings
        );
        assert!(
            out.warnings.iter().any(
                |w| matches!(w, ParseWarning::UnknownProjection { value } if value == "mollweide")
            ),
            "the unrecognised name is what the author hears about; got {:?}",
            out.warnings
        );
    }

    /// **A mark whose kind cannot project is not drawn, and is named.** A plot
    /// that carries a projection has axes in the projection's planar units; a
    /// `barY` or a `line` on it would draw its raw columns against those axes,
    /// which is a second coordinate system laid over the first.
    ///
    /// `crates/brightfield-render`'s `scene::render_entry` is what makes the
    /// "not drawn" half true; this is the half that tells the author.
    #[test]
    fn a_mark_that_cannot_project_is_named_rather_than_drawn() {
        let plot = |kind: &str, attrs: &str| {
            format!("data:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: {kind}, data: {{ from: t }}, x: x, y: y }}\n{attrs}")
        };
        // `dot` and `geo` draw through a projection; nothing else does.
        for kind in ["dot", "geo"] {
            let out = parse_spec(&plot(kind, "projectionType: orthographic\n"), Format::Yaml)
                .expect("parses");
            assert!(
                !out.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::MarkCannotProject { .. })),
                "`{kind}` draws through a projection; got {:?}",
                out.warnings
            );
        }
        for kind in ["line", "barY", "rectY", "text"] {
            let out = parse_spec(&plot(kind, "projectionType: orthographic\n"), Format::Yaml)
                .expect("parses");
            assert!(
                out.warnings.iter().any(|w| matches!(
                    w,
                    ParseWarning::MarkCannotProject { mark, projection }
                        if mark == kind && projection == "orthographic"
                )),
                "`{kind}` cannot project and must be named; got {:?}",
                out.warnings
            );
            // The control: the SAME mark on a plot naming no projection is
            // silent, so the warning is about the projection and not the kind.
            let bare = parse_spec(&plot(kind, ""), Format::Yaml).expect("parses");
            assert!(
                !bare
                    .warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::MarkCannotProject { .. })),
                "`{kind}` on an unprojected plot is fine; got {:?}",
                bare.warnings
            );
        }
    }

    /// **An interval brush over a curved projection is refused, and named.** The
    /// warning is here; `analysis::build_brushable_bindings` is what stops the
    /// interactor being installed, held by
    /// `an_interval_brush_is_not_installed_over_a_curved_projection`.
    #[test]
    fn an_interval_brush_over_a_curved_projection_warns() {
        let plot = |interactor: &str, projection: &str| {
            format!(
                "params:\n  sel: {{ select: crossfilter }}\ndata:\n  t:\n    - {{ x: 1, y: 2 }}\n\
                 plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  \
                 - {{ select: {interactor}, as: $sel }}\nprojectionType: {projection}\n"
            )
        };
        for interactor in ["intervalX", "intervalY", "intervalXY"] {
            // Separable: the per-axis inverse is exact, so the brush stands.
            for ok in ["equirectangular", "mercator", "identity", "reflect-y"] {
                let out = parse_spec(&plot(interactor, ok), Format::Yaml).expect("parses");
                assert!(
                    !out.warnings.iter().any(|w| matches!(
                        w,
                        ParseWarning::IntervalBrushUnderCurvedProjection { .. }
                    )),
                    "`{interactor}` under `{ok}` inverts per axis; got {:?}",
                    out.warnings
                );
            }
            // Curved: no rectangle of degrees stands behind the swept pixels.
            for curved in ["orthographic", "albers", "equal-earth", "conic-conformal"] {
                let out = parse_spec(&plot(interactor, curved), Format::Yaml).expect("parses");
                assert!(
                    out.warnings.iter().any(|w| matches!(
                        w,
                        ParseWarning::IntervalBrushUnderCurvedProjection { interactor: i, projection: p }
                            if i == interactor && p == curved
                    )),
                    "`{interactor}` under `{curved}` must be refused; got {:?}",
                    out.warnings
                );
            }
        }
    }

    #[test]
    fn dollar_in_label_text_degrades_to_derive_round_trip() {
        // A label whose text contains a bare `$ident` (a currency/unit literal
        // like "Cost in $usd") is lifted to an Expression at parse time, so it
        // can't be used verbatim — it warns NonStringLabel and the axis falls
        // back to its derived field-name title. Same substrate as a lifted
        // $param label (recorded deferral); pinned here as a parse→resolve round
        // trip so the documented degrade can't silently change.
        use crate::ast::Component;
        use crate::layout::{resolve_axis_titles, AxisTitle};
        let src = "data:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\nxLabel: Cost in $usd\n";
        let out = parse_spec(src, Format::Yaml).expect("parses");
        assert!(
            out.warnings.iter().any(
                |w| matches!(w, ParseWarning::NonStringLabel { attribute } if attribute == "xLabel")
            ),
            "a $-in-text label warns; got {:?}",
            out.warnings
        );
        let plot = match out.spec.root {
            Some(Component::Plot(p)) => p,
            other => panic!("expected a plot root, got {other:?}"),
        };
        assert_eq!(
            resolve_axis_titles(&plot).x,
            AxisTitle::Derive,
            "a $-in-text xLabel degrades to the derived title"
        );
    }

    /// unknown keys on mark option bags are accepted silently
    /// (open bag — no warning, no error).
    #[test]
    fn mark_unknown_option_is_accepted() {
        let src = "mark: dot\nweirdKey: 42\n";
        let out = parse_spec(src, Format::Yaml).expect("parses with unknown mark option");
        // No UnknownOption warnings for mark option bags — they are open.
        assert!(
            !out.warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::UnknownOption { .. })),
            "mark options are open bags; no UnknownOption warnings expected, got {:?}",
            out.warnings
        );
        // Value is present in the options.
        let m = match out.spec.root.unwrap() {
            Component::Mark(m) => m,
            _ => panic!("not a mark"),
        };
        assert!(m.options.contains_key("weirdKey"));
    }

    /// Statistical-mark options pass parser cleanly
    /// (no SchemaViolation, no UnknownOption warning).
    #[test]
    fn statistical_mark_options_accepted() {
        let cases = [
            ("density", "bandwidth: 0.5"),
            ("density", "normalize: \"max\""),
            ("density", "stack: true"),
            ("densityX", "thresholds: 32"),
            ("regressionY", "ci: 0.95"),
            ("regressionY", "stroke: \"red\""),
        ];
        for (mark, opt) in cases {
            let src = format!("mark: {mark}\n{opt}\n");
            let out = parse_spec(&src, Format::Yaml).expect("parses statistical mark");
            assert!(
                !out.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::UnknownOption { .. })),
                "no UnknownOption warning for {mark}/{opt}; got {:?}",
                out.warnings
            );
        }
    }

    /// a `highlight` interactor's `by:` lifts to a `Param`
    /// ref — symmetric with a producer's `as:` — while its literal `opacity`
    /// override stays a plain value. No `Unimplemented` warning fires (Highlight
    /// is already vocab `Implemented`).
    #[test]
    fn highlight_by_lifts_to_param() {
        let yaml = r#"
params:
  brush: { select: single }
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
  - select: intervalXY
    as: $brush
  - select: highlight
    by: $brush
    opacity: 0.1
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let Some(Component::Plot(plot)) = &out.spec.root else {
            panic!("expected a plot root");
        };
        let hl = plot
            .items
            .iter()
            .find_map(|it| match it {
                Component::Interactor(i) if i.kind == InteractorKind::Highlight => Some(i),
                _ => None,
            })
            .expect("highlight interactor present");
        assert!(
            matches!(hl.options.get("by"), Some(ValueOrParamRef::Param(pr)) if pr.0 == "brush"),
            "`by:` must lift to a Param ref, got {:?}",
            hl.options.get("by")
        );
        assert!(
            matches!(
                hl.options.get("opacity"),
                Some(ValueOrParamRef::Value(SpecValue::Float(f))) if (*f - 0.1).abs() < 1e-9
            ),
            "literal opacity stays a plain value"
        );
        assert!(
            !out.warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::Unimplemented { .. })),
            "highlight is Implemented — no Unimplemented warning"
        );
    }

    /// **A `select: toggle` that names no channel is a click on a shape where
    /// the plot draws shapes, and is named as doing nothing on any other
    /// plot.** The geo plot's `tip` is read too, so a choropleth parses clean.
    #[test]
    fn a_toggle_on_a_plot_of_shapes_is_read_and_elsewhere_is_named() {
        let shapes = r#"
params:
  sel: { select: crossfilter }
plot:
  - mark: geo
    data: { from: t, filterBy: $sel }
    fill: { count: }
    tip: true
  - select: toggle
    as: $sel
"#;
        let out = parse_spec(shapes, Format::Yaml).expect("parses");
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        let analysis = crate::analysis::build_brushable_bindings(&out.spec);
        assert_eq!(
            analysis.iter().map(|b| b.kind).collect::<Vec<_>>(),
            [crate::analysis::BrushKind::Shape],
            "the toggle is a click on a shape"
        );

        let dots = r#"
params:
  sel: { select: crossfilter }
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
  - select: toggle
    as: $sel
"#;
        let out = parse_spec(dots, Format::Yaml).expect("parses");
        let bindings = crate::analysis::validate_interactor_bindings(&out.spec);
        assert!(
            bindings.iter().any(|w| matches!(
                w,
                ParseWarning::InteractorChannelMissing { interactor, channel }
                    if interactor == "toggle" && channel == "channels"
            )),
            "{bindings:?}"
        );
        assert!(crate::analysis::build_brushable_bindings(&out.spec).is_empty());
    }

    /// A `z` that nothing drawn reads is named, unless a region of the same plot
    /// filters by it.
    #[test]
    fn a_channel_only_a_region_reads_is_not_named_as_unread() {
        let unread_on = |mark: &str, channels: &str| {
            let yaml = format!(
                "params:\n  sel: {{ select: crossfilter }}\nplot:\n\
                 - {{ mark: {mark}, data: {{ from: t }}, x: a, y: b, z: shop }}\n\
                 - {{ select: region, channels: [{channels}], as: $sel }}\n"
            );
            let out = parse_spec(&yaml, Format::Yaml).expect("parses");
            out.warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::UnconsumedMarkOption { key, .. } if key == "z"))
        };
        assert!(unread_on("tickX", "x"));
        assert!(!unread_on("tickX", "z"));
        // A cell coloured by a count keeps no `shop` for a region to read.
        assert!(unread_on("cell, fill: { count: }", "z"));
    }
}
