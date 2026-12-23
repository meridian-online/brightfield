//! Writing a file's path so that DuckDB's file readers read that file and no other.
//!
//! `read_csv`, `read_parquet`, `read_json_auto` and `read_xlsx` take a path as a pattern, in which
//! `*`, `?` and `[` stand for other characters: `data [x]/a.csv` reads `data x/a.csv` when there is
//! one. DuckDB has no setting that turns this off. A character class of one character stands for
//! that character alone, so `data [[]x]/a.csv` names the one file
//! (`each_reader_loads_the_file_in_a_folder_named_like_a_pattern` in `tests/sources.rs` holds
//! every reader to it).
//!
//! `sqlite_scan` and `ATTACH` take a path as it is, and must be given the plain one.

use std::path::{Component, Path};

/// The characters a reader takes as the start of a pattern. A `]`, `{` or `}` alone is read as
/// itself.
const WILDCARDS: [char; 3] = ['*', '?', '['];

/// `path` written so that a file reader reads the file it names, or `None` when it cannot be: a
/// `\` in a name, which macOS and Linux allow, is a separator to the reader, so a path holding both
/// it and a wildcard has no such spelling. A path with no wildcard is answered
/// as it is.
#[must_use]
pub fn reader_path(path: &str) -> Option<String> {
    if !path.contains(WILDCARDS) {
        return Some(path.to_owned());
    }
    if std::path::MAIN_SEPARATOR != '\\' && path.contains('\\') {
        return None;
    }
    Some(escaped(path))
}

/// `path` with each wildcard written as a class of itself.
pub(crate) fn escaped(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 2);
    for c in path.chars() {
        if WILDCARDS.contains(&c) {
            out.extend(['[', c, ']']);
        } else {
            out.push(c);
        }
    }
    out
}

/// The plain path `pattern` names when it is one [`reader_path`] wrote with a wildcard in it;
/// `None` for a path with no wildcard, and for a pattern that can match more than one name.
#[must_use]
pub fn path_read_by(pattern: &str) -> Option<String> {
    let mut out = String::with_capacity(pattern.len());
    let mut rest = pattern;
    while let Some(at) = rest.find(WILDCARDS) {
        out.push_str(&rest[..at]);
        let class = rest.get(at..at + 3)?;
        let inner = class.strip_prefix('[')?.strip_suffix(']')?;
        if !inner.contains(WILDCARDS) {
            return None;
        }
        out.push_str(inner);
        rest = &rest[at + 3..];
    }
    out.push_str(rest);
    (out != pattern).then_some(out)
}

/// Why no reader can be given `file`, when that is so. A reader matches a name holding a wildcard
/// against the list of what is beside it, so it needs to be able to list the folder above.
///
/// # Errors
///
/// The reason, worded to follow the file's name.
pub(crate) fn check_readable_as_pattern(file: &Path) -> Result<(), String> {
    if reader_path(&file.to_string_lossy()).is_none() {
        return Err(
            "its path has both `\\` and one of `*`, `?` and `[` in it; rename the folder".into(),
        );
    }
    let mut above = std::path::PathBuf::new();
    for part in file.components() {
        if let Component::Normal(name) = part {
            let name = name.to_string_lossy();
            if name.contains(WILDCARDS) {
                std::fs::read_dir(&above).map_err(|e| {
                    format!(
                        "Brightfield cannot list {}, which it needs to do to read a file in \
                         `{name}`, because of the `*`, `?` or `[` in that name ({e}); rename \
                         `{name}` or allow access to the folder above it",
                        above.display()
                    )
                })?;
            }
        }
        above.push(part);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_written_as_a_pattern_and_read_back() {
        for (plain, pattern) in [
            ("/d/data [2024]/a.csv", "/d/data [[]2024]/a.csv"),
            ("/d/what? *new*/a.csv", "/d/what[?] [*]new[*]/a.csv"),
            ("/d/é[*]/a.csv", "/d/é[[][*]]/a.csv"),
        ] {
            assert_eq!(reader_path(plain).as_deref(), Some(pattern));
            assert_eq!(path_read_by(pattern).as_deref(), Some(plain));
        }
        assert_eq!(
            reader_path("/d/{a,b} ]/a.csv").as_deref(),
            Some("/d/{a,b} ]/a.csv")
        );
    }

    #[test]
    fn a_pattern_that_can_match_more_than_one_name_is_no_path() {
        for pattern in [
            "/d/a.csv",
            "/d/*.csv",
            "/d/data [x]/a.csv",
            "/d/data [[]x]/*.csv",
            "/d/[é]/a.csv",
            "/d/a[",
        ] {
            assert_eq!(path_read_by(pattern), None, "{pattern}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_backslash_beside_a_wildcard_cannot_be_written() {
        assert_eq!(reader_path("/d/a\\b [x]/a.csv"), None);
        assert_eq!(
            reader_path("/d/a\\b/a.csv").as_deref(),
            Some("/d/a\\b/a.csv")
        );
    }
}
