//! Open an example the way Brightfield's window does, over the data files kept
//! beside it.

use std::path::PathBuf;

use brightfield_shell::pipeline::LiveDashboard;

/// Where the address of each large remote file starts in the examples.
const REMOTE: &str = "https://pub-1da360b43ceb401c809f68ca37c7f8a4.r2.dev/data/";

/// The DuckDB extensions an example's data may need from the network.
const EXTENSIONS: [&str; 2] = ["spatial", "datasketches"];

fn vendor() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../brightfield-conformance/vendor")
}

/// The folder of what Mosaic encoded, one file for each example.
#[must_use]
pub fn mosaic_output() -> PathBuf {
    vendor().join("mosaic-output")
}

/// The folder of recorded differences, one file for each example that has any.
#[must_use]
pub fn mosaic_differences() -> PathBuf {
    vendor().join("mosaic-differences")
}

/// The published examples' names, in order.
///
/// # Errors
///
/// When the folder of examples cannot be read.
pub fn examples() -> Result<Vec<String>, String> {
    let dir = examples_dir();
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .filter_map(|f| {
            f.file_name()
                .to_str()?
                .strip_suffix(".yaml")
                .map(str::to_string)
        })
        .collect();
    names.sort();
    Ok(names)
}

fn examples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../brightfield-spec/vendor/mosaic-specs/yaml")
}

/// An example's text, its data files named where they are kept.
///
/// # Errors
///
/// When the example cannot be read.
pub fn source(name: &str) -> Result<String, String> {
    let path = examples_dir().join(format!("{name}.yaml"));
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let data = vendor().join("mosaic-data");
    let data = data
        .canonicalize()
        .map_err(|e| format!("{}: {e}", data.display()))?;
    let data = data.display();
    let text = text.replace(REMOTE, &format!("{data}/remote/"));
    Ok([" ", "'", "\""].iter().fold(text, |t, before| {
        t.replace(&format!("{before}data/"), &format!("{before}{data}/"))
    }))
}

/// Why an example did not open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotOpened {
    /// It needs a DuckDB extension this machine has no copy of and could not fetch.
    Extension(&'static str),
    /// Brightfield refused it, in its own words.
    Refused(String),
}

/// Open an example with every row, since a sampled chart would differ from
/// Mosaic's by which rows it kept.
///
/// # Errors
///
/// As [`NotOpened`] says.
pub fn open(source: &str) -> Result<LiveDashboard, NotOpened> {
    let mut dash = LiveDashboard::load_str(source, None).map_err(not_opened)?;
    dash.set_sample(None);
    Ok(dash)
}

/// Read a refusal as a missing extension when it is one.
#[must_use]
pub fn not_opened(said: String) -> NotOpened {
    missing_extension(&said).map_or(NotOpened::Refused(said), NotOpened::Extension)
}

/// The extension a message says DuckDB could not install or find.
#[must_use]
pub fn missing_extension(said: &str) -> Option<&'static str> {
    let lower = said.to_lowercase();
    let about = [
        "failed to download",
        "extension \"",
        "could not be loaded",
        "not found",
        "install",
    ];
    let extension = lower.contains("extension") && about.iter().any(|a| lower.contains(a));
    EXTENSIONS
        .into_iter()
        .find(|e| extension && lower.contains(e))
}
