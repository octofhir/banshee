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

#[test]
fn explicit_table_locks_distinguish_waiting_from_holding() {
    let run = |sql: &str| {
        let parsed = parse(sql);
        assert!(parsed.errors().is_empty(), "{sql}: {:?}", parsed.errors());
        let options = AnalysisOptions::new().with_builtin_lint_packs([BuiltinLintPack::Migration]);
        analyze_query_with_options(&parsed, &NullSchemaProvider, &options)
            .diagnostics
            .into_iter()
            .filter(|d| d.code == Some(RuleCode::Mg31))
            .collect::<Vec<_>>()
    };
    for lock in [
        "LOCK t",
        "LOCK TABLE ONLY app.t, logs IN ACCESS EXCLUSIVE MODE",
        "LOCK t IN ACCESS /* comment */ EXCLUSIVE MODE NOWAIT",
        "LOCK TABLE t NOWAIT",
    ] {
        let sql = format!("BEGIN; {lock}; SELECT 1; COMMIT; SELECT 2;");
        let findings = run(&sql);
        assert_eq!(findings.len(), 1, "{sql}");
        let span =
            |range: TextRange| sql[usize::from(range.start())..usize::from(range.end())].trim();
        assert_eq!(span(findings[0].range.unwrap()), "SELECT 1");
        let related = &findings[0].related[0];
        assert_eq!(span(related.range.unwrap()), lock);
        assert_eq!(related.message, "explicit table lock");
        if lock.ends_with("NOWAIT") {
            assert!(timeouts(&sql).is_empty(), "{lock}");
        } else {
            assert_eq!(timeouts(&sql), [lock]);
        }
    }
    for mode in [
        "ACCESS SHARE",
        "ROW SHARE",
        "ROW EXCLUSIVE",
        "SHARE UPDATE EXCLUSIVE",
        "SHARE",
        "SHARE ROW EXCLUSIVE",
        "EXCLUSIVE",
    ] {
        let sql = format!("BEGIN; LOCK t IN {mode} MODE; SELECT 1; COMMIT;");
        assert!(run(&sql).is_empty(), "{sql}");
    }
    assert!(run("BEGIN; SAVEPOINT s; LOCK t; ROLLBACK TO s; SELECT 1; END;").is_empty());
    assert!(run("BEGIN; LOCK t; COMMIT AND CHAIN; SELECT 1; END;").is_empty());
    assert!(run("BEGIN; LOCK t; ROLLBACK; SELECT 1;").is_empty());
    assert!(timeouts("BEGIN; SET LOCAL lock_timeout = '3s'; LOCK t; END;").is_empty());
}

#[test]
fn concurrent_index_diagnostics_point_to_the_active_transaction() {
    for command in [
        "CREATE INDEX CONCURRENTLY idx ON t(id)",
        "DROP INDEX CONCURRENTLY IF EXISTS idx",
    ] {
        let sql = format!("BEGIN; COMMIT AND CHAIN; SAVEPOINT p; ROLLBACK TO p; {command}; END;");
        let parsed = parse(&sql);
        assert!(parsed.errors().is_empty(), "{sql}: {:?}", parsed.errors());
        let options = AnalysisOptions::new().with_builtin_lint_packs([BuiltinLintPack::Migration]);
        let output = analyze_query_with_options(&parsed, &NullSchemaProvider, &options);
        let finding = output
            .diagnostics
            .iter()
            .find(|d| d.code == Some(RuleCode::Mg19))
            .unwrap();
        let span =
            |range: TextRange| sql[usize::from(range.start())..usize::from(range.end())].trim();
        assert_eq!(span(finding.range.unwrap()), command);
        assert_eq!(span(finding.related[0].range.unwrap()), "COMMIT AND CHAIN");
        assert!(finding.fixes.is_empty());
    }
}

#[test]
fn index_and_idempotency_rules_track_only_open_transactions() {
    let pair = "CREATE INDEX idx ON t(id); DROP INDEX idx;";
    let sql = format!(
        "{pair} START TRANSACTION; {pair} BEGIN; SAVEPOINT s; ROLLBACK TO s;
        {pair} COMMIT AND CHAIN; {pair} ABORT AND NO CHAIN; {pair}
        BEGIN; {pair} ROLLBACK; {pair}"
    );
    let parsed = parse(&sql);
    assert!(parsed.errors().is_empty(), "{sql}: {:?}", parsed.errors());
    let options = AnalysisOptions::new().with_builtin_lint_packs([BuiltinLintPack::Migration]);
    let output = analyze_query_with_options(&parsed, &NullSchemaProvider, &options);
    let starts: Vec<_> = sql.match_indices(pair).map(|(at, _)| at).collect();
    let drop_at = pair.find("DROP").unwrap();
    let outside = [starts[0], starts[4], starts[6]];
    for (code, positions) in [
        (RuleCode::Mg01, outside.to_vec()),
        (
            RuleCode::Mg12,
            outside.map(|start| start + drop_at).to_vec(),
        ),
        (
            RuleCode::Mg22,
            outside
                .into_iter()
                .flat_map(|start| [start, start + drop_at])
                .collect(),
        ),
    ] {
        let mut actual = output
            .diagnostics
            .iter()
            .filter(|d| d.code == Some(code))
            .map(|d| usize::from(d.range.unwrap().start()))
            .collect::<Vec<_>>();
        actual.sort_unstable();
        assert_eq!(actual, positions, "{code:?}");
    }
}
