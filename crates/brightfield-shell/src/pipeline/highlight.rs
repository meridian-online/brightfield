//! **What `select: highlight` dims in a plot.** A mark's query says of each row
//! whether the selection holds it; here that answer is paired with the style the
//! plot writes for the rows left out, for the mark's renderer to draw with.

use arrow::record_batch::RecordBatch;
use brightfield_render::mark::{build_highlight_state, HighlightState, HighlightStyle};
use brightfield_spec::analysis::{mark_can_honour_highlight, resolve_highlight_style};
use brightfield_spec::ast::{Component, Mark, PlotNode, ValueOrParamRef};
use brightfield_spec::vocab::InteractorKind;

/// The style `plot` draws the rows outside its highlight's selection in, from
/// the first `select: highlight` that names a selection, which is the one the
/// marks are queried by.
pub(super) fn plot_highlight_style(plot: &PlotNode) -> Option<HighlightStyle> {
    plot.items.iter().find_map(|item| match item {
        Component::Interactor(act)
            if act.kind == InteractorKind::Highlight
                && matches!(act.options.get("by"), Some(ValueOrParamRef::Param(_))) =>
        {
            Some(HighlightStyle::from(&resolve_highlight_style(act)))
        }
        _ => None,
    })
}

/// Which of `mark`'s `rows` stay lit under its plot's highlight. `None` at rest,
/// and for a mark no highlight dims.
pub(super) fn mark_highlight(
    mark: &Mark,
    rows: &RecordBatch,
    style: Option<&HighlightStyle>,
) -> Option<HighlightState> {
    let style = style.filter(|_| mark_can_honour_highlight(mark))?;
    build_highlight_state(rows, style)
}
