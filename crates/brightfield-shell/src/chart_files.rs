//! Reading a Protocol's `charts/` and `dashboards/` folders into the plain data
//! the asset graph hangs its chart and dashboard nodes from.

use std::path::Path;

use brightfield_model::panel_capture::{filename_slug, CHARTS_DIR, DASHBOARDS_DIR};
use brightfield_protocol::chart_file::{ChartFile, ChartFileKind};

use crate::dashboard_file::chart_names;
use crate::protocol_panels::protocol_tables;

/// The chart and dashboard files in `dir`: `charts/*.yaml`, then
/// `dashboards/*.yaml`, each folder's top level only and sorted by name.
///
/// `skip` is the name of the table the Protocol was opened as. Its own saved
/// dashboard, named for it ignoring case, is passed over, because the dashboard
/// Brightfield generates for that table is already its node and reading the
/// file as a second one would draw the page twice. A file that will not read is
/// passed over too, since one bad file must not hide the rest.
#[must_use]
pub fn chart_files_in(dir: &Path, skip: Option<&str>) -> Vec<ChartFile> {
    let mut files = files_of(dir, CHARTS_DIR, ChartFileKind::Chart, None);
    files.extend(files_of(
        dir,
        DASHBOARDS_DIR,
        ChartFileKind::Dashboard,
        skip,
    ));
    files
}

fn files_of(dir: &Path, folder: &str, kind: ChartFileKind, skip: Option<&str>) -> Vec<ChartFile> {
    let Ok(entries) = std::fs::read_dir(dir.join(folder)) else {
        return Vec::new();
    };
    let mut paths: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "yaml"))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .filter_map(|path| {
            let name = path.file_stem()?.to_str()?.to_string();
            // Save names the file by the slug of the table's name, so that is the name to match.
            if skip.is_some_and(|s| {
                s.eq_ignore_ascii_case(&name) || filename_slug(s).eq_ignore_ascii_case(&name)
            }) {
                return None;
            }
            let text = std::fs::read_to_string(&path).ok()?;
            Some(ChartFile {
                kind,
                name,
                reads: protocol_tables(&text),
                names: match kind {
                    ChartFileKind::Chart => Vec::new(),
                    ChartFileKind::Dashboard => chart_names(&text),
                },
            })
        })
        .collect()
}
