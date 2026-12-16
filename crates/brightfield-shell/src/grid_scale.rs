//! **The scale a column card's histogram is drawn on**, resolved from the
//! card's choice and the column's moments.
//!
//! Pure arithmetic with no dependency on egui or window state, so the choice
//! (`auto`, `linear`, `log`, `symlog`), its skewness threshold, and its zero /
//! negative fallback note hold in unit tests before any frame is drawn.

use brightfield_engine::ColumnMoments;
use brightfield_spec::layout::ScaleType;

/// Which x scale a column card draws its histogram on: the card's own switch,
/// held for the session and never saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GridScale {
    /// Pick log for skewed positive columns and linear for the rest.
    #[default]
    Auto,
    /// Draw the column on a linear axis.
    Linear,
    /// Draw a positive column on a logarithmic axis.
    Log,
    /// Draw the column on a symmetric-logarithmic axis.
    Symlog,
}

impl GridScale {
    /// All scale choices in the order the card's switch offers them.
    pub const ALL: [Self; 4] = [Self::Auto, Self::Linear, Self::Log, Self::Symlog];

    /// The word the switch offers this scale as.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Linear => "linear",
            Self::Log => "log",
            Self::Symlog => "symlog",
        }
    }
}

/// The resolved axis transform for one column tile and an optional short note
/// for the chart row when the resolved transform differs from a plain linear
/// draw or fell back from `log`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resolved {
    /// The scale kind applied when composing the tile.
    pub scale: ScaleType,
    /// Optional row annotation (`"log x"` or `"linear: has zeros or negatives"`).
    pub note: Option<&'static str>,
}

/// Resolve the x scale a column card draws on.
#[must_use]
pub fn resolve(chosen: GridScale, moments: Option<&ColumnMoments>) -> Resolved {
    let Some(moments) = moments else {
        return Resolved {
            scale: ScaleType::Linear,
            note: None,
        };
    };
    if !moments.min.is_finite() || moments.skew.is_some_and(|s| !s.is_finite()) {
        return Resolved {
            scale: ScaleType::Linear,
            note: None,
        };
    }
    match chosen {
        GridScale::Auto => {
            if moments.skew.is_some_and(|s| s > 3.0) && moments.min > 0.0 {
                Resolved {
                    scale: ScaleType::Log,
                    note: Some("log x"),
                }
            } else {
                Resolved {
                    scale: ScaleType::Linear,
                    note: None,
                }
            }
        }
        GridScale::Linear => Resolved {
            scale: ScaleType::Linear,
            note: None,
        },
        GridScale::Log => {
            if moments.min > 0.0 {
                Resolved {
                    scale: ScaleType::Log,
                    note: None,
                }
            } else {
                Resolved {
                    scale: ScaleType::Linear,
                    note: Some("linear: has zeros or negatives"),
                }
            }
        }
        GridScale::Symlog => Resolved {
            scale: ScaleType::Symlog,
            note: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use brightfield_engine::Distribution;

    use super::*;

    fn moments(min: f64, skew: Option<f64>) -> ColumnMoments {
        ColumnMoments {
            mean: 10.0,
            median: 5.0,
            upper_quartile: Some(15.0),
            p5: Some(min),
            lower_quartile: Some(2.0),
            p95: Some(50.0),
            skew,
            sd: Some(12.0),
            distinct: 10,
            min,
            max: 100.0,
            distribution: Distribution::Values(vec![(min, 1), (100.0, 1)]),
        }
    }

    #[test]
    fn auto_picks_log_past_a_skew_of_three() {
        let m = moments(1.0, Some(3.1));
        assert_eq!(
            resolve(GridScale::Auto, Some(&m)),
            Resolved {
                scale: ScaleType::Log,
                note: Some("log x"),
            }
        );
    }

    #[test]
    fn auto_keeps_a_skewed_column_with_a_zero_linear() {
        let zero = moments(0.0, Some(5.0));
        assert_eq!(
            resolve(GridScale::Auto, Some(&zero)),
            Resolved {
                scale: ScaleType::Linear,
                note: None,
            }
        );

        let neg = moments(-1.0, Some(5.0));
        assert_eq!(
            resolve(GridScale::Auto, Some(&neg)),
            Resolved {
                scale: ScaleType::Linear,
                note: None,
            }
        );
    }

    #[test]
    fn log_falls_back_on_a_negative_and_says_so() {
        let neg = moments(-2.0, Some(0.5));
        assert_eq!(
            resolve(GridScale::Log, Some(&neg)),
            Resolved {
                scale: ScaleType::Linear,
                note: Some("linear: has zeros or negatives"),
            }
        );

        let zero = moments(0.0, Some(0.5));
        assert_eq!(
            resolve(GridScale::Log, Some(&zero)),
            Resolved {
                scale: ScaleType::Linear,
                note: Some("linear: has zeros or negatives"),
            }
        );

        let pos = moments(0.5, Some(0.5));
        assert_eq!(
            resolve(GridScale::Log, Some(&pos)),
            Resolved {
                scale: ScaleType::Log,
                note: None,
            }
        );
    }

    #[test]
    fn auto_keeps_skew_of_three_linear_and_follows_explicit_choices() {
        let boundary = moments(1.0, Some(3.0));
        assert_eq!(
            resolve(GridScale::Auto, Some(&boundary)),
            Resolved {
                scale: ScaleType::Linear,
                note: None,
            }
        );

        let neg = moments(-5.0, Some(0.2));
        assert_eq!(
            resolve(GridScale::Symlog, Some(&neg)),
            Resolved {
                scale: ScaleType::Symlog,
                note: None,
            }
        );
        assert_eq!(
            resolve(GridScale::Linear, Some(&moments(1.0, Some(6.0)))),
            Resolved {
                scale: ScaleType::Linear,
                note: None,
            }
        );
    }

    #[test]
    fn missing_or_non_finite_moments_resolve_linear_with_no_note() {
        for choice in GridScale::ALL {
            assert_eq!(
                resolve(choice, None),
                Resolved {
                    scale: ScaleType::Linear,
                    note: None,
                },
                "missing moments under {choice:?}"
            );
            assert_eq!(
                resolve(choice, Some(&moments(f64::NAN, Some(5.0)))),
                Resolved {
                    scale: ScaleType::Linear,
                    note: None,
                },
                "NaN min under {choice:?}"
            );
            assert_eq!(
                resolve(choice, Some(&moments(f64::INFINITY, Some(5.0)))),
                Resolved {
                    scale: ScaleType::Linear,
                    note: None,
                },
                "infinite min under {choice:?}"
            );
            assert_eq!(
                resolve(choice, Some(&moments(1.0, Some(f64::INFINITY)))),
                Resolved {
                    scale: ScaleType::Linear,
                    note: None,
                },
                "infinite skew under {choice:?}"
            );
        }
    }
}
