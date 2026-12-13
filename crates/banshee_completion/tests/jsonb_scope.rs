//! Completion through the public embedding API, with schema data provided by the host.
use banshee_completion::{
    CompletionItemKind, CompletionRequest, JsonbField, JsonbFieldType, JsonbSchema,
    MemorySchemaProvider, TableInfo, complete,
};
use text_size::TextSize;

fn fields_at_cursor(query: &str) -> Vec<String> {
    let offset = query.find('|').expect("cursor marker");
    let sql = query.replacen('|', "", 1);
    let name = JsonbSchema::new()
        .with_field(JsonbField::new("family", JsonbFieldType::String))
        .with_field(JsonbField::new("given", JsonbFieldType::Array));
    let patient = JsonbSchema::new()
        .with_field(JsonbField::new("name", JsonbFieldType::Array).with_nested(name))
        .with_field(JsonbField::new("active", JsonbFieldType::Boolean));
    let observation =
        JsonbSchema::new().with_field(JsonbField::new("status", JsonbFieldType::String));
    let provider = MemorySchemaProvider::new()
        // A host can have identically named tables in different schemas.
        .add_table(TableInfo::new("patient").with_schema("archive"))
        .add_jsonb_schema(
            Some("archive".into()),
            "patient",
            "resource",
            JsonbSchema::new().with_field(JsonbField::new("archivedAt", JsonbFieldType::String)),
        )
        .add_table(TableInfo::new("observation").with_schema("clinical"))
        .add_table(TableInfo::new("patient").with_schema("clinical"))
        .add_jsonb_schema(Some("clinical".into()), "patient", "resource", patient)
        .add_jsonb_schema(
            Some("clinical".into()),
            "observation",
            "resource",
            observation,
        );
    let parse = banshee_parser::parse(&sql);
    let result = complete(
        CompletionRequest::new(&sql, TextSize::new(offset as u32))
            .with_parse(&parse)
            .with_schema_provider(&provider)
            .with_limit(0),
    );
    result
        .items
        .into_iter()
        .filter(|item| item.kind == CompletionItemKind::JsonbPath)
        .map(|item| item.label)
        .collect()
}

#[test]
fn qualified_jsonb_uses_the_joined_table_behind_an_alias() {
    assert_eq!(
        fields_at_cursor(
            "SELECT p.resource->'name'->0->>'fa|' FROM clinical.observation o JOIN clinical.patient AS p ON p.id = o.id"
        ),
        ["family"]
    );
}

#[test]
fn hash_arrow_preserves_the_empty_key_at_the_cursor() {
    assert_eq!(
        fields_at_cursor("SELECT patient.resource #>> '{name,0,|}' FROM clinical.patient"),
        ["family", "given"]
    );
}

#[test]
fn unqualified_jsonb_does_not_leak_from_an_earlier_statement() {
    assert_eq!(
        fields_at_cursor(
            "SELECT id FROM clinical.observation; SELECT resource->'|' FROM clinical.patient"
        ),
        ["active", "name"]
    );
}

#[test]
fn jsonb_uses_only_the_key_prefix_at_the_cursor() {
    assert_eq!(
        fields_at_cursor("SELECT patient.resource->'name'->0->>'fa|x' FROM clinical.patient"),
        ["family"]
    );
}

#[test]
fn an_inner_alias_cannot_replace_the_outer_binding() {
    assert_eq!(
        fields_at_cursor(
            "SELECT p.resource->'|' FROM clinical.patient AS p JOIN (SELECT id FROM clinical.observation AS p) AS d ON d.id = p.id"
        ),
        ["active", "name"]
    );
}

#[test]
fn ambiguous_join_does_not_guess_a_resource_type() {
    assert!(fields_at_cursor(
        "SELECT resource->'|' FROM clinical.patient p JOIN clinical.observation o ON p.id = o.id"
    ).is_empty());
}

#[test]
fn ignore_accessors_to_the_right_of_the_cursor() {
    assert_eq!(
        fields_at_cursor("SELECT p.resource->'na|me'->0->>'family' FROM clinical.patient p"),
        ["name"]
    );
    assert_eq!(
        fields_at_cursor("SELECT p.resource #>> '{na|me,0,family}' FROM clinical.patient p"),
        ["name"]
    );
}

#[test]
fn arrow_at_the_cursor_starts_a_fresh_accessor() {
    assert_eq!(
        fields_at_cursor("SELECT p.id FROM clinical.patient p WHERE p.resource->'name'->0->>|"),
        ["family", "given"]
    );
}

#[test]
fn update_target_alias_resolves_in_returning_clause() {
    assert_eq!(
        fields_at_cursor(
            "UPDATE clinical.patient AS p SET id = 'dummy' RETURNING p.resource->>'ac|'"
        ),
        ["active"]
    );
}

#[test]
fn resolve_both_schema_qualifications_before_provider_lookup() {
    assert_eq!(
        fields_at_cursor("SELECT patient.resource->'|' FROM clinical.patient"),
        ["active", "name"]
    );
    assert_eq!(
        fields_at_cursor("SELECT archive.patient.resource->'|' FROM archive.patient"),
        ["archivedAt"]
    );
}

#[test]
fn alias_matching_folds_unquoted_names() {
    assert_eq!(
        fields_at_cursor("SELECT P.resource->'|' FROM clinical.patient p"),
        ["active", "name"]
    );
    assert_eq!(
        fields_at_cursor("SELECT p.resource->'|' FROM clinical.patient AS P"),
        ["active", "name"]
    );
}

#[test]
fn unfinished_key_after_from_keeps_the_table_and_prefix() {
    assert_eq!(
        fields_at_cursor("SELECT p.id FROM clinical.patient p WHERE p.resource->'name'->0->>'fa|"),
        ["family"]
    );
    assert_eq!(
        fields_at_cursor("SELECT p.id FROM clinical.patient p WHERE p.resource #>> '{name,0,fa|"),
        ["family"]
    );
}

#[test]
fn quoted_aliases_and_unicode_cursor_offsets_are_preserved() {
    assert!(
        fields_at_cursor(r#"SELECT "patient".resource->'|' FROM clinical.patient AS "Patient""#)
            .is_empty()
    );
    assert_eq!(
        fields_at_cursor(
            r#"SELECT 'Данные', "Patient".resource->'ac|тивный' FROM clinical.patient AS "Patient""#
        ),
        ["active"]
    );
}

#[test]
fn jsonpath_operators_use_the_cursor_and_the_qualified_base() {
    for sql in [
        "SELECT p.resource @? '$.name[*].fa|x' FROM clinical.patient p",
        "SELECT p.resource @@ '$.name[0].fa| == \"Meyer\"' FROM clinical.patient p",
        "SELECT * FROM clinical.patient p WHERE p.resource @? '$.name[last].fa|",
        "SELECT * FROM clinical.patient p WHERE resource @? 'strict $.name[*] ? (@.fa|)'",
        r#"SELECT "P".resource @? '$."name"[*].fa|' FROM clinical.observation o JOIN clinical.patient "P" ON o.id = "P".id"#,
    ] {
        assert_eq!(fields_at_cursor(sql), ["family"], "{sql}");
    }
    assert_eq!(
        fields_at_cursor("SELECT p.resource @? '$.name[*].|' FROM clinical.patient p"),
        ["family", "given"]
    );
}

#[test]
fn jsonpath_functions_use_only_the_second_argument_and_accept_incomplete_sql() {
    for sql in [
        "SELECT jsonb_path_query(p.resource, '$.name[*].fa|') FROM clinical.patient p",
        "SELECT jsonb_path_query_first_tz(resource, 'lax $.name[0].fa|') FROM clinical.patient",
        "SELECT * FROM clinical.patient p WHERE pg_catalog.JSONB_PATH_EXISTS(p.resource, '$.name[*].fa|",
        "SELECT jsonb_path_match(resource, /* path */ '$.name[*].fa|', '{}') FROM clinical.patient",
    ] {
        assert_eq!(fields_at_cursor(sql), ["family"], "{sql}");
    }
}

#[test]
fn unrelated_strings_and_ambiguous_bases_do_not_offer_schema_fields() {
    for sql in [
        "SELECT resource @? '$.|' FROM clinical.patient p JOIN clinical.observation o ON o.id = p.id",
        "SELECT jsonb_path_query(resource, '$.name', '$.|') FROM clinical.patient",
        "SELECT custom.jsonb_path_query(resource, '$.|') FROM clinical.patient",
        "SELECT other(resource, '$.|') FROM clinical.patient",
        "SELECT jsonb_path_exists(f(resource), '$.|') FROM clinical.patient",
        "SELECT p.resource @? '$.name'| FROM clinical.patient p",
        "SELECT p.resource @? '$.name[*] ? (@.family == \"a.b|\")' FROM clinical.patient p",
        "SELECT p.resource @? '$.name[*].size().|' FROM clinical.patient p",
    ] {
        assert!(fields_at_cursor(sql).is_empty(), "{sql}");
    }
}

#[test]
fn jsonpath_data_tracks_the_array_and_escapes_sql_and_json_quotes() {
    use banshee_completion::{CompletionContext, CompletionData};
    let key = "author's \"family\"";
    let element = JsonbSchema::new()
        .with_field(JsonbField::new(key, JsonbFieldType::String).with_description("Display name"));
    let shape = JsonbSchema::new()
        .with_field(JsonbField::new("names", JsonbFieldType::Array).with_nested(element));
    let provider = MemorySchemaProvider::new().add_jsonb_schema(None, "people", "doc", shape);
    let sql = "SELECT * FROM people WHERE doc @? '$.names[*].au";
    let result = complete(
        CompletionRequest::new(sql, (sql.len() as u32).into())
            .with_schema_provider(&provider)
            .with_limit(1),
    );
    assert!(matches!(result.context,
        CompletionContext::JsonPath { current_path } if current_path == "$.names[*].au"));
    let item = &result.items[0];
    assert_eq!(item.label, key);
    assert_eq!(item.documentation.as_deref(), Some("Display name"));
    assert_eq!(
        item.insert_text.as_deref(),
        Some(r#""author''s \"family\"""#)
    );
    assert!(matches!(&item.data,
        CompletionData::JsonbPath { base_column, path }
         if base_column == "doc" && path == &["names", "*", key]));
}

#[test]
fn local_projections_do_not_borrow_a_catalog_tables_json_shape() {
    assert!(fields_at_cursor(
        "WITH patient AS (SELECT other AS resource FROM events) SELECT p.resource->'|' FROM patient p"
    ).is_empty());
    assert!(fields_at_cursor(
        "SELECT patient.resource @? '$.|' FROM (SELECT other AS resource FROM events) AS patient"
    ).is_empty());
}

#[test]
fn direct_projections_keep_the_source_column_for_jsonb_and_jsonpath() {
    for sql in [
        "WITH q AS (SELECT p.resource AS doc FROM clinical.patient p) SELECT q.doc->'name'->0->>'fa|' FROM q",
        "WITH q(body) AS (SELECT p.resource FROM clinical . patient p) SELECT d.doc @? '$.name[*].fa|' FROM q AS d(doc)",
        "WITH q(id, doc) AS (SELECT 1, p.resource FROM clinical.patient p) SELECT doc #>> '{name,0,fa|}' FROM q",
        "SELECT d.doc @? '$.name[*].fa|' FROM (SELECT (p.resource) AS doc FROM clinical.patient p) d",
        "SELECT jsonb_path_query(d.doc, '$.name[*].fa|') FROM (SELECT resource FROM clinical.patient) AS d(doc)",
        "WITH a AS (SELECT p.resource AS r FROM clinical.patient p JOIN clinical.observation o ON p.id = o.id), b AS (SELECT a.r AS body FROM a) SELECT t.body->'name'->0->>'fa|' FROM b t",
        "WITH q AS (UPDATE clinical.patient AS p SET id = 'dummy' RETURNING p.resource AS doc) SELECT doc @? '$.name[*].fa|' FROM q",
        r#"WITH "Patient" AS (SELECT p.resource AS "Doc" FROM clinical.patient p) SELECT q."Doc"->'name'->0->>'fa|' FROM "Patient" q"#,
    ] {
        assert_eq!(fields_at_cursor(sql), ["family"], "{sql}");
    }
}

#[test]
fn qualified_input_before_from_does_not_override_local_projections() {
    assert_eq!(
        fields_at_cursor("SELECT clinical.patient.resource->'ac|'"),
        ["active"]
    );
    assert!(
        fields_at_cursor("WITH patient AS (SELECT 1 AS resource) SELECT patient.resource->'|'")
            .is_empty()
    );
    assert!(
        fields_at_cursor("WITH q AS (SELECT patient.resource) SELECT resource->'|' FROM q")
            .is_empty()
    );
}

#[test]
fn uncertain_projections_never_guess_a_catalog_shape() {
    for sql in [
        "WITH patient AS (SELECT upper(resource) AS resource FROM clinical.patient) SELECT resource->'|' FROM patient",
        "WITH q AS (SELECT resource FROM clinical.patient) SELECT resource->'|' FROM q AS d(doc)",
        "WITH patient AS (SELECT resource::text AS resource FROM clinical.patient) SELECT resource->'|' FROM patient",
        "WITH patient AS (SELECT resource FROM clinical.patient UNION ALL SELECT resource FROM clinical.observation) SELECT resource @? '$.|' FROM patient",
        "WITH patient AS (SELECT p.resource, o.resource FROM clinical.patient p JOIN clinical.observation o ON true) SELECT resource->'|' FROM patient",
        "WITH patient AS (SELECT resource FROM clinical.patient p JOIN clinical.observation o ON true) SELECT resource->'|' FROM patient",
        "WITH patient AS (SELECT p.*, p.resource FROM clinical.patient p) SELECT resource->'|' FROM patient",
        "WITH RECURSIVE patient(resource) AS (SELECT resource FROM patient) SELECT resource->'|' FROM patient",
        r#"WITH patient AS (SELECT resource AS "DOC" FROM clinical.patient) SELECT doc->'|' FROM patient"#,
        "WITH patient AS (SELECT patient.resource FROM clinical.observation o) SELECT resource->'|' FROM patient",
    ] {
        assert!(fields_at_cursor(sql).is_empty(), "{sql}");
    }
}

#[test]
fn extract_path_completes_the_current_quoted_segment() {
    for sql in [
        "SELECT jsonb_extract_path(p.resource, 'name', '0', 'fa|') FROM clinical.patient p",
        "SELECT jsonb_extract_path_text(p.resource, 'name', '-1', 'fa|x', 'later') FROM clinical.patient p",
        "SELECT * FROM clinical.patient p WHERE pg_catalog.JSONB_EXTRACT_PATH_TEXT(p.resource, 'name', /* index */ '0', 'fa|",
        "WITH q AS (SELECT resource AS doc FROM clinical.patient) SELECT jsonb_extract_path(doc, 'name', '1', 'fa|') FROM q",
    ] {
        assert_eq!(fields_at_cursor(sql), ["family"], "{sql}");
    }
    assert_eq!(
        fields_at_cursor("SELECT jsonb_extract_path(resource, 'na|', '0') FROM clinical.patient"),
        ["name"]
    );
}

#[test]
fn extract_path_rejects_dynamic_segments_and_non_builtin_calls() {
    for sql in [
        "SELECT custom.jsonb_extract_path(resource, '|') FROM clinical.patient",
        "SELECT jsonb_extract_path(coalesce(resource, '{}'), '|') FROM clinical.patient",
        "SELECT jsonb_extract_path(resource, some_key, '|') FROM clinical.patient",
        "SELECT jsonb_extract_path(resource, lower('name'), '|') FROM clinical.patient",
        "SELECT jsonb_extract_path(resource, 'name', 0, '|') FROM clinical.patient",
        "SELECT jsonb_extract_path(resource, 'name', '0', 'fa'|) FROM clinical.patient",
        "SELECT jsonb_extract_path(resource, '|') FROM clinical.patient p JOIN clinical.observation o ON true",
        "SELECT jsonb_set(resource, '|', '{}') FROM clinical.patient",
    ] {
        assert!(fields_at_cursor(sql).is_empty(), "{sql}");
    }
}

#[test]
fn extract_path_decodes_and_encodes_sql_quotes_in_keys() {
    use banshee_completion::CompletionData;
    let child =
        JsonbSchema::new().with_field(JsonbField::new("author's name", JsonbFieldType::String));
    let shape = JsonbSchema::new()
        .with_field(JsonbField::new("book's", JsonbFieldType::Object).with_nested(child));
    let provider = MemorySchemaProvider::new().add_jsonb_schema(None, "books", "doc", shape);
    let sql = "SELECT * FROM books WHERE jsonb_extract_path_text(doc, 'book''s', 'au";
    let result = complete(
        CompletionRequest::new(sql, (sql.len() as u32).into()).with_schema_provider(&provider),
    );
    assert_eq!(result.items.len(), 1, "{result:?}");
    let item = &result.items[0];
    assert_eq!(item.label, "author's name");
    assert_eq!(item.insert_text.as_deref(), Some("author''s name"));
    assert!(
        matches!(&item.data, CompletionData::JsonbPath { base_column, path }
        if base_column == "doc" && path == &["book's", "author's name"])
    );
}
