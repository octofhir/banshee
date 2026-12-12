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
