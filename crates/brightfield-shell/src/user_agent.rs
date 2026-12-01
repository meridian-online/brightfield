//! Brightfield's User-Agent string for its own HTTP fetches and DuckDB engine reads.
//!
//! Format: `brightfield/<version> (<os>-<arch>)` (for example `brightfield/0.1.9
//! (macos-aarch64)`), carrying no identifier of any kind, sent regardless of
//! whether the explorer has opted into usage telemetry.

/// The User-Agent string Brightfield sends on its own HTTP requests and sets
/// as DuckDB's `custom_user_agent`.
pub fn brightfield_user_agent() -> String {
    format!(
        "brightfield/{} ({}-{})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

/// Register Brightfield's User-Agent as the default for DuckDB connections
/// opened by `brightfield-engine`. Safe to call more than once.
pub fn install_for_engine() {
    brightfield_engine::set_default_user_agent(brightfield_user_agent());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_agent_names_brightfield_version_os_and_arch_with_no_id() {
        let ua = brightfield_user_agent();
        let expected = format!(
            "brightfield/{} ({}-{})",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
        );
        assert_eq!(ua, expected);
        assert!(ua.starts_with("brightfield/"));
    }

    #[test]
    fn install_for_engine_sets_duckdb_custom_user_agent() {
        install_for_engine();
        let conn = brightfield_engine::open_in_memory_default_user_agent(duckdb::Config::default())
            .unwrap();
        let setting: String = conn
            .query_row("SELECT current_setting('custom_user_agent')", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(setting, brightfield_user_agent());
    }
}
