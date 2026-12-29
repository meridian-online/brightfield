//! Headless chart rendering: Mosaic spec + Arrow data -> Vello scene.
//!
//! This crate sits downstream of `brightfield-spec` (parsing) and consumes
//! Arrow `RecordBatch` data from the execution engine. It produces a
//! `vello::Scene` ready for composition — no UI-framework dependency.
//!
//! **Dependency chain:** `brightfield-spec` -> `brightfield-render`.
//! No UI framework and no `brightfield-engine` in the dependency list.

pub mod arrow_path;
pub mod asset_scene;
pub mod axis;
pub mod canvas_host;
pub mod channel;
pub mod contour;
pub mod curve;
pub mod delaunay;
pub mod facet;
pub mod frame_ink;
pub mod grid;
pub mod ink;
pub mod inset;
pub mod kde;
pub mod layout;
pub mod legend;
pub mod mark;
pub mod marker;
pub mod model_scene;
pub mod nearest;
pub mod opacity;
pub(crate) mod paint;
pub mod past_ends;
pub mod pick;
pub mod regions;
pub mod sample_notice;
pub mod sample_policy;
pub mod scale;
pub mod scene;
pub mod screen_lock;
pub mod selection;
pub mod symbol;
pub mod text;
pub mod title;
pub mod tooltip;
pub mod transition;
pub mod vello_renderer;

// Re-exports for downstream consumers.
pub use asset_scene::GraphMarks;
pub use canvas_host::{CanvasHost, ChartSurface, OverlayPainter};
pub use channel::ChannelMap;
pub use frame_ink::FrameInk;
pub use layout::ChartLayout;
pub use mark::{HighlightState, Interpolation, MarkRenderer};
pub use nearest::{find_nearest, NearestHit, NearestMode};
pub use scale::{infer_scales_multi, Scale, ScaleSet, ViewExtent};
pub use scene::{build_chart_scene, build_multi_mark_scene, PlotOptions};
pub use selection::{render_committed_selection, CommittedSelection, Selected};
pub use title::{grow_margins, grow_margins_at, resolve_titles, ResolvedTitles};
pub use tooltip::TooltipContent;
pub use transition::{Transition, TransitionState};
pub use vello_renderer::VelloRenderer;
