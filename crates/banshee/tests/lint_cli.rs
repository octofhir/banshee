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
