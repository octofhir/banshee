#![cfg(feature = "cli")]

use serde_json::Value;
use std::process::Command;

#[test]
fn json_reports_utf8_ranges_and_the_fix_opt_in_policy_per_file() {
    let dir = tempfile::tempdir().expect("create temporary directory");
    let source = "/* Доза 💊 */ select 1; CREATE INDEX idx ON users(id);";
    std::fs::write(dir.path().join("query.sql"), source).expect("write SQL");
    std::fs::write(dir.path().join("clean.sql"), "SELECT 1;").expect("write clean SQL");
    let output = Command::new(env!("CARGO_BIN_EXE_banshee"))
        .current_dir(dir.path())
        .args(["lint", "--format", "json", "query.sql", "clean.sql"])
        .output()
        .expect("run lint");
    assert_eq!(output.status.code(), Some(1));
    let reports: Vec<Value> = std::str::from_utf8(&output.stdout)
        .expect("utf8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("one report per line"))
        .collect();
    assert_eq!(reports.len(), 2);
    assert_eq!(
        reports[1],
        serde_json::json!({"file":"clean.sql", "diagnostics":[]})
    );
    let diagnostics = reports[0]["diagnostics"].as_array().expect("diagnostics");
    let find = |code: &str| {
        diagnostics
            .iter()
            .find(|d| d["code"] == code)
            .expect("rule")
    };
    let keyword = find("CP01");
    let start = source.find("select").unwrap();
    assert_eq!(
        keyword["byte_range"],
        serde_json::json!({"start":start,"end":start+6})
    );
    assert_eq!(keyword["related"], serde_json::json!([]));
    assert_eq!(keyword["line"], 1);
    assert_eq!(keyword["col"], source[..start].chars().count() + 1);
    assert_eq!(keyword["fix"]["requires_unsafe_fixes"], false);
    assert_eq!(keyword["fixable"], true);
    assert_eq!(find("MG01")["fix"]["requires_unsafe_fixes"], true);
    assert_eq!(find("MG01")["fix"]["title"], "Add CONCURRENTLY");
    assert_eq!(find("MG22")["fixable"], false);
    assert_eq!(find("MG22")["fix"], Value::Null);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("query.sql")).unwrap(),
        source
    );
}

#[test]
fn human_diagnostics_point_to_the_right_preview_command() {
    let dir = tempfile::tempdir().expect("create temporary directory");
    std::fs::write(
        dir.path().join("query.sql"),
        "select 1; CREATE INDEX idx ON users(id);",
    )
    .expect("write SQL");
    let output = Command::new(env!("CARGO_BIN_EXE_banshee"))
        .current_dir(dir.path())
        .args(["lint", "--no-color", "query.sql"])
        .output()
        .expect("run lint");
    let text = std::str::from_utf8(&output.stdout).expect("utf8");
    assert!(text.contains("`banshee fix --diff`"), "{text}");
    assert!(
        text.contains("Add CONCURRENTLY — preview with `banshee fix --diff --unsafe-fixes`"),
        "{text}"
    );
}

#[test]
fn lock_warning_is_advisory_in_breaking_mode_and_can_be_excluded() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let prefix = "BEGIN; /* 😀 */ ";
    let ddl = "ALTER TABLE t ADD COLUMN x int";
    let source = format!("{prefix}{ddl};\r\nSELECT 1; COMMIT;");
    std::fs::write(dir.path().join("migration.sql"), &source)?;
    let run = || -> anyhow::Result<Vec<Value>> {
        let output = Command::new(env!("CARGO_BIN_EXE_banshee"))
            .current_dir(dir.path())
            .args(["lint", "--breaking", "--format", "json", "migration.sql"])
            .output()?;
        assert!(output.status.success(), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout)?;
        Ok(report["diagnostics"].as_array().unwrap().clone())
    };
    let findings = run()?;
    let lock = findings.iter().find(|d| d["code"] == "MG31").unwrap();
    assert_eq!(lock["severity"], "warning");
    assert!(lock["help"].is_string());
    assert_eq!(
        lock["related"],
        serde_json::json!([{
            "message": "lock-taking DDL",
            "byte_range": {"start": prefix.len(), "end": prefix.len() + ddl.len()}
        }])
    );

    let output = Command::new(env!("CARGO_BIN_EXE_banshee"))
        .current_dir(dir.path())
        .args(["lint", "--breaking", "--format", "sarif", "migration.sql"])
        .output()?;
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout)?;
    let run_info = &report["runs"][0];
    assert_eq!(run_info["columnKind"], "unicodeCodePoints");
    let result = run_info["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["ruleId"] == "MG31")
        .unwrap();
    assert_eq!(
        result["locations"][0]["physicalLocation"]["region"]["startLine"],
        2
    );
    let start = prefix.chars().count() + 1;
    assert_eq!(
        result["relatedLocations"],
        serde_json::json!([{
            "message": {"text": "lock-taking DDL"},
            "physicalLocation": {
                "artifactLocation": {"uri": "migration.sql"},
                "region": {"startLine": 1, "startColumn": start, "endLine": 1, "endColumn": start + ddl.len()},
            }
        }])
    );
    std::fs::write(
        dir.path().join("banshee.toml"),
        "[lint]\nexclude = [\"MG31\"]\n",
    )?;
    let excluded = run()?;
    assert!(excluded.iter().all(|d| d["code"] != "MG31"));
    assert!(excluded.iter().any(|d| d["code"] == "MG27"));
    Ok(())
}

#[test]
fn selecting_only_mg27_reports_the_first_statement_after_a_local_timeout_expires()
-> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::write(
        dir.path().join("banshee.toml"),
        "[lint]\nselect = [\"MG27\"]\n",
    )?;
    let sql = "BEGIN;\nSET LOCAL lock_timeout = '5s';\nALTER TABLE users ADD COLUMN photo bytea;\nCOMMIT;\nCREATE INDEX CONCURRENTLY users_name_idx ON users(name);";
    std::fs::write(dir.path().join("migration.sql"), sql)?;
    let output = Command::new(env!("CARGO_BIN_EXE_banshee"))
        .current_dir(dir.path())
        .args(["lint", "--format", "json", "migration.sql"])
        .output()?;
    assert_eq!(output.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&output.stdout)?;
    let findings = report["diagnostics"].as_array().unwrap();
    assert_eq!(findings.len(), 1, "{report}");
    assert_eq!(findings[0]["code"], "MG27");
    assert_eq!(findings[0]["line"], 5);
    assert_eq!(findings[0]["fixable"], false);
    Ok(())
}

#[test]
fn explicit_nowait_locks_report_hold_time_without_warning_about_a_wait() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let sql = "BEGIN;\nLOCK TABLE users NOWAIT;\nSELECT 1;\nCOMMIT;";
    std::fs::write(dir.path().join("migration.sql"), sql)?;
    let output = Command::new(env!("CARGO_BIN_EXE_banshee"))
        .current_dir(dir.path())
        .args(["lint", "--breaking", "--format", "json", "migration.sql"])
        .output()?;
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout)?;
    let findings = report["diagnostics"].as_array().unwrap();
    assert_eq!(findings.len(), 1, "{report}");
    assert_eq!(findings[0]["code"], "MG31");
    assert_eq!(findings[0]["line"], 3);
    assert_eq!(findings[0]["related"][0]["message"], "explicit table lock");
    Ok(())
}

#[test]
fn machine_reports_agree_on_cr_crlf_and_unicode_columns() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let sql = "SELECT 1;\r/* 😀 */ select 2;\r\nselect 3;";
    std::fs::write(dir.path().join("query.sql"), sql)?;
    let run = |format: &str| -> anyhow::Result<String> {
        let output = Command::new(env!("CARGO_BIN_EXE_banshee"))
            .current_dir(dir.path())
            .args(["lint", "--format", format, "query.sql"])
            .output()?;
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        Ok(String::from_utf8(output.stdout)?)
    };
    let json: Value = serde_json::from_str(&run("json")?)?;
    let sarif: Value = serde_json::from_str(&run("sarif")?)?;
    let annotations = run("github")?;
    for (n, (line, col)) in [(2, 9), (3, 1)].into_iter().enumerate() {
        let diagnostic = &json["diagnostics"][n];
        assert_eq!(diagnostic["line"], line);
        assert_eq!(diagnostic["col"], col);
        let region = &sarif["runs"][0]["results"][n]["locations"][0]["physicalLocation"]["region"];
        assert_eq!(region["startLine"], line);
        assert_eq!(region["startColumn"], col);
        assert_eq!(region["endColumn"], col + 6);
        assert!(annotations.contains(&format!(",line={line},col={col}::CP01")));
    }
    Ok(())
}

#[test]
fn breaking_gate_keeps_early_and_cross_schema_drops_visible() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let sql = "DROP TABLE app.records;
CREATE TABLE app.records (id bigint);
CREATE TABLE staging.items (id bigint);
ALTER TABLE app.items DROP COLUMN id;
INSERT INTO app.records VALUES (1);
ALTER TABLE app.records ADD COLUMN flag boolean NOT NULL;";
    std::fs::write(dir.path().join("migration.sql"), sql)?;
    let output = Command::new(env!("CARGO_BIN_EXE_banshee"))
        .current_dir(dir.path())
        .args([
            "--offline",
            "lint",
            "--breaking",
            "--format",
            "json",
            "migration.sql",
        ])
        .output()?;
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout)?;
    let findings = report["diagnostics"].as_array().unwrap();
    for (line, code) in [(1, "MG16"), (4, "MG05"), (6, "MG04")] {
        assert!(
            findings
                .iter()
                .any(|d| d["line"] == line && d["code"] == code && d["severity"] == "error"),
            "{report}"
        );
    }
    Ok(())
}

#[test]
fn type_history_distinguishes_schema_mismatches_and_explicit_conversions() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::write(
        dir.path().join("01.sql"),
        "CREATE TABLE app.events (id int, value int); CREATE TABLE archive.changes (id int);",
    )?;
    std::fs::write(
        dir.path().join("02.sql"),
        "ALTER TABLE app.events ALTER COLUMN id TYPE bigint;\nALTER TABLE app.events ALTER COLUMN value TYPE bigint USING 0;\nALTER TABLE app.changes ALTER COLUMN id TYPE bigint;",
    )?;
    let output = Command::new(env!("CARGO_BIN_EXE_banshee"))
        .current_dir(dir.path())
        .args([
            "--offline",
            "lint",
            "--breaking",
            "--format",
            "json",
            "01.sql",
            "02.sql",
        ])
        .output()?;
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let text = std::str::from_utf8(&output.stdout)?;
    let report: Value = serde_json::from_str(text.lines().nth(1).unwrap())?;
    let lines: Vec<_> = report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["code"] == "MG06" && d["severity"] == "error")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, [2, 3], "{report}");
    Ok(())
}

#[test]
fn batch_preserves_argument_order_in_history_and_reports() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::write(
        dir.path().join("banshee.toml"),
        "[templater]\nstyle = 'colon'\n[lint]\nselect = ['MG06']\n",
    )?;
    std::fs::write(
        dir.path().join("create.sql"),
        "CREATE TABLE events (id INT DEFAULT :start_value);",
    )?;
    std::fs::write(
        dir.path().join("alter.sql"),
        "ALTER TABLE events ALTER COLUMN id TYPE BIGINT;",
    )?;
    for (files, exit) in [
        (["create.sql", "alter.sql"], 0),
        (["alter.sql", "create.sql"], 1),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_banshee"))
            .current_dir(dir.path())
            .env("RAYON_NUM_THREADS", "2")
            .args(["--offline", "lint", "--format", "json"])
            .args(files)
            .output()?;
        assert_eq!(output.status.code(), Some(exit), "{output:?}");
        let reports = std::str::from_utf8(&output.stdout)?
            .lines()
            .map(serde_json::from_str::<Value>)
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(reports.len(), 2);
        for (report, file) in reports.iter().zip(files) {
            assert_eq!(report["file"], file);
            if file == "alter.sql" && exit == 1 {
                assert_eq!(report["diagnostics"][0]["code"], "MG06");
            } else {
                assert_eq!(report["diagnostics"], serde_json::json!([]));
            }
        }
    }
    Ok(())
}
