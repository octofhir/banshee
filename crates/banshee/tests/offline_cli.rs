#![cfg(feature = "cli")]

use banshee_schema::{SchemaSnapshot, TableEntry, TableKind, cache, fingerprint};
use std::process::{Command, Output};

// A bad port makes accidental introspection fail before a connection is made.
const URL: &str = "postgresql://localhost:invalid/offline_test";

fn run(dir: &tempfile::TempDir, args: &[&str]) -> anyhow::Result<Output> {
    Ok(Command::new(env!("CARGO_BIN_EXE_banshee"))
        .current_dir(dir.path())
        .args(args)
        .output()?)
}

fn fixture() -> anyhow::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    std::fs::write(
        dir.path().join("banshee.toml"),
        format!("[database]\nurl = '{URL}'\nschema = 'app'\n"),
    )?;
    Ok(dir)
}

#[test]
fn offline_completion_reads_only_a_matching_snapshot_even_after_expiry() -> anyhow::Result<()> {
    let dir = fixture()?;
    let sql = "SELECT * FROM ";
    std::fs::write(dir.path().join("query.sql"), sql)?;
    let has_table = || -> anyhow::Result<bool> {
        let output = run(
            &dir,
            &[
                "complete",
                "--offline",
                "--format",
                "json",
                "--offset",
                &sql.len().to_string(),
                "query.sql",
            ],
        )?;
        assert!(output.status.success(), "{output:?}");
        let result: serde_json::Value = serde_json::from_slice(&output.stdout)?;
        Ok(result["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["label"] == "local_records"))
    };
    assert!(!has_table()?);
    let mut snapshot = SchemaSnapshot::new(fingerprint(URL, "app"), "app");
    snapshot.tables.push(TableEntry {
        name: "local_records".into(),
        schema: "app".into(),
        kind: TableKind::Table,
        columns: Vec::new(),
    });
    snapshot.fetched_at = 0;
    cache::save(dir.path(), &snapshot)?;
    assert!(has_table()?);
    assert_eq!(cache::load(dir.path()).unwrap().fetched_at, 0);

    snapshot.fingerprint = fingerprint(URL, "other");
    cache::save(dir.path(), &snapshot)?;
    assert!(!has_table()?);
    Ok(())
}

#[test]
fn offline_lint_and_fix_work_without_a_cache_and_refresh_is_rejected() -> anyhow::Result<()> {
    let dir = fixture()?;
    std::fs::write(dir.path().join("draft.sql"), "select 1;")?;
    let lint = run(
        &dir,
        &["--offline", "lint", "--format", "json", "draft.sql"],
    )?;
    assert_eq!(lint.status.code(), Some(1), "{lint:?}");
    assert!(String::from_utf8(lint.stdout)?.contains("CP01"));
    let fix = run(&dir, &["fix", "--offline", "draft.sql"])?;
    assert!(fix.status.success(), "{fix:?}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("draft.sql"))?,
        "SELECT 1;"
    );
    let refresh = run(&dir, &["schema", "refresh", "--offline"])?;
    assert_eq!(refresh.status.code(), Some(2), "{refresh:?}");
    assert!(String::from_utf8(refresh.stderr)?.contains("--offline"));
    assert!(!cache::cache_path(dir.path()).exists());
    Ok(())
}
