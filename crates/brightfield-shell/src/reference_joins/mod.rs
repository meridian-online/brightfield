//! Local-first reference-data join suggestions against Meridian's open lake.
//!
//! Brightfield ships an embedded offline seed of the compact discovery index
//! (`assets/reference-index.json.gz`), refreshes it automatically when online
//! using conditional `ETag` requests (controlled by the `reference_index_online`
//! preference in Preferences), runs column-to-dataset matching locally on the
//! explorer's machine without sending explorer values over the network, and
//! writes ordinary reproducible `arcform.yaml` steps when the explorer accepts
//! a join.

pub mod accept;
pub mod index;
pub mod match_engine;
pub mod normalise;
pub mod prefs;
pub mod ui;
pub mod worker;

pub use ui::{ReferenceJoinAction, ReferenceSuggestionItem, TableReferenceSuggestions};

pub use accept::{
    accept_reference_join, already_joined, build_reference_join_sql, collect_joined_keys,
    needs_download_confirmation, parse_reference_join_header, undo_reference_join,
    AcquisitionResult, ReferenceJoinHeader, ReferenceJoinRequest, ReferenceJoinWritten,
    BRIGHTFIELD_REF_JOIN_HEADER, LARGE_REFERENCE_THRESHOLD_BYTES,
};

pub use index::{
    load_bundled_index, BloomFilter, EnrichmentColumn, IndexRefreshOutcome, IndexSource,
    IndexStore, KeyFilter, PrefixRule, ReferenceDataset, ReferenceIndex, ReferenceKey,
    DEFAULT_INDEX_URL, INDEX_SCHEMA_VERSION, OFFLINE_ENV, REFERENCE_INDEX_URL_ENV,
};
pub use match_engine::{
    fetch_cache_holds_sha256, match_column_values, match_table_in_db, match_table_in_db_stoppable,
    MatchCancelToken, MatchGrade, MatchVerification, ReferenceColumnInput, ReferenceSuggestion,
};
pub use normalise::{NormalisationRule, NormalisedValue};
pub use prefs::{
    load as load_online_pref, load_from as load_online_pref_from, save as save_online_pref,
    save_to as save_online_pref_to, REFERENCE_INDEX_ONLINE_FIELD,
};
pub use worker::{
    ReferenceMatchCacheKey, ReferenceMatchDrainHandle, ReferenceMatchRequest, ReferenceMatchResult,
    ReferenceMatchWorker,
};
