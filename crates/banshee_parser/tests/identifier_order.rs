//! Quoting changes an identifier's spelling, never its position in a name.
use banshee_parser::parse;
use banshee_syntax::SyntaxToken;
use banshee_syntax::ast::{AstNode, ColumnRef, Cte, FuncCall, InsertColumns, TableName};

fn spellings(tokens: impl Iterator<Item = SyntaxToken>) -> Vec<String> {
    tokens.map(|t| t.text().to_owned()).collect()
}

#[test]
fn table_names_stop_before_explicit_and_implicit_aliases() {
    for from in [
        r#""Tenant".records AS r"#,
        r#""Tenant".records "R""#,
        r#""Tenant".records AS r ("A", b)"#,
        r#"ONLY "Tenant".records r"#,
    ] {
        let sql = format!("SELECT 1 FROM {from};");
        let parsed = parse(&sql);
        assert!(parsed.errors().is_empty(), "{sql}: {:?}", parsed.errors());
        let table = parsed
            .syntax()
            .descendants()
            .find_map(|n| TableName::cast(n.clone()))
            .unwrap();
        assert_eq!(
            spellings(table.name_parts()),
            ["\"Tenant\"", "records"],
            "{sql}"
        );
        assert_eq!(table.name().unwrap().text(), "records");
        assert_eq!(table.schema().unwrap().text(), "\"Tenant\"");
        assert!(table.catalog().is_none());
    }
}

#[test]
fn column_and_function_names_respect_source_order() {
    let sql = r#"SELECT "App".events.id, e."Value", "App".sanitize(e.id), app."Display"(e.id) FROM events e;"#;
    let parsed = parse(sql);
    assert!(parsed.errors().is_empty(), "{:?}", parsed.errors());
    let root = parsed.syntax();
    let mut refs = root
        .descendants()
        .filter_map(|n| ColumnRef::cast(n.clone()));
    let column = refs.next().unwrap();
    assert_eq!(column.schema().unwrap().text(), "\"App\"");
    assert_eq!(column.table().unwrap().text(), "events");
    assert_eq!(column.column().unwrap().text(), "id");
    assert_eq!(spellings(column.parts()), ["\"App\"", "events", "id"]);
    assert_eq!(spellings(refs.next().unwrap().parts()), ["e", "\"Value\""]);
    let functions = root
        .descendants()
        .filter_map(|n| FuncCall::cast(n.clone())?.name());
    assert_eq!(spellings(functions), ["sanitize", "\"Display\""]);
}

#[test]
fn cte_and_insert_columns_exclude_the_binding_and_keep_positional_order() {
    let sql = r#"WITH "Rows" ("Id", city, "Zip") AS (SELECT 1, 2, 3), empty_list AS (SELECT 1)
                 INSERT INTO records ("Id", city, "Zip") SELECT * FROM "Rows";"#;
    let parsed = parse(sql);
    assert!(parsed.errors().is_empty(), "{:?}", parsed.errors());
    let root = parsed.syntax();
    let mut ctes = root.descendants().filter_map(|n| Cte::cast(n.clone()));
    let first = ctes.next().unwrap();
    assert_eq!(first.name().unwrap().text(), "\"Rows\"");
    let expected = ["\"Id\"", "city", "\"Zip\""];
    assert_eq!(spellings(first.columns()), expected);
    assert!(ctes.next().unwrap().columns().next().is_none());
    let insert = root
        .descendants()
        .find_map(|n| InsertColumns::cast(n.clone()))
        .unwrap();
    assert_eq!(spellings(insert.columns()), expected);
}
