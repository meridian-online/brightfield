//! Widen-only launch-anchored scale reconciliation across interactive filter gestures.

use crate::channel::Channel;

use super::{Scale, ScaleSet};

/// Anchor a freshly-inferred scale set to a launch reference, widen-only
/// (launch-anchored scales). Each rebuild infers `fresh` from the current
/// batches and folds it against the immutable `launch` set so the frame of
/// reference holds still while only the data moves — but a gesture that
/// REWRITES the query (a slider changing a `$param`, not a subset filter) can
/// surface rows outside the launch domain, which a hard pin would clip into
/// invisibility, so the anchor widens rather than pins.
///
/// Per channel:
/// - present in BOTH, continuous (Linear / Time / Sequential / Diverging): the launch
///   domain UNIONed with the fresh domain (`min` of mins, `max` of maxes), on
///   the launch range/stops. A subset batch (`fresh ⊆ launch`) yields exactly
///   `launch`, so an ordinary filter gesture stays pixel-identical to a hard
///   pin; a query-rewrite gesture widens to keep the new rows on-plot.
/// - present in BOTH, categorical (Band / Colour) or a scale-kind mismatch:
///   `launch` wins (category positions and colours never churn under a gesture;
///   a param-introduced new category renders as the existing missing-category
///   behaviour — v1 scope).
/// - only in `launch`: `launch`. Only in `fresh`: `fresh` — the case of a mark
///   whose batch was empty at launch (so it contributed no scales) and arrived
///   later, e.g. a raster whose `colorScheme` Fill ramp would otherwise never
///   appear.
#[must_use]
pub fn anchor_scales(launch: &ScaleSet, fresh: ScaleSet) -> ScaleSet {
    // The launch set's canvas, not the fresh one's: the anchor exists so the
    // frame of reference holds still, and the mode is part of that frame.
    let mut anchored = ScaleSet::in_ink(launch.ink());
    // The projection and its extent belong to the launch frame for the same
    // reason the canvas does: they ARE the frame of reference, and a rebuild
    // that dropped them would leave a map's axes in planar units with nothing
    // saying which projection produced them. `fresh` wins only where launch has
    // nothing, which is the mark-arrived-late case the domains take too.
    if let Some(projection) = launch.projection().or_else(|| fresh.projection()) {
        anchored.set_projection(
            projection,
            launch.geo_extent().or_else(|| fresh.geo_extent()),
        );
    }
    // The shapes' frame is the launch frame's too, for the same reason.
    if let Some(frame) = launch.shape_frame().or_else(|| fresh.shape_frame()) {
        anchored.widen_shape_frame(frame);
    }
    // The plot's pixels are the launch frame's, as its scales' ranges are.
    if let Some(frame) = launch.plot_frame().or_else(|| fresh.plot_frame()) {
        anchored.set_plot_frame(frame);
    }
    if let Some(width) = launch.tile_width().or_else(|| fresh.tile_width()) {
        anchored.set_tile_width(width);
    }
    // The lattice is the current batch's, so the fresh set's: a hexgrid over a
    // navigated hexbin draws on the lattice the hexbin is drawn on now.
    if let Some(lattice) = fresh.hex_lattice() {
        anchored.set_hex_lattice(lattice);
    }
    for &ch in Channel::all() {
        let scale = match (launch.get(ch), fresh.get(ch)) {
            (Some(l), Some(f)) => anchor_scale(l, f),
            (Some(l), None) => l.clone(),
            (None, Some(f)) => f.clone(),
            (None, None) => continue,
        };
        anchored.insert(ch, scale);
    }
    anchored
}

/// Fold one channel's `fresh` scale into its `launch` scale per the widen-only
/// rule (see [`anchor_scales`]). Continuous scales widen the launch domain to
/// include fresh; categorical scales and any kind mismatch keep launch.
pub(crate) fn anchor_scale(launch: &Scale, fresh: &Scale) -> Scale {
    match (launch, fresh) {
        (
            Scale::Linear {
                domain_min: lmin,
                domain_max: lmax,
                range_start,
                range_end,
            },
            Scale::Linear {
                domain_min: fmin,
                domain_max: fmax,
                ..
            },
        ) => Scale::Linear {
            domain_min: lmin.min(*fmin),
            domain_max: lmax.max(*fmax),
            range_start: *range_start,
            range_end: *range_end,
        },
        // A log or symlog axis widens on the same rule and in the same DATA
        // units. Without these two arms the pair falls to the kind-mismatch
        // catch-all, which keeps launch — so a log tile whose rows grew past
        // its launch extent would clip them instead of widening.
        (
            Scale::Log {
                domain_min: lmin,
                domain_max: lmax,
                range_start,
                range_end,
            },
            Scale::Log {
                domain_min: fmin,
                domain_max: fmax,
                ..
            },
        ) => Scale::Log {
            domain_min: lmin.min(*fmin),
            domain_max: lmax.max(*fmax),
            range_start: *range_start,
            range_end: *range_end,
        },
        (
            Scale::Symlog {
                domain_min: lmin,
                domain_max: lmax,
                range_start,
                range_end,
            },
            Scale::Symlog {
                domain_min: fmin,
                domain_max: fmax,
                ..
            },
        ) => Scale::Symlog {
            domain_min: lmin.min(*fmin),
            domain_max: lmax.max(*fmax),
            range_start: *range_start,
            range_end: *range_end,
        },
        (
            Scale::Time {
                domain_min_us: lmin,
                domain_max_us: lmax,
                range_start,
                range_end,
            },
            Scale::Time {
                domain_min_us: fmin,
                domain_max_us: fmax,
                ..
            },
        ) => Scale::Time {
            domain_min_us: (*lmin).min(*fmin),
            domain_max_us: (*lmax).max(*fmax),
            range_start: *range_start,
            range_end: *range_end,
        },
        (
            Scale::Sequential {
                domain_min: lmin,
                domain_max: lmax,
                stops,
            },
            Scale::Sequential {
                domain_min: fmin,
                domain_max: fmax,
                ..
            },
        ) => Scale::Sequential {
            domain_min: lmin.min(*fmin),
            domain_max: lmax.max(*fmax),
            stops: stops.clone(),
        },
        // A diverging ramp keeps the launch pivot and stops and widens about
        // that pivot, so the two ends stay the same distance from it.
        (
            Scale::Diverging {
                domain_min: lmin,
                domain_max: lmax,
                pivot,
                stops,
            },
            Scale::Diverging {
                domain_min: fmin,
                domain_max: fmax,
                ..
            },
        ) => {
            let reach = (pivot - lmin.min(*fmin)).max(lmax.max(*fmax) - pivot);
            Scale::Diverging {
                domain_min: pivot - reach,
                domain_max: pivot + reach,
                pivot: *pivot,
                stops: stops.clone(),
            }
        }
        // Categorical (Band / Colour) or a scale-kind mismatch: launch wins.
        (l, _) => l.clone(),
    }
}

#[cfg(test)]
mod tests {
    use crate::channel::Channel;
    use crate::ink::ChartInk;

    use super::super::colour::SequentialScheme;
    use super::super::{Scale, ScaleSet};
    use super::anchor_scales;

    fn linear(min: f64, max: f64) -> Scale {
        Scale::Linear {
            domain_min: min,
            domain_max: max,
            range_start: 0.0,
            range_end: 400.0,
        }
    }

    /// Launch-anchored, widen-only: the pure anchor fold. A SUBSET
    /// fresh domain yields exactly launch (an ordinary filter gesture is
    /// pixel-identical to a hard pin); a SUPERSET fresh domain widens the launch
    /// domain to include it (a query-rewrite gesture keeps new rows on-plot);
    /// a categorical channel keeps launch (no colour/position churn); a channel
    /// present only in fresh (a late-arriving mark) is adopted; only-in-launch
    /// is kept.
    #[test]
    fn anchor_scales_is_widen_only() {
        // Subset fresh → launch exactly (byte-for-byte the launch domain).
        let mut launch = ScaleSet::new();
        launch.insert(Channel::X, linear(0.0, 100.0));
        let mut subset = ScaleSet::new();
        subset.insert(Channel::X, linear(25.0, 75.0));
        let a = anchor_scales(&launch, subset);
        assert_eq!(a.get(Channel::X).unwrap().domain_min(), Some(0.0));
        assert_eq!(a.get(Channel::X).unwrap().domain_max(), Some(100.0));

        // Superset fresh (query rewrite surfaced rows below/above launch) →
        // widened union, so the new rows aren't clipped.
        let mut superset = ScaleSet::new();
        superset.insert(Channel::X, linear(-10.0, 130.0));
        let a = anchor_scales(&launch, superset);
        assert_eq!(a.get(Channel::X).unwrap().domain_min(), Some(-10.0));
        assert_eq!(a.get(Channel::X).unwrap().domain_max(), Some(130.0));

        // One-sided widening keeps the untouched bound at launch.
        let mut below = ScaleSet::new();
        below.insert(Channel::X, linear(-5.0, 40.0));
        let a = anchor_scales(&launch, below);
        assert_eq!(a.get(Channel::X).unwrap().domain_min(), Some(-5.0));
        assert_eq!(
            a.get(Channel::X).unwrap().domain_max(),
            Some(100.0),
            "upper bound stays launch"
        );

        // Sequential widens domain but keeps the LAUNCH ramp stops (colours
        // never re-anchor — the F3 regression class).
        let mut lseq = ScaleSet::new();
        lseq.insert(
            Channel::Fill,
            Scale::Sequential {
                domain_min: 0.0,
                domain_max: 100.0,
                stops: SequentialScheme::Blues.stops(),
            },
        );
        let mut fseq = ScaleSet::new();
        fseq.insert(
            Channel::Fill,
            Scale::Sequential {
                domain_min: 0.0,
                domain_max: 40.0,
                stops: SequentialScheme::Viridis.stops(),
            },
        );
        match anchor_scales(&lseq, fseq).get(Channel::Fill) {
            Some(Scale::Sequential {
                domain_min,
                domain_max,
                stops,
            }) => {
                assert_eq!(
                    (*domain_min, *domain_max),
                    (0.0, 100.0),
                    "subset density → launch domain"
                );
                assert_eq!(
                    *stops,
                    SequentialScheme::Blues.stops(),
                    "launch stops, not fresh's"
                );
            }
            other => panic!("expected Sequential, got {other:?}"),
        }

        // Categorical: launch wins (category order/colours pinned) even when
        // fresh drops a category.
        let mut lcat = ScaleSet::new();
        lcat.insert(
            Channel::Fill,
            Scale::Colour {
                categories: vec!["a".into(), "b".into(), "c".into()],
                palette: ChartInk::LIGHT.categorical.to_vec(),
            },
        );
        let mut fcat = ScaleSet::new();
        fcat.insert(
            Channel::Fill,
            Scale::Colour {
                categories: vec!["c".into()],
                palette: ChartInk::LIGHT.categorical.to_vec(),
            },
        );
        match anchor_scales(&lcat, fcat).get(Channel::Fill) {
            Some(Scale::Colour { categories, .. }) => {
                assert_eq!(categories.len(), 3, "launch categories pinned");
                assert_eq!(categories[2], "c");
            }
            other => panic!("expected Colour, got {other:?}"),
        }

        // Channel only in fresh (a mark whose batch was empty at launch) is
        // adopted; channel only in launch is kept.
        let mut launch_y = ScaleSet::new();
        launch_y.insert(Channel::Y, linear(0.0, 10.0));
        let mut fresh_fill = ScaleSet::new();
        fresh_fill.insert(
            Channel::Fill,
            Scale::Sequential {
                domain_min: 0.0,
                domain_max: 9.0,
                stops: SequentialScheme::Blues.stops(),
            },
        );
        let a = anchor_scales(&launch_y, fresh_fill);
        assert!(a.get(Channel::Y).is_some(), "only-in-launch kept");
        assert!(
            a.get(Channel::Fill).is_some(),
            "only-in-fresh adopted (F2: late raster ramp)"
        );
    }

    /// **A log axis whose rows grew past its launch extent widens to hold
    /// them**, in data units, and keeps its launch pixel range.
    ///
    /// The pair falls to `anchor_scale`'s kind-mismatch catch-all without its
    /// log arm, and that catch-all keeps launch: the anchored domain would
    /// read `[10, 1000]` and a row at 5000 would be clipped off the tile it
    /// belongs on. The two ends are read off the anchored scale, not
    /// recomputed, and `fresh` reaches past launch on BOTH sides so a
    /// one-sided widen cannot pass for the whole rule.
    #[test]
    fn anchor_scales_widens_a_log_axis_past_its_launch_extent() {
        let log = |min, max, range_end| Scale::Log {
            domain_min: min,
            domain_max: max,
            range_start: 0.0,
            range_end,
        };
        let mut launch = ScaleSet::new();
        launch.insert(Channel::X, log(10.0, 1000.0, 400.0));
        let mut fresh = ScaleSet::new();
        fresh.insert(Channel::X, log(2.0, 5000.0, 640.0));

        match anchor_scales(&launch, fresh).get(Channel::X) {
            Some(Scale::Log {
                domain_min,
                domain_max,
                range_start,
                range_end,
            }) => {
                assert_eq!(
                    (*domain_min, *domain_max),
                    (2.0, 5000.0),
                    "the anchored log domain covers launch [10, 1000] and fresh \
                     [2, 5000]; [10, 1000] is the launch extent clipping the \
                     rows that grew past it"
                );
                assert_eq!(
                    (*range_start, *range_end),
                    (0.0, 400.0),
                    "the launch pixel range rides through the widen"
                );
            }
            other => panic!("a log pair anchors to a log scale, got {other:?}"),
        }
    }

    /// The symlog half of the same rule, over a fresh domain that crosses
    /// zero: the anchored domain reaches below it because a fresh row does.
    #[test]
    fn anchor_scales_widens_a_symlog_axis_across_zero() {
        let symlog = |min, max| Scale::Symlog {
            domain_min: min,
            domain_max: max,
            range_start: 0.0,
            range_end: 400.0,
        };
        let mut launch = ScaleSet::new();
        launch.insert(Channel::X, symlog(1.0, 100.0));
        let mut fresh = ScaleSet::new();
        fresh.insert(Channel::X, symlog(-50.0, 300.0));

        match anchor_scales(&launch, fresh).get(Channel::X) {
            Some(Scale::Symlog {
                domain_min,
                domain_max,
                ..
            }) => assert_eq!(
                (*domain_min, *domain_max),
                (-50.0, 300.0),
                "the anchored symlog domain covers launch [1, 100] and fresh \
                 [-50, 300]"
            ),
            other => panic!("a symlog pair anchors to a symlog scale, got {other:?}"),
        }
    }

    // --- a launch-baked inset survives every anchored rebuild ---

    #[test]
    fn inset_survives_anchored_rebuild() {
        // Launch range carries a nonzero inset (45..615, not the un-inset
        // 40..620). anchor_scale copies the launch range verbatim, so the inset
        // rides through every widen-only fold.
        let inset_launch = |min, max| Scale::Linear {
            domain_min: min,
            domain_max: max,
            range_start: 45.0,
            range_end: 615.0,
        };
        let mut launch = ScaleSet::new();
        launch.insert(Channel::X, inset_launch(0.0, 100.0));

        // A widening gesture (superset domain) folds in; range stays launch.
        let mut fresh = ScaleSet::new();
        fresh.insert(Channel::X, linear(-10.0, 130.0)); // linear() ranges 0..400
        match anchor_scales(&launch, fresh).get(Channel::X) {
            Some(Scale::Linear {
                domain_min,
                domain_max,
                range_start,
                range_end,
            }) => {
                assert_eq!((*domain_min, *domain_max), (-10.0, 130.0), "domain widened");
                assert_eq!(
                    (*range_start, *range_end),
                    (45.0, 615.0),
                    "launch range (inset baked in) preserved verbatim"
                );
            }
            other => panic!("expected Linear, got {other:?}"),
        }

        // A subset (filter) gesture is byte-identical to launch, inset included.
        let mut subset = ScaleSet::new();
        subset.insert(Channel::X, linear(25.0, 75.0));
        if let Some(Scale::Linear {
            range_start,
            range_end,
            ..
        }) = anchor_scales(&launch, subset).get(Channel::X)
        {
            assert_eq!(
                (*range_start, *range_end),
                (45.0, 615.0),
                "subset rebuild is inset-identical"
            );
        } else {
            panic!("expected Linear");
        }
    }
}
