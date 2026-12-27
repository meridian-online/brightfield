//! Compact reference-dataset discovery index, embedded offline seed, Bloom
//! filters, and conditional `ETag` online refresh cache.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::normalise::NormalisationRule;

/// Default remote URL for Brightfield's compact reference-dataset discovery index.
pub const DEFAULT_INDEX_URL: &str =
    "https://openlake.meridian.online/catalog/reference-index.json.gz";

/// Environment variable overriding [`DEFAULT_INDEX_URL`]. Setting `"off"`
/// (case-insensitive) disables remote index fetches for tests and air-gapped runs.
pub const REFERENCE_INDEX_URL_ENV: &str = "BRIGHTFIELD_REFERENCE_INDEX_URL";

/// Environment variable disabling all automatic online index refreshes when set
/// to a non-empty value other than `"0"` or `"false"`.
pub const OFFLINE_ENV: &str = "BRIGHTFIELD_OFFLINE";

/// Expected schema version of [`ReferenceIndex`].
pub const INDEX_SCHEMA_VERSION: u32 = 1;

/// Maximum compressed download size accepted from the remote index URL (10 MiB).
const MAX_REMOTE_INDEX_BYTES: usize = 10 * 1024 * 1024;

/// Maximum decompressed JSON size accepted from an index payload (32 MiB).
const MAX_DECOMPRESSED_INDEX_BYTES: usize = 32 * 1024 * 1024;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const READ_TIMEOUT: Duration = Duration::from_secs(30);

const BUNDLED_INDEX_GZ: &[u8] = include_bytes!("../../assets/reference-index.json.gz");

/// Where the active [`ReferenceIndex`] was loaded from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexSource {
    /// Embedded offline seed compiled into Brightfield.
    Bundled,
    /// Cached copy refreshed from Meridian's open lake on disk.
    Cached,
}

impl IndexSource {
    /// Human-readable label shown in Preferences.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Bundled => "bundled offline copy",
            Self::Cached => "cached from open lake",
        }
    }
}

/// Complete compact discovery index of live hosted reference datasets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReferenceIndex {
    pub version: u32,
    pub generated_at: String,
    pub catalog_url: String,
    #[serde(default)]
    pub filters: BTreeMap<String, KeyFilter>,
    #[serde(default)]
    pub datasets: Vec<ReferenceDataset>,
}

/// One joinable reference dataset in [`ReferenceIndex`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReferenceDataset {
    /// Canonical `<namespace>/<name>` dataset identifier (for example `ons/postcodes_gb`).
    pub id: String,
    /// DuckLake `<schema>.<table>` name (for example `ons.postcodes_gb`).
    pub table_name: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub homepage: String,
    /// Direct HTTPS URL of the readable Parquet copy.
    pub url: String,
    /// 64-character lowercase hex SHA-256 of the readable Parquet copy.
    pub sha256: String,
    pub download_bytes: u64,
    #[serde(default)]
    pub row_count: u64,
    pub licence_spdx: String,
    #[serde(default)]
    pub licence_title: String,
    #[serde(default)]
    pub attribution: String,
    /// One or more joinable key columns on this dataset (for example `iso_a3`
    /// and `iso_a2` on Natural Earth country tables).
    #[serde(default)]
    pub keys: Vec<ReferenceKey>,
    #[serde(default)]
    pub enrichment_columns: Vec<EnrichmentColumn>,
    #[serde(default)]
    pub has_geometry: bool,
    /// True for datasets bundled inside Brightfield (`naturalearth/countries_110m`,
    /// `naturalearth/country_names`).
    #[serde(default)]
    pub bundled: bool,
}

/// One joinable key column on a [`ReferenceDataset`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReferenceKey {
    pub column: String,
    #[serde(default)]
    pub data_type: String,
    #[serde(default)]
    pub finetype_labels: Vec<String>,
    #[serde(default)]
    pub pattern: Option<String>,
    pub normalisation: NormalisationRule,
    #[serde(default)]
    pub name_hints: Vec<String>,
    pub filter_id: String,
}

/// One non-key enrichment column gained by joining a [`ReferenceDataset`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrichmentColumn {
    pub name: String,
    #[serde(default)]
    pub data_type: String,
}

/// Prefix extraction rule used by [`KeyFilter::PrefixBloom`] for multi-million-row
/// datasets so the discovery index remains compact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrefixRule {
    /// Great Britain postcode sector: canonical `SW1A 1AA` -> `SW1A 1` (drops last 2 letters).
    GbSector,
    /// GLEIF LEI: 20-char ISO 17442 code validated by mod-97 checksum, then 4-char LOU prefix.
    LeiLouMod97,
    /// FDA NDC: labeler prefix before the first hyphen (or first 5 digits).
    NdcLabeler,
}

impl PrefixRule {
    /// Short label describing what this prefix filter checks, shown in tooltips.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::GbSector => "postcode sector filter",
            Self::LeiLouMod97 => "LEI checksum and issuer prefix filter",
            Self::NdcLabeler => "NDC labeler prefix filter",
        }
    }

    /// Extract the prefix tested against the Bloom filter from a canonicalised
    /// key value, returning `None` if the value fails structural checks (such as
    /// ISO 17442 mod-97 for LEIs).
    #[must_use]
    pub fn extract(self, canonical: &str) -> Option<String> {
        match self {
            Self::GbSector => {
                if !canonical.is_ascii() {
                    return None;
                }
                let bytes = canonical.as_bytes();
                if bytes.len() >= 6 && bytes[bytes.len() - 4] == b' ' {
                    Some(canonical[..canonical.len() - 2].to_string())
                } else {
                    None
                }
            }
            Self::LeiLouMod97 => {
                if canonical.len() == 20
                    && canonical.bytes().all(|b| b.is_ascii_alphanumeric())
                    && lei_mod97_valid(canonical)
                {
                    Some(canonical[..4].to_string())
                } else {
                    None
                }
            }
            Self::NdcLabeler => {
                if !canonical.is_ascii() {
                    return None;
                }
                if let Some((left, _)) = canonical.split_once('-') {
                    (!left.is_empty()).then(|| left.to_string())
                } else if canonical.len() >= 5 {
                    Some(canonical[..5].to_string())
                } else {
                    None
                }
            }
        }
    }
}

/// ISO 17442 mod-97 check for 20-character Legal Entity Identifiers.
fn lei_mod97_valid(lei: &str) -> bool {
    let mut rem: u32 = 0;
    for b in lei.bytes() {
        if b.is_ascii_digit() {
            rem = (rem * 10 + u32::from(b - b'0')) % 97;
        } else if b.is_ascii_uppercase() {
            let v = u32::from(b - b'A') + 10;
            rem = (rem * 100 + v) % 97;
        } else {
            return false;
        }
    }
    rem == 1
}

/// Compact local membership filter carried inside [`ReferenceIndex`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum KeyFilter {
    /// Full-key Bloom filter over every canonicalised key in the dataset.
    ExactBloom {
        num_bits: usize,
        num_hashes: u32,
        bits_b64: String,
    },
    /// Prefix Bloom filter for multi-million-row datasets.
    PrefixBloom {
        prefix_rule: PrefixRule,
        num_bits: usize,
        num_hashes: u32,
        bits_b64: String,
    },
}

/// Decoded in-memory Bloom filter ready for fast membership checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BloomFilter {
    num_bits: usize,
    num_hashes: u32,
    bytes: Vec<u8>,
}

impl BloomFilter {
    /// Decode a base64-encoded Bloom filter, checking bit count consistency.
    ///
    /// # Errors
    ///
    /// Returns a message if base64 decoding fails or `num_bits` exceeds the
    /// decoded buffer length.
    pub fn decode(num_bits: usize, num_hashes: u32, bits_b64: &str) -> Result<Self, String> {
        if num_bits == 0 || num_hashes == 0 {
            return Err("bloom filter must have non-zero bits and hashes".to_string());
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(bits_b64.as_bytes())
            .map_err(|e| format!("invalid bloom filter base64: {e}"))?;
        if bytes.len().saturating_mul(8) < num_bits {
            return Err(format!(
                "bloom filter buffer too small: {} bytes for {num_bits} bits",
                bytes.len()
            ));
        }
        Ok(Self {
            num_bits,
            num_hashes,
            bytes,
        })
    }

    /// Build a Bloom filter from `keys` using the same deterministic SHA-256
    /// double-hashing as `scripts/build-reference-index.py`.
    #[must_use]
    pub fn from_keys<'a>(
        keys: impl IntoIterator<Item = &'a str>,
        bits_per_key: usize,
        num_hashes: u32,
    ) -> Self {
        let collected: Vec<&str> = keys.into_iter().collect();
        let n = collected.len().max(1);
        let num_bits = (n * bits_per_key.max(1))
            .div_ceil(8)
            .saturating_mul(8)
            .max(256);
        let mut bytes = vec![0u8; num_bits / 8];
        let mut filter = Self {
            num_bits,
            num_hashes: num_hashes.max(1),
            bytes: Vec::new(),
        };
        for key in collected {
            let (h1, h2) = sha256_pair(key.as_bytes());
            for i in 0..filter.num_hashes {
                let bit = (u128::from(h1) + u128::from(i) * u128::from(h2)) % (num_bits as u128);
                let idx = usize::try_from(bit >> 3).unwrap_or(0);
                bytes[idx] |= 1u8 << (bit & 7);
            }
        }
        filter.bytes = bytes;
        filter
    }

    /// Encode this Bloom filter back into base64 for serialisation in tests.
    #[must_use]
    pub fn to_exact_key_filter(&self) -> KeyFilter {
        KeyFilter::ExactBloom {
            num_bits: self.num_bits,
            num_hashes: self.num_hashes,
            bits_b64: base64::engine::general_purpose::STANDARD.encode(&self.bytes),
        }
    }

    /// Encode this Bloom filter as a [`KeyFilter::PrefixBloom`] with `prefix_rule`.
    #[must_use]
    pub fn to_prefix_key_filter(&self, prefix_rule: PrefixRule) -> KeyFilter {
        KeyFilter::PrefixBloom {
            prefix_rule,
            num_bits: self.num_bits,
            num_hashes: self.num_hashes,
            bits_b64: base64::engine::general_purpose::STANDARD.encode(&self.bytes),
        }
    }

    /// Test whether `key` may belong to this Bloom filter.
    #[must_use]
    pub fn contains(&self, key: &str) -> bool {
        let (h1, h2) = sha256_pair(key.as_bytes());
        let modulus = self.num_bits as u128;
        for i in 0..self.num_hashes {
            let bit = (u128::from(h1) + u128::from(i) * u128::from(h2)) % modulus;
            let idx = usize::try_from(bit >> 3).unwrap_or(0);
            if self.bytes[idx] & (1u8 << (bit & 7)) == 0 {
                return false;
            }
        }
        true
    }
}

fn sha256_pair(bytes: &[u8]) -> (u64, u64) {
    let digest = Sha256::digest(bytes);
    let h1 = u64::from_le_bytes(digest[0..8].try_into().expect("8 bytes"));
    let h2 = u64::from_le_bytes(digest[8..16].try_into().expect("8 bytes")) | 1;
    (h1, h2)
}

impl KeyFilter {
    /// Decode the underlying [`BloomFilter`] and optional [`PrefixRule`].
    ///
    /// # Errors
    ///
    /// Returns a message if the filter bytes are malformed.
    pub fn decode(&self) -> Result<(BloomFilter, Option<PrefixRule>), String> {
        match self {
            Self::ExactBloom {
                num_bits,
                num_hashes,
                bits_b64,
            } => Ok((BloomFilter::decode(*num_bits, *num_hashes, bits_b64)?, None)),
            Self::PrefixBloom {
                prefix_rule,
                num_bits,
                num_hashes,
                bits_b64,
            } => Ok((
                BloomFilter::decode(*num_bits, *num_hashes, bits_b64)?,
                Some(*prefix_rule),
            )),
        }
    }
}

impl ReferenceIndex {
    /// Parse a [`ReferenceIndex`] from gzipped JSON bytes and validate its
    /// schema version and filter references.
    ///
    /// # Errors
    ///
    /// Returns a message when decompression, JSON parsing, version checking, or
    /// filter validation fails.
    pub fn from_gzip_bytes(bytes: &[u8]) -> Result<Self, String> {
        let decoder = GzDecoder::new(bytes);
        let mut raw = Vec::new();
        decoder
            .take((MAX_DECOMPRESSED_INDEX_BYTES + 1) as u64)
            .read_to_end(&mut raw)
            .map_err(|e| format!("could not decompress reference index: {e}"))?;
        if raw.len() > MAX_DECOMPRESSED_INDEX_BYTES {
            return Err("reference index exceeds maximum decompressed size".to_string());
        }
        Self::from_json_bytes(&raw)
    }

    /// Parse a [`ReferenceIndex`] from plain JSON bytes and validate its schema
    /// version and filters.
    ///
    /// # Errors
    ///
    /// Returns a message when JSON parsing, version checking, or filter
    /// validation fails.
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, String> {
        let index: Self = serde_json::from_slice(bytes)
            .map_err(|e| format!("could not parse reference index JSON: {e}"))?;
        index.validate()?;
        Ok(index)
    }

    /// Validate schema version, dataset SHA-256s, URLs, and filter references.
    ///
    /// # Errors
    ///
    /// Returns a message on an unsupported schema version, invalid filter,
    /// malformed SHA-256 digest, or disallowed remote dataset URL.
    pub fn validate(&self) -> Result<(), String> {
        if self.version != INDEX_SCHEMA_VERSION {
            return Err(format!(
                "unsupported reference index schema version {} (expected {INDEX_SCHEMA_VERSION})",
                self.version
            ));
        }
        for (id, filter) in &self.filters {
            filter.decode().map_err(|e| format!("filter {id}: {e}"))?;
        }
        for ds in &self.datasets {
            let valid_sha =
                ds.sha256.len() == 64 && ds.sha256.bytes().all(|b| b.is_ascii_hexdigit());
            if !valid_sha {
                return Err(format!(
                    "dataset {} has invalid sha256 digest (expected 64 ASCII hex characters)",
                    ds.id
                ));
            }
            if !ds.bundled {
                let valid_url = ds.url.starts_with("https://")
                    || ds.url.starts_with("http://127.0.0.1:")
                    || ds.url.starts_with("http://127.0.0.1/")
                    || ds.url.starts_with("http://localhost:")
                    || ds.url.starts_with("http://localhost/");
                if !valid_url {
                    return Err(format!("dataset {} has disallowed url {:?}", ds.id, ds.url));
                }
            }
            for key in &ds.keys {
                if !self.filters.contains_key(&key.filter_id) {
                    return Err(format!(
                        "dataset {} key {} references unknown filter {}",
                        ds.id, key.column, key.filter_id
                    ));
                }
            }
        }
        Ok(())
    }

    /// Look up a dataset by its canonical `<namespace>/<name>` ID.
    #[must_use]
    pub fn dataset(&self, id: &str) -> Option<&ReferenceDataset> {
        self.datasets.iter().find(|d| d.id == id)
    }
}

/// Load the embedded offline seed index compiled into Brightfield.
///
/// # Panics
///
/// Panics only if the committed `assets/reference-index.json.gz` asset is
/// corrupt (guarded by unit tests).
#[must_use]
pub fn load_bundled_index() -> ReferenceIndex {
    ReferenceIndex::from_gzip_bytes(BUNDLED_INDEX_GZ)
        .expect("bundled assets/reference-index.json.gz must be valid")
}

/// Outcome of one background online refresh attempt.
#[derive(Debug, Clone)]
pub enum IndexRefreshOutcome {
    /// A newer index was downloaded, validated, cached, and loaded.
    Updated(Arc<ReferenceIndex>),
    /// Remote returned `304 Not Modified`; current cached index is already up to date.
    Unchanged,
    /// Remote fetch was skipped (offline / disabled) or failed quietly.
    Unavailable(String),
}

/// Resolve the configured remote index URL, or `None` when remote index fetches
/// are disabled by environment variable (`BRIGHTFIELD_OFFLINE` or
/// `BRIGHTFIELD_REFERENCE_INDEX_URL=off`).
#[must_use]
pub fn resolved_remote_url() -> Option<String> {
    if let Some(offline) = std::env::var_os(OFFLINE_ENV) {
        let s = offline.to_string_lossy();
        let t = s.trim();
        if !t.is_empty() && t != "0" && !t.eq_ignore_ascii_case("false") {
            return None;
        }
    }
    if let Some(override_url) = std::env::var_os(REFERENCE_INDEX_URL_ENV) {
        let s = override_url.to_string_lossy();
        let t = s.trim();
        if t.is_empty() || t.eq_ignore_ascii_case("off") {
            return None;
        }
        return Some(t.to_string());
    }
    Some(DEFAULT_INDEX_URL.to_string())
}

/// Local cache and conditional-GET manager for [`ReferenceIndex`].
#[derive(Debug, Clone)]
pub struct IndexStore {
    dir: PathBuf,
    remote_url: Option<String>,
}

impl IndexStore {
    /// Store rooted at `<config_dir>/reference-index` using [`resolved_remote_url`].
    #[must_use]
    pub fn from_env() -> Option<Self> {
        let config_dir = brightfield_workbench::persist::config_dir(
            std::env::var(crate::startup::CONFIG_DIR_VAR)
                .ok()
                .as_deref(),
            std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
            std::env::var("HOME").ok().as_deref(),
        )?;
        Some(Self {
            dir: config_dir.join("reference-index"),
            remote_url: resolved_remote_url(),
        })
    }

    /// Store rooted at an explicit directory and remote URL (for tests).
    #[must_use]
    pub fn at(dir: PathBuf, remote_url: Option<String>) -> Self {
        Self { dir, remote_url }
    }

    /// Path to the cached gzipped index file.
    #[must_use]
    pub fn cache_path(&self) -> PathBuf {
        self.dir.join("index.json.gz")
    }

    /// Path to the cached HTTP `ETag` file.
    #[must_use]
    pub fn etag_path(&self) -> PathBuf {
        self.dir.join("etag.txt")
    }

    /// Load the cached index from disk when valid, otherwise fall back to the
    /// bundled offline seed.
    #[must_use]
    pub fn load_initial(&self) -> (Arc<ReferenceIndex>, IndexSource) {
        if let Ok(bytes) = std::fs::read(self.cache_path()) {
            if let Ok(index) = ReferenceIndex::from_gzip_bytes(&bytes) {
                return (Arc::new(index), IndexSource::Cached);
            }
        }
        (Arc::new(load_bundled_index()), IndexSource::Bundled)
    }

    /// Perform one synchronous conditional `GET` against the configured remote
    /// URL, writing the validated payload atomically into [`Self::cache_path`].
    #[must_use]
    pub fn refresh_blocking(&self) -> IndexRefreshOutcome {
        let Some(url) = self.remote_url.as_deref() else {
            return IndexRefreshOutcome::Unavailable("remote index refresh disabled".to_string());
        };
        // Send `If-None-Match` when a valid cached index is on disk so an
        // orphaned `etag.txt` cannot elicit a 304 and leave Brightfield on the
        // bundled offline seed (`preferences_online_switch_refreshes_with_etag_persists_and_honours_offline_only`).
        let has_valid_cache = std::fs::read(self.cache_path())
            .ok()
            .and_then(|bytes| ReferenceIndex::from_gzip_bytes(&bytes).ok())
            .is_some();
        let etag = if has_valid_cache {
            std::fs::read_to_string(self.etag_path())
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        } else {
            None
        };

        let agent = ureq::AgentBuilder::new()
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout_read(READ_TIMEOUT)
            .user_agent(&crate::user_agent::brightfield_user_agent())
            .build();
        let mut req = agent.get(url);
        if let Some(tag) = etag.as_deref() {
            req = req.set("If-None-Match", tag);
        }
        let resp = match req.call() {
            Ok(resp) => resp,
            Err(ureq::Error::Status(304, _)) => return IndexRefreshOutcome::Unchanged,
            Err(ureq::Error::Status(code, _)) => {
                return IndexRefreshOutcome::Unavailable(format!("HTTP {code}"))
            }
            Err(ureq::Error::Transport(e)) => {
                return IndexRefreshOutcome::Unavailable(e.to_string())
            }
        };
        if resp.status() == 304 {
            return IndexRefreshOutcome::Unchanged;
        }
        let new_etag = resp.header("ETag").map(str::to_string);
        let mut buf = Vec::new();
        if let Err(e) = resp
            .into_reader()
            .take((MAX_REMOTE_INDEX_BYTES + 1) as u64)
            .read_to_end(&mut buf)
        {
            return IndexRefreshOutcome::Unavailable(format!("read failed: {e}"));
        }
        if buf.len() > MAX_REMOTE_INDEX_BYTES {
            return IndexRefreshOutcome::Unavailable(
                "remote index exceeded size limit".to_string(),
            );
        }
        // Accept either gzipped JSON or plain JSON (gzipping before caching).
        let (index, gz_bytes) = if buf.starts_with(&[0x1f, 0x8b]) {
            match ReferenceIndex::from_gzip_bytes(&buf) {
                Ok(idx) => (idx, buf),
                Err(why) => return IndexRefreshOutcome::Unavailable(why),
            }
        } else {
            match ReferenceIndex::from_json_bytes(&buf) {
                Ok(idx) => {
                    let mut encoder =
                        flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
                    if std::io::Write::write_all(&mut encoder, &buf).is_err() {
                        return IndexRefreshOutcome::Unavailable(
                            "failed to compress downloaded index".to_string(),
                        );
                    }
                    let Ok(compressed) = encoder.finish() else {
                        return IndexRefreshOutcome::Unavailable(
                            "failed to finish compressing downloaded index".to_string(),
                        );
                    };
                    (idx, compressed)
                }
                Err(why) => return IndexRefreshOutcome::Unavailable(why),
            }
        };
        if let Err(why) = self.write_cache_atomic(&gz_bytes, new_etag.as_deref()) {
            eprintln!("warning: could not cache reference index: {why}");
        }
        IndexRefreshOutcome::Updated(Arc::new(index))
    }

    fn write_cache_atomic(&self, gz_bytes: &[u8], etag: Option<&str>) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?;
        let tmp = self.dir.join(format!(".index-{}.tmp", std::process::id()));
        std::fs::write(&tmp, gz_bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, self.cache_path())
            .map_err(|e| format!("{}: {e}", self.cache_path().display()))?;
        if let Some(tag) = etag {
            let etag_tmp = self.dir.join(format!(".etag-{}.tmp", std::process::id()));
            let _ = std::fs::write(&etag_tmp, tag);
            let _ = std::fs::rename(&etag_tmp, self.etag_path());
        }
        Ok(())
    }
}

/// Non-blocking handle for an in-flight background [`IndexStore::refresh_blocking`].
pub struct PendingIndexRefresh {
    cancelled: Arc<AtomicBool>,
    rx: Receiver<IndexRefreshOutcome>,
}

impl PendingIndexRefresh {
    /// Start a background refresh thread, invoking `wake` when it finishes.
    #[must_use]
    pub fn start(store: IndexStore, wake: impl Fn() + Send + 'static) -> Self {
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancelled);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            if flag.load(Ordering::SeqCst) {
                return;
            }
            let outcome = store.refresh_blocking();
            if !flag.load(Ordering::SeqCst) {
                let _ = tx.send(outcome);
                wake();
            }
        });
        Self { cancelled, rx }
    }

    /// Ignore any late reply from this refresh (for example when the user
    /// toggles Preferences to Offline only).
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    /// Poll for a completed outcome without blocking.
    pub fn try_take(&self) -> Option<IndexRefreshOutcome> {
        if self.cancelled.load(Ordering::SeqCst) {
            return None;
        }
        self.rx.try_recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_index_loads_and_contains_live_datasets() {
        let index = load_bundled_index();
        assert_eq!(index.version, INDEX_SCHEMA_VERSION);
        assert!(
            index.datasets.len() >= 25,
            "expected live datasets in bundled seed, got {}",
            index.datasets.len()
        );
        // Postcode and country datasets must be present and match known real keys.
        let gb = index.dataset("ons/postcodes_gb").expect("ons/postcodes_gb");
        let gb_filter = index.filters.get(&gb.keys[0].filter_id).expect("gb filter");
        let (gb_bloom, gb_rule) = gb_filter.decode().expect("decode gb");
        assert_eq!(gb_rule, Some(PrefixRule::GbSector));
        let sw1a_sector = PrefixRule::GbSector.extract("SW1A 1AA").expect("sector");
        assert!(
            gb_bloom.contains(&sw1a_sector),
            "SW1A 1 should be in GB sectors"
        );
        let bt_sector = PrefixRule::GbSector.extract("BT1 1AA").expect("bt sector");
        assert!(
            !gb_bloom.contains(&bt_sector),
            "BT1 1 (NI) must not be in GB sectors"
        );

        let zcta = index.dataset("census/zcta_2020").expect("census/zcta_2020");
        let zcta_filter = index
            .filters
            .get(&zcta.keys[0].filter_id)
            .expect("zcta filter");
        let (zcta_bloom, zcta_rule) = zcta_filter.decode().expect("decode zcta");
        assert_eq!(zcta_rule, None);
        assert!(
            zcta_bloom.contains("02139"),
            "02139 must be in US ZCTA bloom"
        );
        assert!(
            zcta_bloom.contains("10001"),
            "10001 must be in US ZCTA bloom"
        );

        let poa = index.dataset("abs/poa_2021").expect("abs/poa_2021");
        let poa_filter = index
            .filters
            .get(&poa.keys[0].filter_id)
            .expect("poa filter");
        let (poa_bloom, _) = poa_filter.decode().expect("decode poa");
        assert!(poa_bloom.contains("2000"), "2000 must be in AU POA bloom");
        assert!(poa_bloom.contains("0800"), "0800 must be in AU POA bloom");

        // Natural Earth bundled countries exposes both iso_a3 and iso_a2.
        let ne = index
            .dataset("naturalearth/countries_110m")
            .expect("naturalearth/countries_110m");
        assert!(ne.bundled);
        assert!(ne.keys.iter().any(|k| k.column == "iso_a3"));
        assert!(ne.keys.iter().any(|k| k.column == "iso_a2"));
    }

    #[test]
    fn lei_mod97_accepts_valid_and_rejects_corrupt_check_digits() {
        // Real GLEIF LEI for Apple Inc. (HWUPKR0MPOU8FGXBT394).
        assert_eq!(
            PrefixRule::LeiLouMod97.extract("HWUPKR0MPOU8FGXBT394"),
            Some("HWUP".to_string())
        );
        assert_eq!(
            PrefixRule::LeiLouMod97.extract("HWUPKR0MPOU8FGXBT395"),
            None
        );
    }

    #[test]
    fn bloom_filter_round_trips_deterministically() {
        let bloom = BloomFilter::from_keys(["02139", "10001", "94107"], 10, 7);
        assert!(bloom.contains("02139"));
        assert!(bloom.contains("10001"));
        assert!(bloom.contains("94107"));
        let kf = bloom.to_exact_key_filter();
        let (decoded, prefix) = kf.decode().expect("decode");
        assert!(prefix.is_none());
        assert!(decoded.contains("02139"));
        assert!(decoded.contains("94107"));
    }

    #[test]
    fn validate_rejects_malformed_sha256_and_disallowed_urls() {
        let mut idx = load_bundled_index();
        assert!(idx.validate().is_ok());

        // Non-ASCII digest that would panic if sliced at byte 8.
        idx.datasets[0].sha256 = "éééééééééé".to_string();
        assert!(idx.validate().is_err());

        // Short / non-hex digest.
        idx.datasets[0].sha256 = "not-a-hex-digest".to_string();
        assert!(idx.validate().is_err());

        // Disallowed remote URL scheme on non-bundled dataset.
        let mut idx2 = load_bundled_index();
        let remote = idx2
            .datasets
            .iter_mut()
            .find(|d| !d.bundled)
            .expect("bundled seed has hosted datasets");
        remote.url = "file:///etc/passwd".to_string();
        assert!(idx2.validate().is_err());
    }

    #[test]
    fn prefix_extract_handles_non_ascii_without_panicking() {
        assert_eq!(PrefixRule::GbSector.extract("SW1A \u{2014}"), None);
        assert_eq!(PrefixRule::GbSector.extract("AB1 \u{20ac}"), None);
        assert_eq!(
            PrefixRule::GbSector.extract("SW1A 1AA"),
            Some("SW1A 1".to_string())
        );
        assert_eq!(PrefixRule::NdcLabeler.extract("N/A \u{2014}"), None);
        assert_eq!(PrefixRule::NdcLabeler.extract("abc\u{20ac}d"), None);
        assert_eq!(
            PrefixRule::NdcLabeler.extract("0002-1433"),
            Some("0002".to_string())
        );
    }
}
