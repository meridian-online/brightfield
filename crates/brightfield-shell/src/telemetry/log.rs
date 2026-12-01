//! Plain-text transparency log showing every event queued or sent.
//!
//! Written to `<config_dir>/telemetry/telemetry.log` headed `# sent or waiting to send`,
//! one JSON event object per line. Bounded at 1 MiB so long-lived installs stay
//! small while keeping the header and newest lines intact.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{DateTime, SecondsFormat, Utc};

/// First line of `telemetry.log`, naming what the lines below represent.
pub const LOG_HEADER: &str = "# sent or waiting to send";

/// File name of the transparency log inside `<config_dir>/telemetry/`.
pub const LOG_FILE_NAME: &str = "telemetry.log";

/// Maximum file size before the log compacts down to its newest half.
pub const MAX_LOG_BYTES: usize = 1024 * 1024;

/// Thread-safe writer for `telemetry.log`.
#[derive(Debug)]
pub struct TransparencyLog {
    path: PathBuf,
    max_bytes: usize,
    lock: Mutex<()>,
}

impl TransparencyLog {
    pub fn new(path: PathBuf) -> Self {
        Self::with_max_bytes(path, MAX_LOG_BYTES)
    }

    pub fn with_max_bytes(path: PathBuf, max_bytes: usize) -> Self {
        Self {
            path,
            max_bytes: max_bytes.max(LOG_HEADER.len() + 64),
            lock: Mutex::new(()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn exists(&self) -> bool {
        self.path.is_file()
    }

    /// Append one pre-serialised JSON event line, creating the file with
    /// [`LOG_HEADER`] if it does not exist yet and compacting if it would
    /// exceed the configured byte cap.
    pub fn append_event_json(&self, json_line: &str) -> io::Result<()> {
        self.append_line(json_line)
    }

    /// Append the opt-out marker line naming the UTC timestamp when sending was
    /// turned off and noting that any unsent events were deleted.
    pub fn append_opt_out(&self, at: DateTime<Utc>) -> io::Result<()> {
        let ts = at.to_rfc3339_opts(SecondsFormat::Secs, true);
        let line = format!("# sending turned off at {ts}; any unsent events were deleted");
        self.append_line(&line)
    }

    fn append_line(&self, line: &str) -> io::Result<()> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let existing_len = fs::metadata(&self.path)
            .map(|m| m.len() as usize)
            .unwrap_or(0);
        if existing_len == 0 {
            let mut file = open_append(&self.path)?;
            writeln!(file, "{LOG_HEADER}")?;
            writeln!(file, "{line}")?;
            return file.flush();
        }
        if existing_len + line.len() + 1 > self.max_bytes {
            self.compact_and_append_locked(line)?;
            return Ok(());
        }
        let mut file = open_append(&self.path)?;
        writeln!(file, "{line}")?;
        file.flush()
    }

    fn compact_and_append_locked(&self, new_line: &str) -> io::Result<()> {
        let content = fs::read_to_string(&self.path).unwrap_or_default();
        let target = (self.max_bytes / 2).max(LOG_HEADER.len() + new_line.len() + 2);
        let mut kept_rev: Vec<&str> = Vec::new();
        let mut used = LOG_HEADER.len() + 1 + new_line.len() + 1;
        for line in content.lines().rev() {
            if line == LOG_HEADER {
                continue;
            }
            let cost = line.len() + 1;
            if used + cost > target {
                break;
            }
            kept_rev.push(line);
            used += cost;
        }
        kept_rev.reverse();

        let partial = self.path.with_extension("log.partial");
        {
            let mut out = open_create_truncate(&partial)?;
            writeln!(out, "{LOG_HEADER}")?;
            for line in kept_rev {
                writeln!(out, "{line}")?;
            }
            writeln!(out, "{new_line}")?;
            out.flush()?;
        }
        fs::rename(&partial, &self.path)
    }
}

fn open_append(path: &Path) -> io::Result<fs::File> {
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

fn open_create_truncate(path: &Path) -> io::Result<fs::File> {
    let mut opts = OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_header_events_and_opt_out_line() {
        let dir = tempfile::tempdir().unwrap();
        let log = TransparencyLog::new(dir.path().join(LOG_FILE_NAME));
        assert!(!log.exists());

        log.append_event_json(r#"{"event":"app_launched"}"#)
            .unwrap();
        let off = DateTime::parse_from_rfc3339("2026-12-01T03:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        log.append_opt_out(off).unwrap();

        let text = fs::read_to_string(log.path()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], LOG_HEADER);
        assert_eq!(lines[1], r#"{"event":"app_launched"}"#);
        assert_eq!(
            lines[2],
            "# sending turned off at 2026-12-01T03:00:00Z; any unsent events were deleted"
        );
    }

    #[test]
    fn compacts_log_above_cap_keeping_header_and_newest_lines() {
        let dir = tempfile::tempdir().unwrap();
        let log = TransparencyLog::with_max_bytes(dir.path().join(LOG_FILE_NAME), 512);
        for i in 0..30 {
            log.append_event_json(&format!(r#"{{"event":"e_{i:02}","pad":"xxxxxxxxxxxx"}}"#))
                .unwrap();
        }
        let text = fs::read_to_string(log.path()).unwrap();
        assert!(text.len() <= 512, "len={}", text.len());
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.first().copied(), Some(LOG_HEADER));
        assert!(lines.last().unwrap().contains("e_29"));
        assert!(!text.contains("e_00"));
    }
}
