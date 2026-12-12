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
