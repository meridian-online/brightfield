//! Typed, allowlisted usage telemetry events.
//!
//! Every event variant and property value is a closed enum or Meridian-published
//! catalogue identifier. Paths, file names, column names, cell values, SQL text,
//! Protocol names and raw error strings cannot enter this type.

use std::path::Path;

use serde_json::{Map, Value};

/// Every shipped event name, in the order documented in `docs/telemetry.md`.
pub const ALL_EVENT_NAMES: &[&str] = &[
    "app_launched",
    "file_opened",
    "start_taken",
    "stage_opened",
    "chart_made",
    "protocol_run",
    "file_open_failed",
    "last_session_crashed",
    "command_refused",
    "operation_form_abandoned",
    "lake_dataset_opened",
    "chart_exported",
    "share_used",
];

/// Every common property key that may appear on a wire event.
pub const COMMON_PROPERTY_KEYS: &[&str] = &[
    "app",
    "app_version",
    "edition",
    "arch",
    "region",
    "$geoip_disable",
    "$os",
    "$os_version",
    "$lib",
    "$lib_version",
];

/// Every event-specific property key that may appear on a wire event.
pub const EVENT_PROPERTY_KEYS: &[&str] = &[
    "format",
    "how",
    "size_band",
    "start_id",
    "stage",
    "mark_type",
    "outcome",
    "failing_operator",
    "failure_kind",
    "reads_remote",
    "reads_open_lake",
    "rerun",
    "previous_version",
    "command_id",
    "context",
    "operation_id",
    "dataset",
    "action",
];

/// Closed set of file formats reported on `file_opened` and `file_open_failed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileFormat {
    Csv,
    Tsv,
    Parquet,
    Json,
    Ndjson,
    Xlsx,
    Duckdb,
    Sqlite,
    Yaml,
    Zip,
    Other,
}

impl FileFormat {
    /// Classify a path purely from its file extension; never retains the name.
    pub fn from_path(path: &Path) -> Self {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase());
        match ext.as_deref() {
            Some("csv") => Self::Csv,
            Some("tsv") => Self::Tsv,
            Some("parquet" | "pq") => Self::Parquet,
            Some("json") => Self::Json,
            Some("ndjson" | "jsonl") => Self::Ndjson,
            Some("xlsx" | "xls" | "ods") => Self::Xlsx,
            Some("duckdb" | "ddb") => Self::Duckdb,
            Some("sqlite" | "sqlite3" | "db") => Self::Sqlite,
            Some("yaml" | "yml") => Self::Yaml,
            Some("zip") => Self::Zip,
            _ => Self::Other,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Tsv => "tsv",
            Self::Parquet => "parquet",
            Self::Json => "json",
            Self::Ndjson => "ndjson",
            Self::Xlsx => "xlsx",
            Self::Duckdb => "duckdb",
            Self::Sqlite => "sqlite",
            Self::Yaml => "yaml",
            Self::Zip => "zip",
            Self::Other => "other",
        }
    }
}

/// How an opened file arrived in Brightfield.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OpenHow {
    Picker,
    Drop,
    Finder,
    Cli,
    Recent,
}

impl OpenHow {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Picker => "picker",
            Self::Drop => "drop",
            Self::Finder => "finder",
            Self::Cli => "cli",
            Self::Recent => "recent",
        }
    }
}

/// Coarse file-size band reported on `file_opened`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SizeBand {
    Under1Mb,
    From1To10Mb,
    From10To100Mb,
    From100MbTo1Gb,
    Over1Gb,
    Unknown,
}

impl SizeBand {
    pub const fn from_bytes(bytes: Option<u64>) -> Self {
        const MIB: u64 = 1024 * 1024;
        const GIB: u64 = 1024 * MIB;
        match bytes {
            None => Self::Unknown,
            Some(b) if b < MIB => Self::Under1Mb,
            Some(b) if b < 10 * MIB => Self::From1To10Mb,
            Some(b) if b < 100 * MIB => Self::From10To100Mb,
            Some(b) if b < GIB => Self::From100MbTo1Gb,
            Some(_) => Self::Over1Gb,
        }
    }

    pub fn from_path(path: &Path) -> Self {
        let len = std::fs::metadata(path)
            .ok()
            .filter(|m| m.is_file())
            .map(|m| m.len());
        Self::from_bytes(len)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Under1Mb => "<1mb",
            Self::From1To10Mb => "1mb-10mb",
            Self::From10To100Mb => "10mb-100mb",
            Self::From100MbTo1Gb => "100mb-1gb",
            Self::Over1Gb => ">=1gb",
            Self::Unknown => "unknown",
        }
    }
}

/// Coarse reason why a file failed to open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileOpenFailureKind {
    Unreadable,
    Unsupported,
    TooLarge,
    SandboxRefused,
    Other,
}

impl FileOpenFailureKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unreadable => "unreadable",
            Self::Unsupported => "unsupported",
            Self::TooLarge => "too_large",
            Self::SandboxRefused => "sandbox_refused",
            Self::Other => "other",
        }
    }

    /// Classify an internal error message into a fixed enum value without ever
    /// retaining the message text.
    pub fn classify_message(message: &str) -> Self {
        let lower = message.to_ascii_lowercase();
        if lower.contains("sandbox")
            || lower.contains("permission denied")
            || lower.contains("operation not permitted")
            || lower.contains("grant")
            || ACCESS_WORDS.iter().any(|words| lower.contains(words))
        {
            Self::SandboxRefused
        } else if lower.contains("too large")
            || lower.contains("exceeds")
            || lower.contains("limit")
        {
            Self::TooLarge
        } else if lower.contains("unsupported")
            || lower.contains("not a supported")
            || lower.contains("unknown format")
            || lower.contains("cannot open")
        {
            Self::Unsupported
        } else if lower.contains("no such file")
            || lower.contains("not found")
            || lower.contains("could not read")
            || lower.contains("unreadable")
            || lower.contains("i/o")
        {
            Self::Unreadable
        } else {
            Self::Other
        }
    }
}

/// The words Brightfield's own sentences use for a folder or file it has no access to, in lower
/// case: what [`FileOpenFailureKind::classify_message`] reads as a sandbox refusal beside the
/// system's words for one.
const ACCESS_WORDS: [&str; 5] = [
    "needs access to",
    "needs permission to",
    "allow access",
    "blocked access",
    "cannot access",
];

/// Ribbon stage tab reported on `stage_opened` and `command_refused`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StageName {
    Connect,
    Shape,
    Model,
    Publish,
}

impl StageName {
    pub const fn from_ribbon_stage(stage: brightfield_keys::ribbon::Stage) -> Self {
        match stage {
            brightfield_keys::ribbon::Stage::Connect => Self::Connect,
            brightfield_keys::ribbon::Stage::Shape => Self::Shape,
            brightfield_keys::ribbon::Stage::Model => Self::Model,
            brightfield_keys::ribbon::Stage::Publish => Self::Publish,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Connect => "connect",
            Self::Shape => "shape",
            Self::Model => "model",
            Self::Publish => "publish",
        }
    }
}

/// Outcome of a Protocol Run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProtocolRunOutcome {
    Succeeded,
    Failed,
    Stopped,
}

impl ProtocolRunOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
        }
    }
}

/// Coarse reason why a Protocol Run failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProtocolRunFailureKind {
    StepFailed,
    SandboxRefused,
    EditionRefused,
    Untrusted,
    ManifestInvalid,
    RunnerError,
    Other,
}

impl ProtocolRunFailureKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StepFailed => "step_failed",
            Self::SandboxRefused => "sandbox_refused",
            Self::EditionRefused => "edition_refused",
            Self::Untrusted => "untrusted",
            Self::ManifestInvalid => "manifest_invalid",
            Self::RunnerError => "runner_error",
            Self::Other => "other",
        }
    }
}

/// Map an arcform operator or step kind onto a closed allowlist of operator
/// identifiers so user-chosen step names cannot enter `failing_operator`.
pub fn classify_operator_kind(raw: &str) -> &'static str {
    let trimmed = raw.trim().to_ascii_lowercase();
    let short = trimmed.rsplit('/').next().unwrap_or(&trimmed);
    let base = short.split('@').next().unwrap_or(short);
    match base {
        "sql" => "sql",
        "command" => "command",
        "hook" => "hook",
        "http_fetch" | "http-fetch" => "http_fetch",
        "archive_extract" | "archive-extract" => "archive_extract",
        "finetype_profile" | "finetype-profile" => "finetype_profile",
        "finetype_validate" | "finetype-validate" => "finetype_validate",
        "finetype_schema" | "finetype-schema" => "finetype_schema",
        "finetype_cast" | "finetype-cast" => "finetype_cast",
        "filter_rows" | "filter-rows" => "filter_rows",
        "select_columns" | "select-columns" => "select_columns",
        "rename_column" | "rename-column" => "rename_column",
        "hide_column" | "hide-column" => "hide_column",
        "cast_column" | "cast-column" => "cast_column",
        "derive_column" | "derive-column" => "derive_column",
        "fill_nulls" | "fill-nulls" => "fill_nulls",
        "dedupe_rows" | "dedupe-rows" => "dedupe_rows",
        "limit_rows" | "limit-rows" => "limit_rows",
        "summarise_rows" | "summarise-rows" => "summarise_rows",
        "join_tables" | "join-tables" => "join_tables",
        "append_rows" | "append-rows" => "append_rows",
        _ => "other",
    }
}

/// Extract a Meridian open-lake catalogue dataset slug from a URL targeting
/// `openlake.meridian.online`. Requires a `<collection>/<dataset>.<ext>` path
/// carrying a known tabular extension and returns `None` for any other host or
/// shape (`open_lake_slug_extracts_only_meridian_open_lake_paths`).
pub fn open_lake_dataset_slug(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    if !host.eq_ignore_ascii_case("openlake.meridian.online") {
        return None;
    }
    let path = parsed.path().trim_matches('/');
    if path.is_empty() || !path.contains('/') {
        return None;
    }
    let trimmed = [
        ".parquet", ".pq", ".csv", ".tsv", ".json", ".ndjson", ".duckdb",
    ]
    .iter()
    .find_map(|ext| path.strip_suffix(ext))?;
    if trimmed.is_empty()
        || trimmed.contains("..")
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_'))
    {
        return None;
    }
    Some(trimmed.to_string())
}

/// Closed set of Share and export actions reported on `share_used`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShareAction {
    ProtocolArchive,
    TableExport,
    PdfReport,
}

impl ShareAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ProtocolArchive => "protocol_archive",
            Self::TableExport => "table_export",
            Self::PdfReport => "pdf_report",
        }
    }
}

/// Closed set of output formats reported on `share_used`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShareFormat {
    Zip,
    Xlsx,
    Csv,
    Parquet,
    Pdf,
}

impl ShareFormat {
    pub const fn from_data_format(format: crate::export::DataFormat) -> Self {
        match format {
            crate::export::DataFormat::Csv => Self::Csv,
            crate::export::DataFormat::Parquet => Self::Parquet,
            crate::export::DataFormat::Xlsx => Self::Xlsx,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::Xlsx => "xlsx",
            Self::Csv => "csv",
            Self::Parquet => "parquet",
            Self::Pdf => "pdf",
        }
    }
}

/// Every usage event Brightfield can record once the explorer opts in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsageEvent {
    AppLaunched,
    FileOpened {
        format: FileFormat,
        how: OpenHow,
        size_band: SizeBand,
    },
    StartTaken {
        start_id: &'static str,
    },
    StageOpened {
        stage: StageName,
    },
    ChartMade {
        mark_type: &'static str,
    },
    ProtocolRun {
        outcome: ProtocolRunOutcome,
        failing_operator: Option<&'static str>,
        failure_kind: Option<ProtocolRunFailureKind>,
        reads_remote: bool,
        reads_open_lake: bool,
        rerun: bool,
    },
    FileOpenFailed {
        format: FileFormat,
        failure_kind: FileOpenFailureKind,
    },
    LastSessionCrashed {
        previous_version: String,
    },
    CommandRefused {
        command_id: &'static str,
        stage: Option<StageName>,
        context: &'static str,
    },
    OperationFormAbandoned {
        operation_id: &'static str,
    },
    LakeDatasetOpened {
        dataset: String,
    },
    ChartExported,
    ShareUsed {
        action: ShareAction,
        format: ShareFormat,
    },
}

impl UsageEvent {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::AppLaunched => "app_launched",
            Self::FileOpened { .. } => "file_opened",
            Self::StartTaken { .. } => "start_taken",
            Self::StageOpened { .. } => "stage_opened",
            Self::ChartMade { .. } => "chart_made",
            Self::ProtocolRun { .. } => "protocol_run",
            Self::FileOpenFailed { .. } => "file_open_failed",
            Self::LastSessionCrashed { .. } => "last_session_crashed",
            Self::CommandRefused { .. } => "command_refused",
            Self::OperationFormAbandoned { .. } => "operation_form_abandoned",
            Self::LakeDatasetOpened { .. } => "lake_dataset_opened",
            Self::ChartExported => "chart_exported",
            Self::ShareUsed { .. } => "share_used",
        }
    }

    pub fn properties(&self) -> Map<String, Value> {
        let mut props = Map::new();
        match self {
            Self::AppLaunched | Self::ChartExported => {}
            Self::FileOpened {
                format,
                how,
                size_band,
            } => {
                props.insert("format".into(), Value::String(format.as_str().into()));
                props.insert("how".into(), Value::String(how.as_str().into()));
                props.insert("size_band".into(), Value::String(size_band.as_str().into()));
            }
            Self::StartTaken { start_id } => {
                props.insert("start_id".into(), Value::String((*start_id).into()));
            }
            Self::StageOpened { stage } => {
                props.insert("stage".into(), Value::String(stage.as_str().into()));
            }
            Self::ChartMade { mark_type } => {
                props.insert("mark_type".into(), Value::String((*mark_type).into()));
            }
            Self::ProtocolRun {
                outcome,
                failing_operator,
                failure_kind,
                reads_remote,
                reads_open_lake,
                rerun,
            } => {
                props.insert("outcome".into(), Value::String(outcome.as_str().into()));
                if let Some(op) = failing_operator {
                    props.insert("failing_operator".into(), Value::String((*op).into()));
                }
                if let Some(kind) = failure_kind {
                    props.insert("failure_kind".into(), Value::String(kind.as_str().into()));
                }
                props.insert("reads_remote".into(), Value::Bool(*reads_remote));
                props.insert("reads_open_lake".into(), Value::Bool(*reads_open_lake));
                props.insert("rerun".into(), Value::Bool(*rerun));
            }
            Self::FileOpenFailed {
                format,
                failure_kind,
            } => {
                props.insert("format".into(), Value::String(format.as_str().into()));
                props.insert(
                    "failure_kind".into(),
                    Value::String(failure_kind.as_str().into()),
                );
            }
            Self::LastSessionCrashed { previous_version } => {
                props.insert(
                    "previous_version".into(),
                    Value::String(previous_version.clone()),
                );
            }
            Self::CommandRefused {
                command_id,
                stage,
                context,
            } => {
                props.insert("command_id".into(), Value::String((*command_id).into()));
                props.insert(
                    "stage".into(),
                    Value::String(stage.map_or("none", StageName::as_str).into()),
                );
                props.insert("context".into(), Value::String((*context).into()));
            }
            Self::OperationFormAbandoned { operation_id } => {
                props.insert("operation_id".into(), Value::String((*operation_id).into()));
            }
            Self::LakeDatasetOpened { dataset } => {
                props.insert("dataset".into(), Value::String(dataset.clone()));
            }
            Self::ShareUsed { action, format } => {
                props.insert("action".into(), Value::String(action.as_str().into()));
                props.insert("format".into(), Value::String(format.as_str().into()));
            }
        }
        props
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_bands_cover_all_thresholds() {
        const MIB: u64 = 1024 * 1024;
        const GIB: u64 = 1024 * MIB;
        assert_eq!(SizeBand::from_bytes(None).as_str(), "unknown");
        assert_eq!(SizeBand::from_bytes(Some(0)).as_str(), "<1mb");
        assert_eq!(SizeBand::from_bytes(Some(MIB - 1)).as_str(), "<1mb");
        assert_eq!(SizeBand::from_bytes(Some(MIB)).as_str(), "1mb-10mb");
        assert_eq!(SizeBand::from_bytes(Some(10 * MIB)).as_str(), "10mb-100mb");
        assert_eq!(SizeBand::from_bytes(Some(100 * MIB)).as_str(), "100mb-1gb");
        assert_eq!(SizeBand::from_bytes(Some(GIB)).as_str(), ">=1gb");
    }

    #[test]
    fn file_format_reads_extension_only() {
        assert_eq!(
            FileFormat::from_path(Path::new("/secret/path/data.CSV")),
            FileFormat::Csv
        );
        assert_eq!(
            FileFormat::from_path(Path::new("file.parquet")),
            FileFormat::Parquet
        );
        assert_eq!(
            FileFormat::from_path(Path::new("book.xlsx")),
            FileFormat::Xlsx
        );
        assert_eq!(
            FileFormat::from_path(Path::new("archive.zip")),
            FileFormat::Zip
        );
        assert_eq!(
            FileFormat::from_path(Path::new("no_extension")),
            FileFormat::Other
        );
    }

    #[test]
    fn open_lake_slug_extracts_only_meridian_open_lake_paths() {
        assert_eq!(
            open_lake_dataset_slug("https://openlake.meridian.online/library/edgar_lei.parquet")
                .as_deref(),
            Some("library/edgar_lei")
        );
        assert_eq!(
            open_lake_dataset_slug(
                "https://openlake.meridian.online/sec/company_tickers_exchange.parquet?v=1"
            )
            .as_deref(),
            Some("sec/company_tickers_exchange")
        );
        assert_eq!(
            open_lake_dataset_slug("https://example.com/private/secret.parquet"),
            None
        );
        assert_eq!(
            open_lake_dataset_slug("https://openlake.meridian.online/"),
            None
        );
    }

    #[test]
    fn all_event_variants_emit_only_allowlisted_property_keys() {
        let samples = [
            UsageEvent::AppLaunched,
            UsageEvent::FileOpened {
                format: FileFormat::Csv,
                how: OpenHow::Picker,
                size_band: SizeBand::Under1Mb,
            },
            UsageEvent::StartTaken {
                start_id: "palmer-penguins",
            },
            UsageEvent::StageOpened {
                stage: StageName::Shape,
            },
            UsageEvent::ChartMade { mark_type: "barY" },
            UsageEvent::ProtocolRun {
                outcome: ProtocolRunOutcome::Failed,
                failing_operator: Some(classify_operator_kind("sql")),
                failure_kind: Some(ProtocolRunFailureKind::StepFailed),
                reads_remote: true,
                reads_open_lake: true,
                rerun: true,
            },
            UsageEvent::FileOpenFailed {
                format: FileFormat::Parquet,
                failure_kind: FileOpenFailureKind::SandboxRefused,
            },
            UsageEvent::LastSessionCrashed {
                previous_version: "0.1.8".into(),
            },
            UsageEvent::CommandRefused {
                command_id: "export-chart-picture",
                stage: Some(StageName::Publish),
                context: "front-door",
            },
            UsageEvent::OperationFormAbandoned {
                operation_id: "filter-rows",
            },
            UsageEvent::LakeDatasetOpened {
                dataset: "library/edgar_lei".into(),
            },
            UsageEvent::ChartExported,
            UsageEvent::ShareUsed {
                action: ShareAction::ProtocolArchive,
                format: ShareFormat::Zip,
            },
        ];
        assert_eq!(samples.len(), ALL_EVENT_NAMES.len());
        for (sample, expected_name) in samples.iter().zip(ALL_EVENT_NAMES.iter()) {
            assert_eq!(sample.name(), *expected_name);
            for key in sample.properties().keys() {
                assert!(
                    EVENT_PROPERTY_KEYS.contains(&key.as_str()),
                    "unexpected property key {key:?} on {}",
                    sample.name()
                );
            }
        }
    }

    #[test]
    fn share_used_maps_closed_actions_and_formats() {
        assert_eq!(ShareAction::ProtocolArchive.as_str(), "protocol_archive");
        assert_eq!(ShareAction::TableExport.as_str(), "table_export");
        assert_eq!(ShareAction::PdfReport.as_str(), "pdf_report");

        assert_eq!(ShareFormat::Zip.as_str(), "zip");
        assert_eq!(ShareFormat::Xlsx.as_str(), "xlsx");
        assert_eq!(ShareFormat::Csv.as_str(), "csv");
        assert_eq!(ShareFormat::Parquet.as_str(), "parquet");
        assert_eq!(ShareFormat::Pdf.as_str(), "pdf");

        assert_eq!(
            ShareFormat::from_data_format(crate::export::DataFormat::Csv),
            ShareFormat::Csv
        );
        assert_eq!(
            ShareFormat::from_data_format(crate::export::DataFormat::Xlsx),
            ShareFormat::Xlsx
        );
        assert_eq!(
            ShareFormat::from_data_format(crate::export::DataFormat::Parquet),
            ShareFormat::Parquet
        );

        let ev = UsageEvent::ShareUsed {
            action: ShareAction::PdfReport,
            format: ShareFormat::Pdf,
        };
        assert_eq!(ev.name(), "share_used");
        let props = ev.properties();
        assert_eq!(props.len(), 2);
        assert_eq!(props["action"], Value::String("pdf_report".into()));
        assert_eq!(props["format"], Value::String("pdf".into()));
    }

    /// The sentences the window says of a folder or file Brightfield has no access to are classed
    /// as sandbox refusals, each built by the function the window calls.
    #[test]
    fn a_source_that_needs_access_is_classed_as_a_sandbox_refusal() {
        let folder = std::path::PathBuf::from("/Users/x/Downloads");
        let refusal = |during| crate::refusal::Refusal {
            path: folder.join("a.csv"),
            during,
        };
        for said in [
            crate::own_files::source_needs_access(std::slice::from_ref(&folder)),
            crate::refusal::why_refused(&folder),
            refusal(crate::refusal::RefusedDuring::Open).sentence(),
            refusal(crate::refusal::RefusedDuring::SourceRead).sentence(),
            refusal(crate::refusal::RefusedDuring::StepFile).sentence(),
        ] {
            assert_eq!(
                FileOpenFailureKind::classify_message(&said),
                FileOpenFailureKind::SandboxRefused,
                "{said}"
            );
        }
        assert_eq!(
            FileOpenFailureKind::classify_message("orders.csv has no rows to read"),
            FileOpenFailureKind::Other
        );
    }
}
