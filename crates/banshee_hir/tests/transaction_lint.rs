//! Check source attribution and pack selection for embedded consumers.
use banshee_hir::{
    AnalysisOptions, BuiltinLintPack, NullSchemaProvider, RuleCode, analyze_query_with_options,
};
use banshee_parser::parse;
use text_size::TextRange;

#[test]
fn lock_warnings_point_to_work_and_the_acquiring_statement() {
    let sql = r#"BEGIN;
    SAVEPOINT outer_sp;
    ALTER TABLE t DROP COLUMN x;
    SAVEPOINT "inner";
    ROLLBACK TO INNER;
    SELECT 1;
    UPDATE t SET y = 1;
    ROLLBACK TO outer_sp;
    SELECT 2;
    COMMIT;"#;
    let parsed = parse(sql);
    assert!(parsed.errors().is_empty(), "{:?}", parsed.errors());
    let warnings = |pack| {
        let options = AnalysisOptions::new().with_builtin_lint_packs([pack]);
        analyze_query_with_options(&parsed, &NullSchemaProvider, &options)
            .diagnostics
            .into_iter()
            .filter(|d| d.code == Some(RuleCode::Mg31))
            .collect::<Vec<_>>()
    };
    assert!(warnings(BuiltinLintPack::Core).is_empty());
    let diagnostics = warnings(BuiltinLintPack::Migration);
    assert_eq!(diagnostics.len(), 2, "{diagnostics:?}");
    let span = |range: TextRange| sql[usize::from(range.start())..usize::from(range.end())].trim();
    for (d, expected) in diagnostics.iter().zip(["SELECT 1", "UPDATE t SET y = 1"]) {
        assert_eq!(span(d.range.unwrap()), expected);
        assert_eq!(
            span(d.related[0].range.unwrap()),
            "ALTER TABLE t DROP COLUMN x"
        );
        assert!(d.fixes.is_empty());
    }
    assert!(!RuleCode::Mg31.is_breaking());
}

fn timeouts(sql: &str) -> Vec<&str> {
    let parsed = parse(sql);
    assert!(parsed.errors().is_empty(), "{sql}: {:?}", parsed.errors());
    let options = AnalysisOptions::new().with_builtin_lint_packs([BuiltinLintPack::Migration]);
    analyze_query_with_options(&parsed, &NullSchemaProvider, &options)
        .diagnostics
        .into_iter()
        .filter(|d| d.code == Some(RuleCode::Mg27))
        .map(|d| {
            let range = d.range.expect("MG27 points at the unprotected statement");
            sql[usize::from(range.start())..usize::from(range.end())].trim()
        })
        .collect()
}

#[test]
fn timeout_warning_follows_execution_order_and_reports_only_the_first_unprotected_statement() {
    let ddl = "ALTER TABLE t ADD COLUMN flag boolean";
    let index = "CREATE INDEX idx ON t (flag)";
    let late = format!("{ddl}; SET lock_timeout = '5s'; {index};");
    assert_eq!(timeouts(&late), [ddl]);
    let reset = format!("SET lock_timeout TO 5000; {ddl}; RESET lock_timeout; {index}; {ddl};");
    assert_eq!(timeouts(&reset), [index]);
    for before in [
        "SET search_path TO lock_timeout",
        "SET LOCAL lock_timeout = '5s'",
        "SET lock_timeout TO 0",
        "SET statement_timeout = '0 ms'",
        "SET lock_timeout TO '5s'; SET lock_timeout = DEFAULT",
        "SET statement_timeout TO 500; RESET ALL",
        "SET lock_timeout FROM CURRENT",
        "BEGIN; SET LOCAL lock_timeout = '5s'; COMMIT",
        "BEGIN; SET LOCAL lock_timeout = '5s'; COMMIT AND CHAIN",
        "BEGIN; SET SESSION lock_timeout = '5s'; ROLLBACK",
        "BEGIN; SAVEPOINT s; SET LOCAL lock_timeout = '5s'; ROLLBACK TO s",
        "SET lock_timeout = '5s'; BEGIN; SET LOCAL lock_timeout TO 0",
    ] {
        let sql = format!("{before}; {ddl};");
        assert_eq!(timeouts(&sql), [ddl], "{sql}");
    }
}

#[test]
fn timeouts_respect_session_overrides_savepoints_and_independent_settings() {
    for before in [
        "SET SESSION LOCK_TIMEOUT TO '5s'",
        "SET \"statement_timeout\" = 1000",
        "SET lock_timeout TO 5000; SET lock_timeout FROM CURRENT",
        "SET lock_timeout TO 5000; SET statement_timeout TO 0",
        "SET statement_timeout TO 5000; SET lock_timeout = 1; RESET lock_timeout",
        "BEGIN; SET LOCAL lock_timeout = '5s'",
        "BEGIN; SET lock_timeout = '5s'; SET LOCAL lock_timeout = '0s'; COMMIT",
        "SET lock_timeout = '5s'; BEGIN; RESET ALL; ROLLBACK",
        "BEGIN; SET LOCAL statement_timeout = '5s'; SAVEPOINT s; RESET ALL; ROLLBACK TO s",
        "BEGIN; SAVEPOINT s; SET LOCAL lock_timeout TO 100; RELEASE s",
        "BEGIN; SET SESSION statement_timeout TO 500; COMMIT AND CHAIN",
    ] {
        let sql = format!("{before}; ALTER TABLE t ADD COLUMN x int;");
        assert!(timeouts(&sql).is_empty(), "{sql}");
    }
}
