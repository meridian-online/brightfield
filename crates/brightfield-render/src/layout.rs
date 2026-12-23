//! Chart-internal layout — margins, plot area rect.
//!
//! Uses a fixed margin model with Observable Plot defaults.

use brightfield_spec::layout::{
    SideMargins, DEFAULT_MARGIN_BOTTOM, DEFAULT_MARGIN_LEFT, DEFAULT_MARGIN_RIGHT,
    DEFAULT_MARGIN_TOP,
};

/// Chart layout computed from element bounds and margin settings.
#[derive(Debug, Clone, Copy)]
pub struct ChartLayout {
    /// Total width of the chart element in pixels.
    pub width: f64,
    /// Total height of the chart element in pixels.
    pub height: f64,
    /// Margins around the plot area.
    pub margins: Margins,
    /// Per-side pixel insets pulled off the positional scale RANGES (the
    /// axis-inset round). Applied only in [`ChartLayout::x_range`] /
    /// [`ChartLayout::y_range`] so edge marks render whole inside the frame;
    /// the plot rect (`plot_x_start`..`plot_x_end`, used for the frame clip and
    /// axis lines) is deliberately left un-inset. Default: all zero.
    pub insets: Insets,
}

/// Per-side pixel insets pulled off the positional scale ranges so an edge mark
/// (e.g. a dot sitting at a domain bound) renders its whole disc inside the
/// frame clip instead of clipping to a sliver. Range-side only — domains and
/// the frame clip are untouched. Resolved once at assembly and carried
/// identically by both layout models (render here, ui `chart_layout`), pinned
/// equal by a cross-model agreement test.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Insets {
    /// Pulled off the x range start (left edge).
    pub left: f64,
    /// Pulled off the x range end (right edge).
    pub right: f64,
    /// Pulled off the y range end (top edge — screen y grows downward).
    pub top: f64,
    /// Pulled off the y range start (bottom edge).
    pub bottom: f64,
}

/// Margins around the plot area. Observable Plot defaults.
#[derive(Debug, Clone, Copy)]
pub struct Margins {
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub left: f64,
}

impl Default for Margins {
    /// Observable Plot's defaults, from the spec crate, whose parse-time fit
    /// check (`brightfield_spec::layout::plot_frame_fault`) judges a plot
    /// against the same four numbers this layout draws it in.
    fn default() -> Self {
        Self {
            top: DEFAULT_MARGIN_TOP,
            right: DEFAULT_MARGIN_RIGHT,
            bottom: DEFAULT_MARGIN_BOTTOM,
            left: DEFAULT_MARGIN_LEFT,
        }
    }
}

/// What an axis `extent` long can spend on its two margins once its data area
/// has kept `share` of it, up to `cap` pixels.
fn margin_budget(extent: f64, share: f64, cap: f64) -> f64 {
    (extent - (extent * share).min(cap)).max(0.0)
}

/// What a plot `height` tall leaves its top and bottom margins between them.
///
/// The data area keeps 30% of the height against spare margin, and gives up a
/// third of that where `floors`, the room the text above and below it is drawn
/// in, needs it: a flatter picture still reads, and cut text does not.
fn vertical_margin_budget(height: f64, floors: f64) -> f64 {
    let kept_for_text = margin_budget(height, 0.20, 36.0);
    margin_budget(height, 0.30, 36.0).max(floors.min(kept_for_text))
}

/// Whether a plot `height` tall has room for both `top_floor` and
/// `bottom_floor` beside its data area, so [`Margins::fit_in`] can keep both
/// whole. A plot that has not must give something up to be drawn uncut.
#[must_use]
pub fn margin_floors_fit(height: f64, top_floor: f64, bottom_floor: f64) -> bool {
    let floors = top_floor + bottom_floor;
    !height.is_finite() || height <= 0.0 || floors <= vertical_margin_budget(height, floors)
}

impl Margins {
    /// These margins with every side the spec declared laid over them, and
    /// every side it left alone kept as it is.
    ///
    /// The declared margin is a floor, not the final answer: the caller grows
    /// the result by what the plot's titles and notices need
    /// ([`grow_margins`](crate::title::grow_margins),
    /// [`sample_band_margins`](crate::sample_notice::sample_band_margins)).
    #[must_use]
    pub fn with_declared(self, declared: SideMargins) -> Self {
        Self {
            top: declared.top.unwrap_or(self.top),
            right: declared.right.unwrap_or(self.right),
            bottom: declared.bottom.unwrap_or(self.bottom),
            left: declared.left.unwrap_or(self.left),
        }
    }

    /// Shrink margins proportionally along any axis where they would crowd or
    /// invert a narrowed plot's data area, leaving margins that already fit
    /// untouched.
    ///
    /// `top_floor` preserves a plot heading's vertical band above the frame
    /// whenever the remaining height can still hold the data-area floor.
    /// `bottom_floor` does the same for the tick labels and title below it
    /// ([`crate::axis::x_axis_bottom_floor`]), from what the heading leaves:
    /// both are drawn at a fixed distance from the frame, so a bottom margin
    /// scaled below that floor cuts them at the tile's foot. The spare above
    /// both floors is what a short plot gives up first.
    ///
    /// A plot authored with a generous `marginLeft` for a wider container (such
    /// as a multi-column dashboard reflowed into a half-width split pane) can
    /// otherwise end up with `left + right >= width`, inverting the x-scale and
    /// drawing marks backwards over the axis labels.
    #[must_use]
    pub fn fit_in(self, width: f64, height: f64, top_floor: f64, bottom_floor: f64) -> Self {
        let fit_axis = |near: f64, far: f64, extent: f64, max_margins: f64, floors: (f64, f64)| {
            if !extent.is_finite() || extent <= 0.0 || near + far <= max_margins {
                return (near, far);
            }
            let near_floor = floors.0.clamp(0.0, near).min(max_margins);
            let far_floor = floors.1.clamp(0.0, far).min(max_margins - near_floor);
            let spare_near = near - near_floor;
            let spare_far = far - far_floor;
            let spare = spare_near + spare_far;
            if spare <= 0.0 {
                return (near_floor, far_floor);
            }
            let scale = (max_margins - near_floor - far_floor) / spare;
            (
                near_floor + spare_near * scale,
                far_floor + spare_far * scale,
            )
        };
        let (left, right) = fit_axis(
            self.left,
            self.right,
            width,
            margin_budget(width, 0.45, 80.0),
            (0.0, 0.0),
        );
        let (top, bottom) = fit_axis(
            self.top,
            self.bottom,
            height,
            vertical_margin_budget(height, top_floor + bottom_floor),
            (top_floor, bottom_floor),
        );
        Self {
            top,
            right,
            bottom,
            left,
        }
    }

    /// Reclaim unused vertical margin padding above `top_floor` and below
    /// `bottom_floor` when a categorical band y-axis has `band_count` rows
    /// that would otherwise be compressed below a legible 14 px row pitch.
    ///
    /// Margins that already leave at least `band_count * 14.0` px of plot
    /// height are returned unchanged, and neither margin is ever trimmed
    /// below its own floor (so headings above and x-axis labels/titles below
    /// stay clear of the frame).
    #[must_use]
    pub fn fit_band_y(
        self,
        height: f64,
        band_count: usize,
        top_floor: f64,
        bottom_floor: f64,
    ) -> Self {
        /// Target vertical pitch (px) per horizontal bar row: clears default
        /// `LABEL_SIZE` (11 px with 0.25 descent = 13.75 px) and `BAR_LABEL_SIZE`.
        const BAND_Y_ROW_PITCH: f64 = 14.0;
        if !height.is_finite() || height <= 0.0 || band_count == 0 {
            return self;
        }
        let target_plot = (band_count as f64) * BAND_Y_ROW_PITCH;
        let current_plot = (height - self.top - self.bottom).max(0.0);
        if current_plot >= target_plot {
            return self;
        }
        let needed = target_plot - current_plot;
        let spare_top = (self.top - top_floor.clamp(0.0, self.top)).max(0.0);
        let spare_bottom = (self.bottom - bottom_floor.clamp(0.0, self.bottom)).max(0.0);
        let spare = spare_top + spare_bottom;
        if spare <= 0.0 {
            return self;
        }
        let trim = needed.min(spare);
        let trim_top = trim * (spare_top / spare);
        let trim_bottom = trim - trim_top;
        Self {
            top: self.top - trim_top,
            right: self.right,
            bottom: self.bottom - trim_bottom,
            left: self.left,
        }
    }
}

impl ChartLayout {
    /// Create a chart layout with the given total dimensions and default margins.
    pub fn new(width: f64, height: f64) -> Self {
        Self {
            width,
            height,
            margins: Margins::default(),
            insets: Insets::default(),
        }
    }

    /// Create a chart layout with custom margins.
    pub fn with_margins(width: f64, height: f64, margins: Margins) -> Self {
        Self {
            width,
            height,
            margins,
            insets: Insets::default(),
        }
    }

    /// Create a chart layout with default margins and the given range insets.
    /// The margins (hence the frame clip and axis lines) are unchanged; only
    /// the positional scale ranges pull inward — see [`Insets`].
    pub fn with_insets(width: f64, height: f64, insets: Insets) -> Self {
        Self {
            width,
            height,
            margins: Margins::default(),
            insets,
        }
    }

    /// Create a chart layout composing custom margins with range insets — the
    /// title-aware path. Neither resets the other: `with_margins`
    /// forces `Insets::default` and `with_insets` forces `Margins::default`, so
    /// a titled + inset plot needs this. Margins are the outer budget (grown to
    /// fit axis / plot titles); insets pull the positional RANGE inward. Both
    /// layout models carry the same resolved values.
    pub fn with_margins_and_insets(
        width: f64,
        height: f64,
        margins: Margins,
        insets: Insets,
    ) -> Self {
        Self {
            width,
            height,
            margins,
            insets,
        }
    }

    /// The resolved per-side range insets carried by this layout.
    pub fn insets(&self) -> Insets {
        self.insets
    }

    /// The resolved margins carried by this layout (grown to fit titles).
    pub fn margins(&self) -> Margins {
        self.margins
    }

    /// The plot area x-start (left edge of the data region).
    pub fn plot_x_start(&self) -> f64 {
        self.margins.left
    }

    /// The plot area x-end (right edge of the data region).
    pub fn plot_x_end(&self) -> f64 {
        self.width - self.margins.right
    }

    /// The plot area y-start (top edge of the data region).
    pub fn plot_y_start(&self) -> f64 {
        self.margins.top
    }

    /// The plot area y-end (bottom edge of the data region).
    pub fn plot_y_end(&self) -> f64 {
        self.height - self.margins.bottom
    }

    /// The plot area width.
    pub fn plot_width(&self) -> f64 {
        self.plot_x_end() - self.plot_x_start()
    }

    /// The plot area height.
    pub fn plot_height(&self) -> f64 {
        self.plot_y_end() - self.plot_y_start()
    }

    /// X pixel range for scales, pulled inward by the per-side insets:
    /// `(plot_x_start + inset.left, plot_x_end - inset.right)`. The plot rect
    /// itself (`plot_x_start`/`plot_x_end`) is unchanged, so the frame clip and
    /// axis line stay put while the scale range — and thus every mark and
    /// tick — sits inside them.
    pub fn x_range(&self) -> (f64, f64) {
        (
            self.plot_x_start() + self.insets.left,
            self.plot_x_end() - self.insets.right,
        )
    }

    /// Y pixel range for scales: (bottom, top) — inverted because screen Y goes
    /// down. Scales map domain_min -> range start (bottom) and domain_max ->
    /// range end (top); the insets pull that range inward, so `inset.bottom`
    /// raises the (larger) start pixel and `inset.top` lowers the (smaller) end
    /// pixel.
    pub fn y_range(&self) -> (f64, f64) {
        (
            self.plot_y_end() - self.insets.bottom,
            self.plot_y_start() + self.insets.top,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_layout_defaults_match_observable_plot() {
        let m = Margins::default();
        assert!((m.top - 20.0).abs() < f64::EPSILON);
        assert!((m.right - 20.0).abs() < f64::EPSILON);
        assert!((m.bottom - 30.0).abs() < f64::EPSILON);
        assert!((m.left - 40.0).abs() < f64::EPSILON);
    }

    #[test]
    fn gpu_layout_plot_area() {
        let layout = ChartLayout::new(640.0, 480.0);
        assert!((layout.plot_x_start() - 40.0).abs() < f64::EPSILON);
        assert!((layout.plot_x_end() - 620.0).abs() < f64::EPSILON);
        assert!((layout.plot_y_start() - 20.0).abs() < f64::EPSILON);
        assert!((layout.plot_y_end() - 450.0).abs() < f64::EPSILON);
        assert!((layout.plot_width() - 580.0).abs() < f64::EPSILON);
        assert!((layout.plot_height() - 430.0).abs() < f64::EPSILON);
    }

    #[test]
    fn gpu_layout_ranges() {
        let layout = ChartLayout::new(640.0, 480.0);
        let (x0, x1) = layout.x_range();
        let (y0, y1) = layout.y_range();
        // x range: left margin to right edge (zero-inset default)
        assert!((x0 - 40.0).abs() < f64::EPSILON);
        assert!((x1 - 620.0).abs() < f64::EPSILON);
        // y range: inverted (bottom to top)
        assert!((y0 - 450.0).abs() < f64::EPSILON);
        assert!((y1 - 20.0).abs() < f64::EPSILON);
    }

    #[test]
    fn gpu_layout_ranges_inset() {
        // Per-side insets pull the RANGE inward; the plot rect (frame/axes)
        // stays put. y_range is inverted: bottom (start) rises by inset.bottom,
        // top (end) drops by inset.top.
        let insets = Insets {
            left: 5.0,
            right: 7.0,
            top: 3.0,
            bottom: 9.0,
        };
        let layout = ChartLayout::with_insets(640.0, 480.0, insets);

        // Frame/plot rect is unchanged — the clip and axis lines don't move.
        assert!((layout.plot_x_start() - 40.0).abs() < f64::EPSILON);
        assert!((layout.plot_x_end() - 620.0).abs() < f64::EPSILON);
        assert!((layout.plot_y_start() - 20.0).abs() < f64::EPSILON);
        assert!((layout.plot_y_end() - 450.0).abs() < f64::EPSILON);

        // Scale ranges pull inward by the resolved insets.
        let (x0, x1) = layout.x_range();
        assert!((x0 - 45.0).abs() < f64::EPSILON); // 40 + left 5
        assert!((x1 - 613.0).abs() < f64::EPSILON); // 620 - right 7
        let (y0, y1) = layout.y_range();
        assert!((y0 - 441.0).abs() < f64::EPSILON); // 450 - bottom 9
        assert!((y1 - 23.0).abs() < f64::EPSILON); // 20 + top 3

        assert_eq!(layout.insets(), insets);
    }

    #[test]
    fn declared_sides_replace_the_base_and_undeclared_sides_keep_it() {
        // A base no default equals, so a side that fell back to `Margins::default`
        // instead of the base would show.
        let base = Margins {
            top: 11.0,
            right: 12.0,
            bottom: 13.0,
            left: 14.0,
        };
        let m = base.with_declared(SideMargins {
            left: Some(0.0),
            bottom: Some(50.0),
            ..SideMargins::default()
        });
        assert!(
            (m.left - 0.0).abs() < f64::EPSILON,
            "an explicit 0 lands as 0"
        );
        assert!((m.bottom - 50.0).abs() < f64::EPSILON);
        assert!((m.top - 11.0).abs() < f64::EPSILON, "undeclared top kept");
        assert!(
            (m.right - 12.0).abs() < f64::EPSILON,
            "undeclared right kept"
        );
    }

    #[test]
    fn fit_in_leaves_margins_that_fit_unchanged() {
        let normal = Margins::default();
        let fitted = normal.fit_in(640.0, 480.0, 0.0, 20.75);
        assert_eq!(fitted.top, normal.top);
        assert_eq!(fitted.right, normal.right);
        assert_eq!(fitted.bottom, normal.bottom);
        assert_eq!(fitted.left, normal.left);

        let generous = Margins {
            top: 50.0,
            right: 20.0,
            bottom: 50.0,
            left: 210.0,
        };
        let fitted = generous.fit_in(380.0, 200.0, 37.5, 39.0);
        assert_eq!(fitted.left, 210.0);
        assert_eq!(fitted.right, 20.0);
        assert_eq!(fitted.top, 50.0);
        assert_eq!(fitted.bottom, 50.0);
    }

    /// The data area gives up some of its share to keep the text beside it
    /// whole, and no more than that: past it the floors are said not to fit.
    #[test]
    fn a_short_plots_data_area_gives_way_to_its_text_down_to_a_fifth() {
        let titled = Margins {
            bottom: 50.0,
            ..Margins::default()
        };
        let fitted = titled.fit_in(380.0, 52.0, 0.0, 37.0);
        assert!((fitted.bottom - 37.0).abs() < 1e-9, "{fitted:?}");
        assert!(margin_floors_fit(52.0, 0.0, 37.0));

        assert!(!margin_floors_fit(46.0, 0.0, 37.0));
        let fitted = titled.fit_in(380.0, 46.0, 0.0, 37.0);
        let data = 46.0 - fitted.top - fitted.bottom;
        assert!((data - 9.2).abs() < 1e-9, "{fitted:?}");
    }

    #[test]
    fn fit_in_prevents_inversion_on_narrow_plots_and_preserves_top_floor() {
        // Declared marginLeft (190) + y-title (20) = 210 inside a 172px-wide
        // narrow column would otherwise produce a negative data width (-58px).
        let narrow = Margins {
            top: 68.0,
            right: 20.0,
            bottom: 50.0,
            left: 210.0,
        };
        let fitted = narrow.fit_in(172.0, 120.0, 37.5, 39.0);
        let layout = ChartLayout::with_margins(172.0, 120.0, fitted);
        assert!(
            layout.plot_width() >= 70.0,
            "data width collapsed or inverted: {}",
            layout.plot_width()
        );
        assert!(
            layout.plot_height() >= 35.0,
            "data height collapsed or inverted: {}",
            layout.plot_height()
        );
        assert!(
            fitted.top >= 37.5 - 1e-9,
            "top margin {} encroached on the heading floor 37.5",
            fitted.top
        );
        assert!(
            fitted.bottom >= 39.0 - 1e-9,
            "bottom margin {} encroached on the axis title floor 39",
            fitted.bottom
        );
    }

    #[test]
    fn fit_band_y_reclaims_spare_margins_for_eight_row_bars_without_breaching_floors() {
        let margins = Margins {
            top: 70.0,
            right: 20.0,
            bottom: 50.0,
            left: 130.0,
        };
        let fitted = margins.fit_band_y(190.0, 8, 44.0, 37.0);
        let layout = ChartLayout::with_margins(380.0, 190.0, fitted);
        assert!(
            fitted.top >= 44.0 - 1e-9,
            "top margin {} dipped below heading floor 44",
            fitted.top
        );
        assert!(
            fitted.bottom >= 37.0 - 1e-9,
            "bottom margin {} dipped below axis floor 37",
            fitted.bottom
        );
        assert!(
            layout.plot_height() >= 108.0,
            "expected reclaimed plot height for 8 rows, got {}",
            layout.plot_height()
        );

        // Spacious 3-bar chart stays untouched.
        let untouched = margins.fit_band_y(190.0, 3, 44.0, 37.0);
        assert_eq!(untouched.top, margins.top);
        assert_eq!(untouched.bottom, margins.bottom);
    }
}
