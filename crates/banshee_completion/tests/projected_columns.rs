//! Visibility and output names of local relations through the embedding API.

use banshee_completion::{
    ColumnInfo, CompletionItemKind, CompletionRequest, MemorySchemaProvider, TableInfo, complete,
};

fn labels(query: &str, kind: CompletionItemKind) -> Vec<String> {
    let marker = query.find('|').expect("cursor marker");
    let sql = query.replacen('|', "", 1);
    let schema = MemorySchemaProvider::new()
        .add_table(TableInfo::new("people").with_schema("public"))
        .add_columns(
            Some("public".into()),
            "people",
            vec![ColumnInfo::new("physical", "int")],
        );
    let parsed = banshee_parser::parse(&sql);
    complete(
        CompletionRequest::new(&sql, (marker as u32).into())
            .with_parse(&parsed)
            .with_schema_provider(&schema)
            .with_keywords(false)
            .with_functions(false)
            .with_limit(0),
    )
    .items
    .into_iter()
    .filter(|item| item.kind == kind)
    .map(|item| item.label)
    .collect()
}

fn columns(query: &str) -> Vec<String> {
    labels(query, CompletionItemKind::Column)
}

#[test]
fn select_and_returning_aliases_override_input_names() {
    assert_eq!(
        columns(
            "WITH q AS (SELECT u.id AS local_id, upper(u.name) display_name FROM users u) SELECT q.| FROM q"
        ),
        ["display_name", "local_id"]
    );
    assert_eq!(
        columns(
            "WITH q AS (UPDATE users SET name = 'A' RETURNING id AS local_id, name) SELECT q.| FROM q"
        ),
        ["local_id", "name"]
    );
    assert_eq!(
        columns(
            r#"WITH q(x) AS (SELECT 1, u.id, u.name AS "Display" FROM users u) SELECT q.| FROM q"#
        ),
        [r#""Display""#, "id", "x"]
    );
}

#[test]
fn computed_columns_do_not_expose_expression_inputs() {
    assert_eq!(
        columns(
            "WITH q AS (SELECT COUNT(id), upper(name), amount + 1, joined::text FROM users) SELECT q.| FROM q"
        ),
        ["count", "joined", "upper"]
    );
}

#[test]
fn ctes_shadow_the_catalog_except_for_qualified_table_names() {
    assert_eq!(
        columns("WITH people AS (SELECT 1 AS local_id) SELECT p.| FROM people p"),
        ["local_id"]
    );
    assert_eq!(
        columns("WITH people AS (SELECT 1 AS local_id) SELECT people.ph| FROM people"),
        Vec::<String>::new()
    );
    assert_eq!(
        columns("WITH people AS (SELECT 1 AS local_id) SELECT p.| FROM public.people p"),
        ["physical"]
    );
    assert!(columns("WITH people AS (SELECT 1) SELECT p.| FROM people p").is_empty());
}

#[test]
fn later_ctes_and_nested_names_do_not_leak_into_an_outer_reference() {
    assert_eq!(
        columns(
            "WITH a AS (SELECT p.| FROM people p), people AS (SELECT 1 AS future) SELECT * FROM a"
        ),
        ["physical"]
    );
    assert_eq!(
        columns(
            "WITH q AS (WITH people AS (SELECT 2 AS hidden) SELECT * FROM people) SELECT people.| FROM people"
        ),
        ["physical"]
    );
    assert_eq!(
        columns("WITH RECURSIVE q(id) AS (SELECT q.| FROM q) SELECT * FROM q"),
        ["id"]
    );
}

#[test]
fn derived_tables_expose_only_their_projected_names() {
    assert_eq!(
        columns("SELECT d.| FROM (SELECT id AS local_id FROM users) AS d"),
        ["local_id"]
    );
    assert_eq!(
        columns("SELECT d.| FROM (SELECT id, name FROM users) d(x)"),
        ["name", "x"]
    );
}

#[test]
fn unqualified_completion_uses_only_relations_in_the_current_from_clause() {
    assert_eq!(
        columns("WITH unused AS (SELECT 1 AS hidden), q AS (SELECT 2 AS shown) SELECT | FROM q"),
        ["shown"]
    );
    assert_eq!(
        columns("WITH q AS (SELECT 2 AS shown) SELECT * FROM q WHERE sh|"),
        ["shown"]
    );
    assert_eq!(
        columns("WITH q AS (SELECT 2 AS shown) SELECT | FROM people JOIN q ON TRUE"),
        ["physical", "shown"]
    );
}

#[test]
fn from_suggests_visible_ctes_unless_a_schema_is_explicit() {
    let aliases = |query| labels(query, CompletionItemKind::Alias);
    assert_eq!(
        aliases("WITH people AS (SELECT 1 AS local_id) SELECT * FROM pe|"),
        ["people"]
    );
    assert!(
        labels(
            "WITH people AS (SELECT 1 AS local_id) SELECT * FROM pe|",
            CompletionItemKind::Table
        )
        .is_empty()
    );
    assert!(aliases("WITH people AS (SELECT 1 AS local_id) SELECT * FROM public.pe|").is_empty());
    assert_eq!(
        aliases(
            "WITH earlier AS (SELECT 1), q AS (SELECT * FROM |), future AS (SELECT 2) SELECT * FROM q"
        ),
        ["earlier"]
    );
}

#[test]
fn quoted_cte_names_are_case_sensitive_and_unused_inner_columns_stay_hidden() {
    assert_eq!(
        columns(r#"WITH "People" AS (SELECT 1 AS local_id) SELECT p.| FROM "People" p"#),
        ["local_id"]
    );
    assert_eq!(
        columns(r#"WITH "People" AS (SELECT 1 AS local_id) SELECT p.| FROM people p"#),
        ["physical"]
    );
    assert!(columns("WITH q AS (SELECT physical FROM people) SELECT |").is_empty());
    assert!(columns("SELECT physical FROM people; SELECT |").is_empty());
}
