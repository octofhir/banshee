//! Resolves a schema provider for the current invocation.
//!
//! A live refresh is possible only with the `db` feature and without
//! `--offline`. Otherwise use a matching local snapshot regardless of age,
//! or proceed without schema information.

use std::path::{Path, PathBuf};

use banshee_config::BansheeConfig;
use banshee_schema::{CachedSchemaProvider, SchemaSnapshot, cache, fingerprint};

/// How long a cached snapshot is considered fresh.
const DEFAULT_TTL_SECS: u64 = 3600;

/// Directory used as the `.banshee/` cache root (the current working directory).
pub fn base_dir() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// The connection fingerprint for the configured database, if any.
pub fn config_fingerprint(config: &BansheeConfig) -> Option<String> {
    config
        .database
        .resolve_url()
        .map(|url| fingerprint(&url, &config.database.schema))
}

/// Forces a fresh introspection and writes the cache, ignoring any existing
/// snapshot. Returns `None` when no database is configured. Without the `db`
/// feature this errors, since live introspection is unavailable.
pub fn force_refresh(config: &BansheeConfig) -> anyhow::Result<Option<SchemaSnapshot>> {
    let db = &config.database;
    let Some(url) = db.resolve_url() else {
        return Ok(None);
    };
    let snapshot = fetch_snapshot(&url, db)?;
    cache::save(&base_dir(), &snapshot)?;
    Ok(Some(snapshot))
}

#[cfg(feature = "db")]
fn fetch_snapshot(
    url: &str,
    db: &banshee_config::DatabaseSettings,
) -> anyhow::Result<SchemaSnapshot> {
    use std::time::Duration;

    let runtime = tokio::runtime::Runtime::new()?;
    Ok(runtime.block_on(banshee_schema::introspect(
        url,
        &db.schema,
        db.pool_size,
        Duration::from_secs(db.connect_timeout_secs),
    ))?)
}

#[cfg(not(feature = "db"))]
fn fetch_snapshot(
    _url: &str,
    _db: &banshee_config::DatabaseSettings,
) -> anyhow::Result<SchemaSnapshot> {
    anyhow::bail!("schema refresh requires a build with the `db` feature");
}

/// Resolves a snapshot-backed provider, or `None` for schema-less operation.
pub fn resolve(
    config: &BansheeConfig,
    offline: bool,
) -> anyhow::Result<Option<CachedSchemaProvider>> {
    resolve_at(config, &base_dir(), offline)
}

/// Uses the schema cache rooted in a specific configuration directory.
pub fn resolve_at(
    config: &BansheeConfig,
    base: &Path,
    offline: bool,
) -> anyhow::Result<Option<CachedSchemaProvider>> {
    let db = &config.database;
    let Some(url) = db.resolve_url() else {
        return Ok(None);
    };
    let fp = fingerprint(&url, &db.schema);
    let cached = cache::load(base).filter(|snapshot| snapshot.fingerprint == fp);
    if offline
        || !cfg!(feature = "db")
        || cached
            .as_ref()
            .is_some_and(|snapshot| snapshot.is_fresh(&fp, DEFAULT_TTL_SECS))
    {
        return Ok(cached.map(CachedSchemaProvider::new));
    }
    let snapshot = fetch_snapshot(&url, db)?;
    if let Err(e) = cache::save(base, &snapshot) {
        eprintln!("warning: could not write schema cache: {e}");
    }
    Ok(Some(CachedSchemaProvider::new(snapshot)))
}

#[cfg(all(test, not(feature = "db")))]
mod tests {
    use super::*;

    #[test]
    fn lightweight_build_uses_only_a_matching_cache_without_flags() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut config = BansheeConfig::default();
        config.database.url = Some("postgresql://localhost/fixture".to_owned());
        let fingerprint = config_fingerprint(&config).expect("configured database");
        let mut snapshot = SchemaSnapshot::new(fingerprint, "public");
        snapshot.fetched_at = 0;
        cache::save(dir.path(), &snapshot)?;
        assert!(resolve_at(&config, dir.path(), false)?.is_some());

        config.database.schema = "other".to_owned();
        assert!(resolve_at(&config, dir.path(), false)?.is_none());
        Ok(())
    }
}
