//! What a spec load has to SAY.
//!
//! Brightfield already knew which Mosaic features it could not render — the
//! vocabulary registry carries an [`ImplStatus`] per name and [`preflight`]
//! walks a parsed spec collecting every non-`Implemented` one — and it told
//! the user none of it. In parallel, every spec-load entry point in the shell
//! took a `ParseOutput`, moved `.spec` out of it, and dropped `.warnings` on
//! the floor. Two mechanisms, both built, both wired to nothing.
//!
//! [`LoadDiagnostics`] is the one value that carries both, produced by the
//! act of loading a spec and consumed by whatever surface is in front of a
//! person. It is deliberately renderer-free and framework-free: a `String`
//! per line, a severity, and enough structure to group by. The window raises
//! banners off it today; a diagnostics panel will read the same value without
//! this type changing shape.
//!
//! [`ImplStatus`]: brightfield_spec::ImplStatus

use std::fmt;

use brightfield_spec::{ParseWarning, Spec};

use crate::support::{preflight, SupportReport};

/// A strong-evidence chart-quality rule reported in its own analyst banner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CheckRule {
    /// A zero-baseline mark (bar, area, or value-form rect) drawn on a
    /// `log`/`symlog` scale or a fixed numeric domain that omits zero.
    ZeroBaseline,
    /// An analyst-supplied `colorRange` whose colours fail Machado 2009 protan
    /// or deutan distinguishability below the house CVD threshold.
    RedGreenPalette,
}

impl CheckRule {
    /// Short banner heading for this rule (fits on one line beside the dismiss
    /// button).
    #[must_use]
    pub const fn heading(self) -> &'static str {
        match self {
            Self::ZeroBaseline => "Value axis without zero",
            Self::RedGreenPalette => "Hard to tell apart with red-green colour blindness",
        }
    }

    /// Stable notification ID suffix for this rule's banner.
    #[must_use]
    pub const fn id_suffix(self) -> &'static str {
        match self {
            Self::ZeroBaseline => "zero-baseline",
            Self::RedGreenPalette => "red-green-palette",
        }
    }
}

/// How loudly one diagnostic speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DiagnosticSeverity {
    /// Something in the spec will not draw at all. The user is looking at a
    /// picture that is missing a part they asked for.
    Blocking,
    /// Something degraded, was ignored, or is suspect, but the spec still
    /// renders.
    Advisory,
    /// The spec drew as written, and a strong-evidence chart-quality check
    /// advises the analyst under this rule.
    Check(CheckRule),
}

impl DiagnosticSeverity {
    /// A short lowercase label.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Blocking => "blocking",
            Self::Advisory => "advisory",
            Self::Check(_) => "check",
        }
    }
}

/// What kind of thing an advisory says, which decides the heading its banner
/// may truthfully carry. Set from the warning's variant, so rewording a
/// warning's sentence cannot change it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AdvisoryKind {
    /// A key that was ignored or fell back to its default, with nothing else
    /// about the drawing changed.
    UnusedSetting,
    /// A layer, mark, control or interaction that was not drawn, was drawn
    /// differently, or does not work.
    DrawingNote,
    /// A categorical colour scale with more categories than the palette has
    /// colours: the note a tile draws above its chart and a report captions.
    ColoursRepeat,
    /// Pictures that were not drawn, which is known only once each has been
    /// looked for, often after the load.
    Pictures,
}

impl AdvisoryKind {
    /// The kind of `warning`. One arm per variant and no wildcard, so a new
    /// warning chooses its kind before it compiles.
    #[must_use]
    pub fn of(warning: &ParseWarning) -> Self {
        match warning {
            ParseWarning::ColoursRepeat { .. } => Self::ColoursRepeat,
            // A key that was ignored, or whose default was drawn in its place.
            ParseWarning::UnknownOption { .. }
            | ParseWarning::UnusedDataOption { .. }
            | ParseWarning::DeadParam { .. }
            | ParseWarning::NonNumericInset { .. }
            | ParseWarning::NonStringLabel { .. }
            | ParseWarning::InvalidTickCount { .. }
            | ParseWarning::InvalidGridSwitch { .. }
            | ParseWarning::InvalidAxisEndSwitch { .. }
            | ParseWarning::InvalidAxisReverseSwitch { .. }
            | ParseWarning::InvalidScaleSetting { .. }
            | ParseWarning::InvalidRegionsSwitch { .. }
            | ParseWarning::RegionsOnPlotDefaults { .. }
            | ParseWarning::UnreadAxisAttribute { .. }
            | ParseWarning::UnreadPlotSetting { .. }
            | ParseWarning::InvalidTickFormat { .. }
            | ParseWarning::UnreadDateDirective { .. }
            | ParseWarning::TickFormatOnWrongAxis { .. }
            | ParseWarning::AxisAttributeOnWrongAxis { .. }
            | ParseWarning::UnreadAxisEnds { .. }
            | ParseWarning::AxisEndsOnFixedAxis { .. }
            | ParseWarning::AxisEndsThroughZeroOnLog { .. }
            | ParseWarning::AxisAttributeUnderProjection { .. }
            | ParseWarning::FrameSettingUnused { .. }
            | ParseWarning::UnreadColourKey { .. }
            | ParseWarning::UndrawnScale { .. }
            | ParseWarning::UnknownProjection { .. }
            | ParseWarning::AspectRatioWithProjection { .. }
            | ParseWarning::UnconsumedMarkOption { .. }
            | ParseWarning::UnconsumedSort { .. } => Self::UnusedSetting,
            // Something that was not drawn, was drawn differently, or does
            // not work.
            ParseWarning::Unimplemented { .. }
            | ParseWarning::VersionMismatch { .. }
            | ParseWarning::ParamTypeMismatch { .. }
            | ParseWarning::InteractorBindingMissing { .. }
            | ParseWarning::InteractorBindingNonSelection { .. }
            | ParseWarning::InteractorChannelMissing { .. }
            | ParseWarning::LegendBindingNonSelection { .. }
            | ParseWarning::LegendChannelMissing { .. }
            | ParseWarning::UnknownAggregate { .. }
            | ParseWarning::MalformedTransform { .. }
            | ParseWarning::HighlightBindingMissing { .. }
            | ParseWarning::HighlightBindingNonSelection { .. }
            | ParseWarning::HighlightOnAggregate { .. }
            | ParseWarning::HighlightOnNonAdditiveAggregate { .. }
            | ParseWarning::MarkCannotProject { .. }
            | ParseWarning::IntervalBrushUnderCurvedProjection { .. }
            | ParseWarning::IntervalSliderIncomplete { .. }
            | ParseWarning::UnconsumedChannelTransform { .. }
            | ParseWarning::ColourNameShadowsColumn { .. }
            | ParseWarning::BrushOnSplitPlot { .. }
            | ParseWarning::SmallChartsLeftOut { .. }
            | ParseWarning::GroupsDrawnTogether { .. }
            | ParseWarning::MarkDrewNothing { .. }
            // Left out on purpose, so not a setting that failed to be used.
            | ParseWarning::SettingLeftOut { .. } => Self::DrawingNote,
            ParseWarning::PicturesLeftOut { .. } => Self::Pictures,
        }
    }
}

/// One thing a load has to tell the user, already worded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// Blocking, advisory, or chart-quality check.
    pub severity: DiagnosticSeverity,
    /// The Mosaic **wire name** this is about — `rule`, `nearest`,
    /// `symbol`, `barX`. The name as written in the spec, so a reader can
    /// find it by searching their own file. Empty only for diagnostics that
    /// are about the document rather than any one name.
    pub wire_name: String,
    /// Where in the spec it appeared, in words: `mark`, `interactor`,
    /// `input`, `layout`, `parse`, `analysis`.
    pub surface: &'static str,
    /// The sentence to show.
    pub message: String,
    /// What kind of advisory this is. `None` for a blocking diagnostic and for
    /// a chart-quality check, which have banners of their own.
    pub advisory_kind: Option<AdvisoryKind>,
}

impl Diagnostic {
    /// Construct a chart-quality check finding under `rule`.
    #[must_use]
    pub fn check(
        rule: CheckRule,
        surface: &'static str,
        wire_name: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity: DiagnosticSeverity::Check(rule),
            wire_name: wire_name.into(),
            surface,
            message: message.into(),
            advisory_kind: None,
        }
    }

    /// The advisory that words `warning`, with its kind set from the variant.
    fn advisory(warning: &ParseWarning) -> Self {
        Self {
            severity: DiagnosticSeverity::Advisory,
            wire_name: warning_wire_name(warning),
            surface: warning_surface(warning),
            message: warning.to_string(),
            advisory_kind: Some(AdvisoryKind::of(warning)),
        }
    }
}

impl fmt::Display for Diagnostic {
    /// The sentence alone. It names what it is about in its own words, so
    /// the surface and the wire name stay fields a caller can group by and are
    /// not printed before it
    /// (`diagnostic_display_prints_plain_message_without_wire_prefix`).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// Everything one spec load found worth saying.
///
/// Built by [`LoadDiagnostics::collect`] at the point of load, so no entry
/// point can forget: the parse warnings are handed in (only the caller holds
/// the `ParseOutput`), the analysis warnings are handed in, and the preflight
/// walk happens here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadDiagnostics {
    /// The document these are about — a file name, a starting-point id, or
    /// `None` for spec text with no name.
    pub source: Option<String>,
    /// The preflight walk, kept whole so a consumer that wants the typed
    /// identities rather than the worded lines has them.
    pub support: SupportReport,
    /// Every diagnostic, blocking first, then advisory, each group in the
    /// order it was discovered.
    pub diagnostics: Vec<Diagnostic>,
}

impl LoadDiagnostics {
    /// Collect everything one load found.
    ///
    /// `parse_warnings` come off the `ParseOutput` the caller holds;
    /// `analysis_warnings` off the `SpecAnalysis`. Both are taken by
    /// reference rather than looked up, because only the caller has them and
    /// a signature that could be satisfied without them is a signature that
    /// will be.
    #[must_use]
    pub fn collect(
        source: Option<String>,
        spec: &Spec,
        parse_warnings: &[ParseWarning],
        analysis_warnings: &[ParseWarning],
    ) -> Self {
        let support = preflight(spec);
        let mut diagnostics = Vec::new();

        // Blocking first: the things that will not draw.
        for entry in support.blocking() {
            diagnostics.push(Diagnostic {
                severity: DiagnosticSeverity::Blocking,
                wire_name: entry.identity.wire_name().to_string(),
                surface: entry.surface.as_str(),
                message: blocking_sentence(entry.identity.wire_name()),
                advisory_kind: None,
            });
        }

        // Then everything the parse and the analysis observed. Both are
        // ParseWarning, and both were being discarded.
        //
        // One exclusion: the parser raises `Unimplemented` for the same names
        // preflight has just reported as blocking, so passing both through
        // would say each unrenderable feature twice — once loudly and once
        // quietly, in different words. The blocking line is the better of the
        // two (it says what it costs), so the quiet twin is dropped. A
        // `Planned` name is NOT blocking and keeps its advisory line.
        let blocking_names: Vec<&str> = support
            .blocking()
            .iter()
            .map(|e| e.identity.wire_name())
            .collect();
        for warning in parse_warnings.iter().chain(analysis_warnings) {
            if let ParseWarning::Unimplemented { name, .. } = warning {
                if blocking_names.contains(&name.as_str()) {
                    continue;
                }
            }
            diagnostics.push(Diagnostic::advisory(warning));
        }

        Self {
            source,
            support,
            diagnostics,
        }
    }

    /// What a composition found once the data had typed its axes: the warnings
    /// that no parse or analysis of the spec text alone could raise, worded as
    /// every other warning is. Advisory throughout: each is a thing that drew
    /// degraded, and none is a thing that did not draw.
    #[must_use]
    pub fn from_composition(warnings: &[ParseWarning]) -> Self {
        Self::from_composition_with_checks(warnings, Vec::new())
    }

    /// [`Self::from_composition`] together with chart-quality check findings
    /// produced during composition.
    #[must_use]
    pub fn from_composition_with_checks(
        warnings: &[ParseWarning],
        checks: Vec<Diagnostic>,
    ) -> Self {
        let mut diagnostics: Vec<Diagnostic> = warnings.iter().map(Diagnostic::advisory).collect();
        for check in checks {
            if !diagnostics.contains(&check) {
                diagnostics.push(check);
            }
        }
        Self {
            source: None,
            support: SupportReport::default(),
            diagnostics,
        }
    }

    /// These diagnostics with `found` after them, dropping any of `found` that
    /// is already here. The source and the preflight walk are these ones': what
    /// a composition found has neither.
    ///
    /// A composition is rebuilt on every gesture and so is what it found, while
    /// the load's diagnostics are kept; putting the two together each time
    /// rather than storing one in the other is what stops a repaint repeating a
    /// line.
    #[must_use]
    pub fn merged(mut self, found: Self) -> Self {
        for diagnostic in found.diagnostics {
            if !self.diagnostics.contains(&diagnostic) {
                self.diagnostics.push(diagnostic);
            }
        }
        self
    }

    /// `true` iff the load found nothing to say.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.diagnostics.is_empty()
    }

    /// The diagnostics about things that will not draw.
    #[must_use]
    pub fn blocking(&self) -> Vec<&Diagnostic> {
        self.of_severity(DiagnosticSeverity::Blocking)
    }

    /// The diagnostics about things that degraded but still drew.
    #[must_use]
    pub fn advisory(&self) -> Vec<&Diagnostic> {
        self.of_severity(DiagnosticSeverity::Advisory)
    }

    /// All chart-quality check diagnostics, in discovery order.
    #[must_use]
    pub fn checks(&self) -> Vec<&Diagnostic> {
        self.diagnostics
            .iter()
            .filter(|d| matches!(d.severity, DiagnosticSeverity::Check(_)))
            .collect()
    }

    /// Distinct [`CheckRule`] values present in these diagnostics, in first-seen
    /// order (`check_diagnostics_stay_out_of_blocking_advisory_and_notes_and_group_by_rule`).
    #[must_use]
    pub fn check_rules(&self) -> Vec<CheckRule> {
        let mut out: Vec<CheckRule> = Vec::new();
        for d in &self.diagnostics {
            if let DiagnosticSeverity::Check(rule) = d.severity {
                if !out.contains(&rule) {
                    out.push(rule);
                }
            }
        }
        out
    }

    /// The chart-quality check diagnostics for `rule`, in discovery order.
    #[must_use]
    pub fn checks_for(&self, rule: CheckRule) -> Vec<&Diagnostic> {
        self.of_severity(DiagnosticSeverity::Check(rule))
    }

    fn of_severity(&self, severity: DiagnosticSeverity) -> Vec<&Diagnostic> {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == severity)
            .collect()
    }

    /// Every distinct blocking wire name, in first-seen order. What a banner
    /// headline names: a spec with nine unrenderable `rule` marks has one
    /// problem, not nine.
    #[must_use]
    pub fn blocking_names(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for d in self.blocking() {
            if !out.contains(&d.wire_name) {
                out.push(d.wire_name.clone());
            }
        }
        out
    }

    /// The sentence saying a plot's colours repeat, when a plot's categorical
    /// colour scale has more categories than the palette has colours: the one a
    /// panel tile draws above its chart and a headless export prints. Found by
    /// the advisory's kind and not by its words.
    #[must_use]
    pub fn colours_repeat(&self) -> Option<&str> {
        self.diagnostics
            .iter()
            .find(|d| d.advisory_kind == Some(AdvisoryKind::ColoursRepeat))
            .map(|d| d.message.as_str())
    }

    /// Whether any advisory says something was not drawn, was drawn
    /// differently or does not work, repeated colours among them. A banner
    /// over these advisories may say its settings "were not used" only when
    /// this is `false`.
    #[must_use]
    pub fn has_drawing_notes(&self) -> bool {
        self.diagnostics.iter().any(|d| {
            matches!(
                d.advisory_kind,
                Some(AdvisoryKind::DrawingNote | AdvisoryKind::ColoursRepeat)
            )
        })
    }

    /// What a Protocol panel says about itself: each blocking or advisory
    /// diagnostic's sentence, in order, once. Two marks that set the same
    /// unread option word the same sentence, and it is said once. Chart-quality
    /// checks stay in the analyst's banner rather than panel chrome or export
    /// stderr. The one list a panel tile shows above its chart and a headless
    /// export prints on stderr, so the two never disagree.
    #[must_use]
    pub fn notes(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for d in &self.diagnostics {
            if matches!(d.severity, DiagnosticSeverity::Check(_)) {
                continue;
            }
            if !out.contains(&d.message.as_str()) {
                out.push(d.message.as_str());
            }
        }
        out
    }

    /// One line per diagnostic, ready to render.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        self.diagnostics.iter().map(ToString::to_string).collect()
    }
}

/// What a blocking diagnostic says about the feature written as `wire_name`:
/// the feature by its plain name where it has one, with the word the author
/// wrote beside it.
fn blocking_sentence(wire_name: &str) -> String {
    match crate::identity::plain_feature_name(wire_name) {
        Some(plain) => format!(
            "Brightfield cannot show the {plain} (`{wire_name}`) yet, so that part of the chart \
             is not shown."
        ),
        None => format!(
            "Brightfield cannot show `{wire_name}` yet, so that part of the chart is not shown."
        ),
    }
}

/// The wire name a warning is about, or empty when it is about no one name.
fn warning_wire_name(warning: &ParseWarning) -> String {
    match warning {
        ParseWarning::Unimplemented { name, .. } => name.clone(),
        ParseWarning::UnconsumedMarkOption { mark, .. } | ParseWarning::UnconsumedSort { mark } => {
            mark.clone()
        }
        ParseWarning::DeadParam { name }
        | ParseWarning::InteractorBindingMissing { name }
        | ParseWarning::InteractorBindingNonSelection { name }
        | ParseWarning::LegendBindingNonSelection { name }
        | ParseWarning::HighlightBindingMissing { name }
        | ParseWarning::HighlightBindingNonSelection { name } => name.clone(),
        ParseWarning::ParamTypeMismatch { param, .. } => param.clone(),
        ParseWarning::HighlightOnAggregate { mark, .. }
        | ParseWarning::HighlightOnNonAdditiveAggregate { mark, .. } => mark.clone(),
        ParseWarning::UnknownOption { key, .. } | ParseWarning::UnusedDataOption { key, .. } => {
            key.clone()
        }
        ParseWarning::UnknownAggregate { name, .. } => name.clone(),
        ParseWarning::MalformedTransform { transform, .. } => transform.clone(),
        // The transform, not the channel. A banner headlined `x` names
        // something every spec in the corpus contains; `bin` names the word
        // the author actually wrote and can search their own file for.
        ParseWarning::UnconsumedChannelTransform { transform, .. } => transform.clone(),
        // The colliding NAME, not the channel: it is the word the author wrote
        // and the one they can search their own file for.
        ParseWarning::ColourNameShadowsColumn { name, .. } => name.clone(),
        ParseWarning::NonNumericInset { attribute }
        | ParseWarning::NonStringLabel { attribute }
        | ParseWarning::InvalidTickCount { attribute }
        | ParseWarning::InvalidGridSwitch { attribute }
        | ParseWarning::InvalidAxisEndSwitch { attribute }
        | ParseWarning::InvalidAxisReverseSwitch { attribute }
        | ParseWarning::InvalidScaleSetting { attribute, .. }
        | ParseWarning::InvalidTickFormat { attribute, .. }
        | ParseWarning::UnreadDateDirective { attribute, .. }
        | ParseWarning::TickFormatOnWrongAxis { attribute, .. }
        | ParseWarning::AxisAttributeOnWrongAxis { attribute, .. }
        | ParseWarning::AxisAttributeUnderProjection { attribute, .. }
        | ParseWarning::FrameSettingUnused { attribute, .. }
        | ParseWarning::UnreadColourKey { attribute, .. }
        | ParseWarning::UndrawnScale { attribute, .. }
        | ParseWarning::UnreadAxisEnds { attribute, .. }
        | ParseWarning::AxisEndsOnFixedAxis { attribute, .. }
        | ParseWarning::AxisEndsThroughZeroOnLog { attribute, .. }
        | ParseWarning::UnreadPlotSetting { attribute, .. }
        | ParseWarning::UnreadAxisAttribute { attribute, .. } => attribute.clone(),
        ParseWarning::SettingLeftOut { setting, .. } => setting.clone(),
        ParseWarning::UnknownProjection { value } => value.clone(),
        // The key, which is the word the author can search their file for.
        ParseWarning::InvalidRegionsSwitch { .. } | ParseWarning::RegionsOnPlotDefaults { .. } => {
            "regions".to_string()
        }
        ParseWarning::AspectRatioWithProjection { mark }
        | ParseWarning::MarkCannotProject { mark, .. }
        | ParseWarning::GroupsDrawnTogether { mark, .. }
        | ParseWarning::MarkDrewNothing { mark, .. } => mark.clone(),
        ParseWarning::PicturesLeftOut { .. } => "image".to_string(),
        ParseWarning::IntervalBrushUnderCurvedProjection { interactor, .. }
        | ParseWarning::InteractorChannelMissing { interactor, .. }
        | ParseWarning::BrushOnSplitPlot { interactor } => interactor.clone(),
        // The widget the author asked for by name, so the banner names
        // something they can search their own file for.
        ParseWarning::IntervalSliderIncomplete { .. } => "slider".to_string(),
        // The legend's channel, which is the word after `legend:` in the file.
        ParseWarning::LegendChannelMissing { channel } => channel.clone(),
        ParseWarning::VersionMismatch { .. }
        | ParseWarning::ColoursRepeat { .. }
        | ParseWarning::SmallChartsLeftOut { .. } => String::new(),
    }
}

/// Where in the spec a warning came from, in words.
fn warning_surface(warning: &ParseWarning) -> &'static str {
    match warning {
        ParseWarning::Unimplemented { surface, .. } => surface.label(),
        ParseWarning::UnconsumedMarkOption { .. }
        | ParseWarning::UnconsumedSort { .. }
        | ParseWarning::AspectRatioWithProjection { .. }
        | ParseWarning::MarkCannotProject { .. }
        | ParseWarning::GroupsDrawnTogether { .. }
        | ParseWarning::MarkDrewNothing { .. }
        | ParseWarning::PicturesLeftOut { .. }
        | ParseWarning::HighlightOnAggregate { .. }
        | ParseWarning::HighlightOnNonAdditiveAggregate { .. } => "mark",
        ParseWarning::InteractorBindingMissing { .. }
        | ParseWarning::InteractorBindingNonSelection { .. }
        | ParseWarning::InteractorChannelMissing { .. }
        | ParseWarning::IntervalBrushUnderCurvedProjection { .. }
        | ParseWarning::BrushOnSplitPlot { .. }
        | ParseWarning::HighlightBindingMissing { .. }
        | ParseWarning::HighlightBindingNonSelection { .. } => "interactor",
        // The node parses as an interactor (`select:` wins the discriminator)
        // but what is missing is the input widget's, so the surface a reader
        // should look at is the input.
        ParseWarning::IntervalSliderIncomplete { .. } => "input",
        ParseWarning::LegendBindingNonSelection { .. }
        | ParseWarning::LegendChannelMissing { .. } => "legend",
        ParseWarning::ParamTypeMismatch { .. } | ParseWarning::DeadParam { .. } => "param",
        ParseWarning::NonNumericInset { .. }
        // `projectionType` is a plot attribute in Mosaic and this build reads
        // it nowhere else, so an unrecognised name is the plot's — held by
        // `a_mark_level_projection_is_a_key_nothing_reads` (brightfield-spec),
        // which shows a mark-level value is not judged as a projection name.
        | ParseWarning::UnknownProjection { .. }
        | ParseWarning::NonStringLabel { .. }
        | ParseWarning::InvalidTickCount { .. }
        | ParseWarning::InvalidGridSwitch { .. }
        | ParseWarning::InvalidAxisEndSwitch { .. }
        | ParseWarning::InvalidAxisReverseSwitch { .. }
        | ParseWarning::InvalidScaleSetting { .. }
        | ParseWarning::InvalidRegionsSwitch { .. }
        | ParseWarning::RegionsOnPlotDefaults { .. }
        | ParseWarning::InvalidTickFormat { .. }
        | ParseWarning::UnreadDateDirective { .. }
        | ParseWarning::TickFormatOnWrongAxis { .. }
        | ParseWarning::AxisAttributeOnWrongAxis { .. }
        | ParseWarning::AxisAttributeUnderProjection { .. }
        | ParseWarning::FrameSettingUnused { .. }
        | ParseWarning::UnreadColourKey { .. }
        | ParseWarning::UndrawnScale { .. }
        | ParseWarning::ColoursRepeat { .. }
        | ParseWarning::SmallChartsLeftOut { .. }
        | ParseWarning::UnreadAxisEnds { .. }
        | ParseWarning::AxisEndsOnFixedAxis { .. }
        | ParseWarning::AxisEndsThroughZeroOnLog { .. }
        | ParseWarning::UnreadPlotSetting { .. }
        | ParseWarning::SettingLeftOut { .. }
        | ParseWarning::UnreadAxisAttribute { .. } => "plot",
        ParseWarning::UnknownAggregate { .. }
        | ParseWarning::MalformedTransform { .. }
        | ParseWarning::UnconsumedChannelTransform { .. }
        | ParseWarning::ColourNameShadowsColumn { .. } => "channel",
        ParseWarning::UnusedDataOption { .. } => "data",
        ParseWarning::UnknownOption { .. } | ParseWarning::VersionMismatch { .. } => "spec",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_spec::{parse_spec, Format};

    fn diagnose(source: &str) -> LoadDiagnostics {
        let out = parse_spec(source, Format::Yaml).expect("parses");
        let analysis = brightfield_spec::analysis::analyse_spec(&out.spec).expect("analyses");
        LoadDiagnostics::collect(
            Some("test.yaml".to_string()),
            &out.spec,
            &out.warnings,
            &analysis.warnings,
        )
    }

    /// A loading option that changes nothing is said where the window reads it,
    /// and under a heading that says a setting was not used.
    #[test]
    fn dfconf_an_unused_loading_option_is_an_advisory() {
        let d = diagnose(
            "data:\n  t: { type: table, query: SELECT 1 AS a, where: a > 1 }\nplot:\n  - mark: \
             dot\n    data: { from: t }\n    x: a\n    y: a\n",
        );
        assert_eq!(
            d.notes(),
            ["The setting `where` has no effect on the data `t`, so Brightfield ignored it."]
        );
        assert!(!d.has_drawing_notes());
    }

    /// A spec brightfield renders end to end says nothing. A diagnostics
    /// channel that speaks on a clean load is one nobody reads.
    #[test]
    fn dfconf_a_clean_spec_produces_no_diagnostics() {
        let d = diagnose(
            "data:\n  t: { file: t.parquet }\nplot:\n  - mark: dot\n    data: { from: t }\n    \
             x: a\n    y: b\n",
        );
        assert!(d.is_empty(), "clean spec must be silent: {:?}", d.lines());
    }

    /// The blocking entry names the offending feature's WIRE name and where
    /// it appeared — the two things a reader needs to find it in their file.
    #[test]
    fn dfconf_blocking_entry_names_the_wire_name_and_surface() {
        let d = diagnose("plot:\n  - mark: rule\n    data: { from: t }\n");
        assert_eq!(
            d.blocking_names(),
            vec!["rule".to_string()],
            "the unrenderable mark is named: {:?}",
            d.lines()
        );
        let blocking = d.blocking();
        assert_eq!(blocking[0].surface, "mark");
        assert!(
            blocking[0].message.contains("rule"),
            "the sentence names it too: {}",
            blocking[0].message
        );
    }

    /// An unrenderable feature is reported once, not twice. Preflight and the
    /// parser both notice it; only the blocking line — the one that says what
    /// it costs — is shown.
    #[test]
    fn dfconf_an_unrenderable_feature_is_not_reported_twice() {
        let d = diagnose(
            "data:\n  t: { file: t.parquet }\nplot:\n  - mark: rule\n    data: { from: t }\n",
        );
        assert_eq!(d.blocking().len(), 1);
        assert!(
            !d.advisory().iter().any(|a| a.message.contains("rule")),
            "the parser's quieter twin of the blocking line must not also show: {:?}",
            d.lines()
        );
    }

    /// A scale the build does not draw is one advisory, headlined by the key the
    /// author wrote and filed under the plot; it does not block, because the
    /// plot still draws.
    #[test]
    fn dfconf_an_undrawn_scale_is_an_advisory_headlined_by_its_key() {
        let d = diagnose(
            "data:\n  t: { file: t.parquet }\nplot:\n  - mark: dot\n    data: { from: t }\n    \
             x: a\n    y: b\nyScale: identity\n",
        );
        assert!(d.blocking().is_empty(), "{:?}", d.lines());
        let advisory = d.advisory();
        assert_eq!(advisory.len(), 1, "{:?}", d.lines());
        assert_eq!(advisory[0].wire_name, "yScale");
        assert_eq!(advisory[0].surface, "plot");
        assert!(
            advisory[0].message.contains("`yScale: identity`"),
            "{}",
            advisory[0].message
        );
    }

    /// Nine copies of one unrenderable mark are one problem, not nine.
    #[test]
    fn dfconf_repeated_blocker_is_named_once() {
        let mut src = String::from("plot:\n");
        for _ in 0..9 {
            src.push_str("  - mark: rule\n    data: { from: t }\n");
        }
        let d = diagnose(&src);
        assert_eq!(d.blocking().len(), 9, "every occurrence is still recorded");
        assert_eq!(
            d.blocking_names(),
            vec!["rule".to_string()],
            "but the headline names it once"
        );
    }

    /// Parse warnings reach the diagnostics. This is the half that every
    /// spec-load entry point used to drop.
    ///
    /// The vehicle is a `sort:` on the wrong axis. `sort: { y: -x }` on a
    /// `barX` orders the band by the value and IS lowered, so it says nothing;
    /// `sort: { x: -y }` asks for the value axis — a continuous scale — to be
    /// re-ordered, which no lowerer does. Both are asserted, because a
    /// diagnostic that fires on the shape that works is the defect this file
    /// guards from the other side.
    #[test]
    fn dfconf_parse_warnings_reach_the_diagnostics() {
        let refused = diagnose(
            "data:\n  t: { file: t.parquet }\nplot:\n  - mark: barX\n    data: { from: t }\n    \
             x: a\n    y: b\n    sort: { x: -y, limit: 10 }\n",
        );
        let lines = refused.lines();
        assert!(
            lines.iter().any(|l| l.contains("sort")),
            "the uncomputed sort is said: {lines:?}"
        );
        assert!(
            refused.blocking().is_empty(),
            "…as advisory, because the chart still draws"
        );

        let honoured = diagnose(
            "data:\n  t: { file: t.parquet }\nplot:\n  - mark: barX\n    data: { from: t }\n    \
             x: a\n    y: b\n    sort: { y: -x, limit: 10 }\n",
        );
        assert!(
            !honoured.lines().iter().any(|l| l.contains("sort")),
            "the lowered sort must say nothing: {:?}",
            honoured.lines()
        );
    }

    /// Analysis warnings reach them too — `ParamTypeMismatch` and
    /// `DeadParam` live there, not on the ParseOutput.
    #[test]
    fn dfconf_analysis_warnings_reach_the_diagnostics() {
        let d = diagnose(
            "params:\n  count: 42\ndata:\n  t: { file: t.parquet }\nvconcat:\n  - input: table\n    \
             as: $count\n  - plot:\n    - mark: dot\n      data: { from: t }\n      x: a\n      y: b\n",
        );
        let lines = d.lines();
        assert!(
            lines.iter().any(|l| l.contains("count")),
            "the param type mismatch reaches the surface: {lines:?}"
        );
    }

    /// **A bad tick count is named in the warning banner with its
    /// key.** `xTicks: -3` is the card's own example: advisory (the plot
    /// still draws, at the default count), naming `xTicks` as the wire name
    /// and `plot` as the surface, mirroring
    /// `dfconf_blocking_entry_names_the_wire_name_and_surface`'s shape for the
    /// advisory tier.
    #[test]
    fn dfconf_advisory_entry_names_a_bad_tick_count() {
        let d = diagnose(
            "data:\n  t: { file: t.parquet }\nplot:\n  - mark: dot\n    data: { from: t }\n    \
             x: a\n    y: b\nxTicks: -3\n",
        );
        assert!(d.blocking().is_empty(), "the plot still draws: {d:?}");
        let advisory = d.advisory();
        let hit = advisory
            .iter()
            .find(|diag| diag.wire_name == "xTicks")
            .unwrap_or_else(|| panic!("no advisory names `xTicks`: {:?}", d.lines()));
        assert_eq!(hit.surface, "plot");
        assert!(
            hit.message.contains("xTicks"),
            "the sentence names it too: {}",
            hit.message
        );
    }

    /// **A gridline switch that is no `true` or `false` is named in the warning
    /// banner with its key.** `yGrid: 'off'` is an analyst's likely slip:
    /// advisory (the plot still draws, with the gridlines it draws without the
    /// key), naming `yGrid` as the wire name and `plot` as the surface, so the
    /// setting that was dropped is not dropped in silence.
    #[test]
    fn dfconf_advisory_entry_names_a_bad_grid_switch() {
        let d = diagnose(
            "data:\n  t: { file: t.parquet }\nplot:\n  - mark: dot\n    data: { from: t }\n    \
             x: a\n    y: b\nyGrid: 'off'\n",
        );
        assert!(d.blocking().is_empty(), "the plot still draws: {d:?}");
        let advisory = d.advisory();
        let hit = advisory
            .iter()
            .find(|diag| diag.wire_name == "yGrid")
            .unwrap_or_else(|| panic!("no advisory names `yGrid`: {:?}", d.lines()));
        assert_eq!(hit.surface, "plot");
        assert!(
            hit.message.contains("yGrid"),
            "the sentence names it too: {}",
            hit.message
        );

        let quiet = diagnose(
            "data:\n  t: { file: t.parquet }\nplot:\n  - mark: dot\n    data: { from: t }\n    \
             x: a\n    y: b\nyGrid: false\n",
        );
        assert!(
            quiet
                .advisory()
                .iter()
                .all(|diag| diag.wire_name != "yGrid"),
            "a literal switch is not a warning: {:?}",
            quiet.lines()
        );
    }

    /// **An axis-end switch that is no `true` or `false` is named in the warning
    /// banner with its key.** `yZero: 'yes'` is an analyst's likely slip:
    /// advisory (the plot still draws, with the axis ends it draws without the
    /// key), naming `yZero` as the wire name and `plot` as the surface, so the
    /// setting that was dropped is not dropped in silence.
    #[test]
    fn dfconf_advisory_entry_names_a_bad_axis_end_switch() {
        let d = diagnose(
            "data:\n  t: { file: t.parquet }\nplot:\n  - mark: dot\n    data: { from: t }\n    \
             x: a\n    y: b\nyZero: 'yes'\n",
        );
        assert!(d.blocking().is_empty(), "the plot still draws: {d:?}");
        let advisory = d.advisory();
        let hit = advisory
            .iter()
            .find(|diag| diag.wire_name == "yZero")
            .unwrap_or_else(|| panic!("no advisory names `yZero`: {:?}", d.lines()));
        assert_eq!(hit.surface, "plot");
        assert!(
            hit.message.contains("yZero"),
            "the sentence names it too: {}",
            hit.message
        );

        let quiet = diagnose(
            "data:\n  t: { file: t.parquet }\nplot:\n  - mark: dot\n    data: { from: t }\n    \
             x: a\n    y: b\nyZero: true\n",
        );
        assert!(
            quiet
                .advisory()
                .iter()
                .all(|diag| diag.wire_name != "yZero"),
            "a literal switch is not a warning: {:?}",
            quiet.lines()
        );
    }

    /// **An axis-reverse switch that is no `true` or `false` is named in the
    /// warning banner with its key.** `yReverse: 'yes'` is an analyst's likely
    /// slip: advisory (the plot still draws, with the axis running the way it
    /// does without the key), naming `yReverse` as the wire name and `plot` as
    /// the surface, so the setting that was dropped is not dropped in silence.
    #[test]
    fn dfconf_advisory_entry_names_a_bad_axis_reverse_switch() {
        let d = diagnose(
            "data:\n  t: { file: t.parquet }\nplot:\n  - mark: dot\n    data: { from: t }\n    \
             x: a\n    y: b\nyReverse: 'yes'\n",
        );
        assert!(d.blocking().is_empty(), "the plot still draws: {d:?}");
        let advisory = d.advisory();
        let hit = advisory
            .iter()
            .find(|diag| diag.wire_name == "yReverse")
            .unwrap_or_else(|| panic!("no advisory names `yReverse`: {:?}", d.lines()));
        assert_eq!(hit.surface, "plot");
        assert!(
            hit.message.contains("yReverse"),
            "the sentence names it too: {}",
            hit.message
        );

        let quiet = diagnose(
            "data:\n  t: { file: t.parquet }\nplot:\n  - mark: dot\n    data: { from: t }\n    \
             x: a\n    y: b\nyReverse: true\n",
        );
        assert!(
            quiet
                .advisory()
                .iter()
                .all(|diag| diag.wire_name != "yReverse"),
            "a literal switch is not a warning: {:?}",
            quiet.lines()
        );
    }

    /// **A bad tick format is named in the warning banner with its key and
    /// its value.** `xTickFormat: "~~"` is the card's own example: advisory
    /// (the axis still draws, its default text), naming `xTickFormat` as the
    /// wire name, `plot` as the surface, and the value in the sentence, since
    /// the key alone does not say what to change.
    #[test]
    fn dfconf_advisory_entry_names_a_bad_tick_format_and_its_value() {
        let d = diagnose(
            "data:\n  t: { file: t.parquet }\nplot:\n  - mark: dot\n    data: { from: t }\n    \
             x: a\n    y: b\nxTickFormat: \"~~\"\n",
        );
        assert!(d.blocking().is_empty(), "the plot still draws: {d:?}");
        let advisory = d.advisory();
        let hit = advisory
            .iter()
            .find(|diag| diag.wire_name == "xTickFormat")
            .unwrap_or_else(|| panic!("no advisory names `xTickFormat`: {:?}", d.lines()));
        assert_eq!(hit.surface, "plot");
        assert!(
            hit.message.contains("xTickFormat") && hit.message.contains("~~"),
            "the sentence names the key and the value: {}",
            hit.message
        );
    }

    /// A date format with a directive this build does not read is named in the
    /// warning banner with its key, its value and the directive: advisory (the
    /// axis still draws, its default text), naming `xTickFormat` as the wire
    /// name and `plot` as the surface.
    #[test]
    fn dfconf_advisory_entry_names_an_unread_date_directive() {
        let d = diagnose(
            "data:\n  t: { file: t.parquet }\nplot:\n  - mark: dot\n    data: { from: t }\n    \
             x: a\n    y: b\nxTickFormat: \"%B %K\"\n",
        );
        assert!(d.blocking().is_empty(), "the plot still draws: {d:?}");
        let advisory = d.advisory();
        let hit = advisory
            .iter()
            .find(|diag| diag.wire_name == "xTickFormat")
            .unwrap_or_else(|| panic!("no advisory names `xTickFormat`: {:?}", d.lines()));
        assert_eq!(hit.surface, "plot");
        assert!(
            hit.message.contains("xTickFormat")
                && hit.message.contains("%B %K")
                && hit.message.contains("`%K`"),
            "the sentence names the key, the value and the directive: {}",
            hit.message
        );
    }

    /// A colour scale that folds categories into "Other" is known only to a
    /// composition. It reads as an advisory in the words the reader is given,
    /// and a tile finds it by `colours_repeat`.
    #[test]
    fn nine_series_note_that_colours_repeat() {
        let repeat = ParseWarning::ColoursRepeat {
            categories: 9,
            palette: 8,
        };
        let found = LoadDiagnostics::from_composition(&[repeat]);
        assert!(found.blocking().is_empty());
        let advisory = found.advisory();
        assert_eq!(advisory.len(), 1, "{:?}", found.lines());
        assert_eq!(
            advisory[0].message,
            "9 series share 8 colours, so the last 2 are grouped as \"Other\". Highlight the \
             series you care about or split the chart."
        );
        assert_eq!(found.colours_repeat(), Some(advisory[0].message.as_str()));
    }

    /// A diagnostic prints its sentence and nothing before it, and still
    /// holds the surface and the wire name for a caller that groups by them.
    #[test]
    fn diagnostic_display_prints_plain_message_without_wire_prefix() {
        let d = diagnose(
            "data:\n  t: { file: t.parquet }\nplot:\n  - mark: dot\n    data: { from: t }\n    \
             x: a\n    y: b\nxTicks: -3\n",
        );
        let advisory = d.advisory();
        let hit = advisory
            .iter()
            .find(|diag| diag.wire_name == "xTicks")
            .expect("the bad tick count is an advisory");
        assert_eq!(hit.surface, "plot");
        assert_eq!(hit.to_string(), hit.message);
        assert!(hit.message.starts_with("The horizontal axis tick count"));
        assert!(!hit.to_string().starts_with("plot"), "{hit}");

        let blocked = diagnose("plot:\n  - mark: rule\n    data: { from: t }\n");
        let blocking = blocked.blocking();
        assert_eq!(blocking[0].wire_name, "rule");
        assert_eq!(
            blocking[0].to_string(),
            "Brightfield cannot show the rule line (`rule`) yet, so that part of the \
             chart is not shown."
        );
        assert_eq!(blocking[0].advisory_kind, None);
    }

    /// An unused setting beside repeated colours is not a load of unused
    /// settings only, and the repeat note is found by its kind: no sentence
    /// here is searched for its words.
    #[test]
    fn mixed_unused_setting_and_colours_repeat_marks_drawing_notes_and_finds_repeat_by_type() {
        let unused = ParseWarning::InvalidTickCount {
            attribute: "xTicks".to_string(),
        };
        let repeat = ParseWarning::ColoursRepeat {
            categories: 9,
            palette: 8,
        };
        let only_unused = LoadDiagnostics::from_composition(std::slice::from_ref(&unused));
        assert!(!only_unused.has_drawing_notes());
        assert_eq!(only_unused.colours_repeat(), None);
        assert_eq!(
            only_unused.advisory()[0].advisory_kind,
            Some(AdvisoryKind::UnusedSetting)
        );

        let found = LoadDiagnostics::from_composition(&[unused, repeat.clone()]);
        assert!(found.has_drawing_notes());
        assert_eq!(
            found.advisory()[1].advisory_kind,
            Some(AdvisoryKind::ColoursRepeat)
        );
        assert_eq!(found.colours_repeat(), Some(repeat.to_string().as_str()));

        // A sentence that only reads like the repeat note is not one.
        let lookalike = Diagnostic {
            severity: DiagnosticSeverity::Advisory,
            wire_name: String::new(),
            surface: "plot",
            message: repeat.to_string(),
            advisory_kind: Some(AdvisoryKind::UnusedSetting),
        };
        let worded = LoadDiagnostics {
            diagnostics: vec![lookalike],
            ..LoadDiagnostics::default()
        };
        assert_eq!(worded.colours_repeat(), None);
    }

    /// A layer that drew nothing, a control that was not shown and an
    /// interaction that does not work are notes, never unused settings; a
    /// check is neither.
    #[test]
    fn a_warning_that_something_did_not_draw_or_work_is_a_drawing_note() {
        let notes = [
            ParseWarning::MarkDrewNothing {
                mark: "barY".to_string(),
                reason: "its one row had no values it could draw".to_string(),
            },
            ParseWarning::UnconsumedChannelTransform {
                channel: "x".to_string(),
                transform: "bin".to_string(),
            },
            ParseWarning::MarkCannotProject {
                mark: "barY".to_string(),
                projection: "mercator".to_string(),
            },
            ParseWarning::LegendChannelMissing {
                channel: "color".to_string(),
            },
        ];
        for warning in notes {
            assert_eq!(
                AdvisoryKind::of(&warning),
                AdvisoryKind::DrawingNote,
                "{warning}"
            );
            assert!(
                LoadDiagnostics::from_composition(std::slice::from_ref(&warning))
                    .has_drawing_notes()
            );
        }
        let unused = [
            ParseWarning::DeadParam {
                name: "p".to_string(),
            },
            ParseWarning::UnconsumedMarkOption {
                mark: "dot".to_string(),
                key: "tip".to_string(),
            },
        ];
        for warning in unused {
            assert_eq!(
                AdvisoryKind::of(&warning),
                AdvisoryKind::UnusedSetting,
                "{warning}"
            );
        }
        let check = Diagnostic::check(CheckRule::ZeroBaseline, "plot", "yScale", "A check line.");
        assert!(
            !LoadDiagnostics::from_composition_with_checks(&[], vec![check]).has_drawing_notes()
        );
    }

    #[test]
    fn a_load_with_other_advisories_has_no_repeat_note() {
        let crossed = ParseWarning::UndrawnScale {
            attribute: "xScale".to_string(),
            value: "utc".to_string(),
            plot: Some("plot 1".to_string()),
            banded: false,
        };
        let found = LoadDiagnostics::from_composition(&[crossed]);
        assert_eq!(found.colours_repeat(), None);
    }

    /// A tick format on an axis of the other kind is known only to a
    /// composition, which hands it in as a warning. It reads as any other
    /// advisory does, keeps the order it was found in, and is put after a
    /// load's own without repeating one the load already holds.
    #[test]
    fn dfconf_a_crossed_tick_format_from_a_composition_is_an_advisory_and_merges_once() {
        let crossed = ParseWarning::TickFormatOnWrongAxis {
            attribute: "yTickFormat".to_string(),
            value: "%b".to_string(),
            format: "date".to_string(),
            axis: "number".to_string(),
        };
        let found = LoadDiagnostics::from_composition(std::slice::from_ref(&crossed));
        assert!(found.blocking().is_empty());
        let advisory = found.advisory();
        assert_eq!(advisory.len(), 1, "{:?}", found.lines());
        assert_eq!(advisory[0].wire_name, "yTickFormat");
        assert_eq!(advisory[0].surface, "plot");
        assert!(
            advisory[0].message.contains("(`yTickFormat: %b`)")
                && advisory[0]
                    .message
                    .contains("is a date format on a number axis"),
            "{}",
            advisory[0].message
        );

        let load = diagnose(
            "data:\n  t: { file: t.parquet }\nplot:\n  - mark: dot\n    data: { from: t }\n    \
             x: a\n    y: b\nxTickFormat: \"~~\"\n",
        );
        let merged = load.clone().merged(found.clone()).merged(found);
        assert_eq!(
            merged.lines().len(),
            load.lines().len() + 1,
            "{:?}",
            merged.lines()
        );
        assert_eq!(
            merged.lines()[..load.lines().len()],
            load.lines()[..],
            "the load's lines come first, as they were"
        );
    }

    /// An axis instruction that changes nothing on the axis it meets is known
    /// only to a composition, which hands it in as a warning. It reads as an
    /// advisory headed by the key, on the plot, and names the plot and the kind
    /// of axis it met.
    #[test]
    fn dfconf_an_inert_axis_instruction_from_a_composition_is_an_advisory_on_the_plot() {
        let on_a_log_axis = ParseWarning::AxisAttributeOnWrongAxis {
            attribute: "yNice".to_string(),
            plot: Some("sales".to_string()),
            axis: "log".to_string(),
        };
        let under_a_projection = ParseWarning::AxisAttributeUnderProjection {
            attribute: "xReverse".to_string(),
            plot: Some("Chart 2".to_string()),
        };
        let found = LoadDiagnostics::from_composition(&[on_a_log_axis, under_a_projection]);
        assert!(found.blocking().is_empty());
        let advisory = found.advisory();
        assert_eq!(advisory.len(), 2, "{:?}", found.lines());
        assert_eq!(advisory[0].wire_name, "yNice");
        assert_eq!(advisory[1].wire_name, "xReverse");
        for diag in &advisory {
            assert_eq!(diag.surface, "plot");
        }
        assert!(
            advisory[0].message.starts_with("sales: ")
                && advisory[0].message.contains("(`yNice`)")
                && advisory[0].message.contains("a log axis"),
            "{}",
            advisory[0].message
        );
        assert!(
            advisory[1].message.starts_with("Chart 2: ")
                && advisory[1].message.contains("(`xReverse`)")
                && advisory[1].message.contains("has no effect on a map"),
            "{}",
            advisory[1].message
        );
    }

    /// A format a spec is entitled to write draws with no warning: the four
    /// number formats of the vendored corpus, and the date formats this build
    /// reads.
    #[test]
    fn dfconf_a_readable_or_deferred_tick_format_says_nothing() {
        for format in ["s", "d", "%", "+f", ".2s", "%b", "%Y-%m"] {
            let d = diagnose(&format!(
                "data:\n  t: {{ file: t.parquet }}\nplot:\n  - mark: dot\n    data: {{ from: t }}\n    \
                 x: a\n    y: b\nyTickFormat: '{format}'\n"
            ));
            assert!(
                d.advisory()
                    .iter()
                    .all(|diag| diag.wire_name != "yTickFormat"),
                "`{format}` is a format and must not be warned about: {:?}",
                d.lines()
            );
        }
    }

    #[test]
    fn dfconf_highlight_on_non_additive_bar_aggregate_is_an_advisory_diagnostic() {
        let d = diagnose(
            "params:\n  sel: { select: crossfilter }\ndata:\n  t: { file: t.parquet }\n\
             plot:\n  - mark: barX\n    data: { from: t }\n    x: { mean: amount }\n    \
             y: region\n  - select: highlight\n    by: $sel\n",
        );
        assert!(d.blocking().is_empty(), "{:?}", d.lines());
        let found: Vec<_> = d
            .advisory()
            .into_iter()
            .filter(|diag| diag.surface == "mark" && diag.wire_name == "barX")
            .collect();
        assert_eq!(found.len(), 1, "{:?}", d.lines());
        assert!(
            found[0].message.contains("`avg`") && found[0].message.contains("`count` or `sum`"),
            "unexpected diagnostic message: {}",
            found[0].message
        );
    }

    #[test]
    fn check_diagnostics_stay_out_of_blocking_advisory_and_notes_and_group_by_rule() {
        let zero_a = Diagnostic::check(
            CheckRule::ZeroBaseline,
            "plot",
            "yScale",
            "This chart uses a log scale on its vertical axis.",
        );
        let palette = Diagnostic::check(
            CheckRule::RedGreenPalette,
            "plot",
            "colorRange",
            "Colours 1 (#d62728) and 2 (#2ca02c) look too similar.",
        );
        let zero_b = Diagnostic::check(
            CheckRule::ZeroBaseline,
            "plot",
            "yDomain",
            "Chart 2 starts its vertical axis at 10 instead of 0.",
        );

        let found = LoadDiagnostics::from_composition_with_checks(
            &[],
            vec![zero_a.clone(), palette.clone(), zero_b.clone(), zero_a],
        );
        assert!(found.blocking().is_empty());
        assert!(found.advisory().is_empty());
        assert!(found.notes().is_empty());
        assert_eq!(found.checks().len(), 3);
        assert_eq!(
            found.check_rules(),
            vec![CheckRule::ZeroBaseline, CheckRule::RedGreenPalette]
        );
        assert_eq!(found.checks_for(CheckRule::ZeroBaseline).len(), 2);
        assert_eq!(found.checks_for(CheckRule::RedGreenPalette).len(), 1);
        assert_eq!(
            found.checks_for(CheckRule::ZeroBaseline)[0].to_string(),
            "This chart uses a log scale on its vertical axis."
        );
        assert_eq!(CheckRule::ZeroBaseline.heading(), "Value axis without zero");
        assert_eq!(
            CheckRule::RedGreenPalette.heading(),
            "Hard to tell apart with red-green colour blindness"
        );
        assert_eq!(
            DiagnosticSeverity::Check(CheckRule::ZeroBaseline).label(),
            "check"
        );
    }
}
