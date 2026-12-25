//! The differences already known, each with its cause, and the check that holds
//! what is found to what is recorded.

use std::collections::BTreeSet;
use std::path::Path;

use brightfield_conformance::DeviationRegistry;
use serde::{Deserialize, Serialize};

use crate::compare::Difference;

/// A recorded difference. `cause` names a deviation in `deviations.yaml` or a
/// gap in `gaps.yaml`; it is empty until someone has looked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recorded {
    pub layer: u8,
    pub at: String,
    pub mosaic: String,
    pub brightfield: String,
    #[serde(default)]
    pub cause: String,
}

impl Recorded {
    fn is(&self, d: &Difference) -> bool {
        (self.layer, &self.at, &self.mosaic, &self.brightfield)
            == (d.layer, &d.at, &d.mosaic, &d.brightfield)
    }
}

/// Something Brightfield does not do yet.
#[derive(Debug, Clone, Deserialize)]
pub struct Gap {
    pub id: String,
    pub missing: String,
}

/// The file of recorded differences for one example; none when it has none.
///
/// # Errors
///
/// When the file does not hold a list of differences.
pub fn read(dir: &Path, example: &str) -> Result<Vec<Recorded>, String> {
    let path = dir.join(format!("{example}.yaml"));
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_yaml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Every id a cause may name.
///
/// # Errors
///
/// When `gaps.yaml` cannot be read.
pub fn causes(dir: &Path, deviations: &DeviationRegistry) -> Result<BTreeSet<String>, String> {
    let path = dir.join("gaps.yaml");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let gaps: Vec<Gap> =
        serde_yaml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(gaps
        .into_iter()
        .map(|g| g.id)
        .chain(deviations.iter().map(|d| d.id.clone()))
        .collect())
}

/// What is wrong at one layer: a difference nobody recorded, a recorded one that
/// no longer happens, and a recorded one without a known cause.
#[must_use]
pub fn problems(
    layer: u8,
    found: &[Difference],
    recorded: &[Recorded],
    causes: &BTreeSet<String>,
) -> Vec<String> {
    let mut out = Vec::new();
    for d in found.iter().filter(|d| d.layer == layer) {
        if !recorded.iter().any(|r| r.is(d)) {
            out.push(format!(
                "not recorded: {}: Mosaic {}, Brightfield {}",
                d.at, d.mosaic, d.brightfield
            ));
        }
    }
    for r in recorded.iter().filter(|r| r.layer == layer) {
        if !found.iter().any(|d| r.is(d)) {
            out.push(format!(
                "recorded but no longer so: {}: Mosaic {}, Brightfield {}",
                r.at, r.mosaic, r.brightfield
            ));
        } else if r.cause.is_empty() {
            out.push(format!("no cause given: {}", r.at));
        } else if !causes.contains(&r.cause) {
            out.push(format!("unknown cause {}: {}", r.cause, r.at));
        }
    }
    out
}

/// Write what was found as the record, keeping the cause of each difference
/// that has not changed and leaving a new one's empty.
///
/// # Errors
///
/// When the file cannot be written.
pub fn write(
    dir: &Path,
    example: &str,
    found: &[Difference],
    recorded: &[Recorded],
) -> Result<(), String> {
    let path = dir.join(format!("{example}.yaml"));
    let say = |e: std::io::Error| format!("{}: {e}", path.display());
    if found.is_empty() {
        return if path.exists() {
            std::fs::remove_file(&path).map_err(say)
        } else {
            Ok(())
        };
    }
    let lines: Vec<Recorded> = found
        .iter()
        .map(|d| Recorded {
            layer: d.layer,
            at: d.at.clone(),
            mosaic: d.mosaic.clone(),
            brightfield: d.brightfield.clone(),
            cause: recorded
                .iter()
                .find(|r| r.is(d))
                .map(|r| r.cause.clone())
                .unwrap_or_default(),
        })
        .collect();
    let text = serde_yaml::to_string(&lines).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(say)
}
