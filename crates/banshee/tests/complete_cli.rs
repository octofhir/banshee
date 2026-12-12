#![cfg(feature = "cli")]

use std::process::Command;

#[test]
fn completion_uses_document_settings_and_supports_a_limit_override() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    std::fs::write(
        directory.path().join("banshee.toml"),
        "[completion]\nkeywords = false\nmax-items = 1\n",
    )?;
    std::fs::write(directory.path().join("query.sql"), "SELECT ")?;

    let complete = |args: &[&str]| -> anyhow::Result<String> {
        let output = Command::new(env!("CARGO_BIN_EXE_banshee"))
            .current_dir(directory.path())
            .args(["complete", "--offset", "7"])
            .args(args)
            .arg("query.sql")
            .output()?;
        assert!(output.status.success(), "{output:?}");
        Ok(String::from_utf8(output.stdout)?)
    };

    let limited = complete(&[])?;
    assert_eq!(limited.lines().count(), 1);
    assert!(limited.contains("Function"), "{limited}");

    let unlimited = complete(&["--limit", "0"])?;
    assert!(unlimited.lines().count() > 1);
    assert!(unlimited.lines().all(|line| line.contains("Function")));
    Ok(())
}

#[test]
fn offline_completion_uses_cte_columns_in_an_unfinished_query() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let prefix = "WITH p AS (SELECT 1 AS city_id, 2 AS patient_id) SELECT p.";
    std::fs::write(dir.path().join("draft.sql"), format!("{prefix} FROM p;"))?;
    let output = Command::new(env!("CARGO_BIN_EXE_banshee"))
        .current_dir(dir.path())
        .args([
            "complete",
            "--offset",
            &prefix.len().to_string(),
            "draft.sql",
        ])
        .output()?;
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout)?;
    let columns: Vec<_> = stdout
        .lines()
        .filter(|line| line.contains("Column"))
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    assert!(
        columns.contains(&"city_id") && columns.contains(&"patient_id"),
        "{stdout}"
    );
    Ok(())
}

#[test]
fn completion_json_preserves_source_offsets_and_cte_bindings_from_stdin() -> anyhow::Result<()> {
    use std::io::Write;
    use std::process::Stdio;

    let dir = tempfile::tempdir()?;
    std::fs::write(
        dir.path().join("banshee.toml"),
        "[templater]\nstyle = \"colon\"\n[completion]\nmax-items = 1\n",
    )?;
    let prefix = "/* 😀 */ WITH p AS (SELECT :long_key AS city_id, 2 AS patient_id) SELECT p.";
    let mut child = Command::new(env!("CARGO_BIN_EXE_banshee"))
        .current_dir(dir.path())
        .args([
            "complete",
            "--format",
            "json",
            "--offset",
            &prefix.len().to_string(),
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    writeln!(child.stdin.take().unwrap(), "{prefix} FROM p;")?;
    let output = child.wait_with_output()?;
    assert!(output.status.success(), "{output:?}");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(report["file"], "<stdin>");
    assert_eq!(report["offset"], prefix.len());
    assert_eq!(report["context"]["kind"], "column_ref");
    assert_eq!(report["context"]["table"], "p");
    assert_eq!(report["is_incomplete"], true);
    let items = report["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["label"], "city_id");
    assert_eq!(items[0]["kind"], "column");
    assert_eq!(
        items[0]["data"],
        serde_json::json!({
            "kind": "column", "name": "city_id", "table": "p", "data_type": null
        })
    );
    Ok(())
}

#[test]
fn completion_json_distinguishes_an_empty_list_from_invalid_input() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("query.sql"), "SELECT Δ")?;
    std::fs::write(
        dir.path().join("banshee.toml"),
        "[completion]\nkeywords = false\nfunctions = false\n",
    )?;
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_banshee"))
            .current_dir(dir.path())
            .args(["complete", "--format", "json", "--offset"])
            .args(args)
            .output()
    };
    let output = run(&["9", "query.sql"])?;
    assert!(output.status.success(), "{output:?}");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(report["file"], "query.sql");
    assert_eq!(report["items"], serde_json::json!([]));
    assert_eq!(report["is_incomplete"], false);

    for args in [
        &["8", "query.sql"][..],
        &["10", "query.sql"],
        &["7", "."],
        &["7", "query.sql", "query.sql"],
    ] {
        let output = run(args)?;
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
    Ok(())
}
