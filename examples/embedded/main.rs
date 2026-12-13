//! Run an editor request inside a Rust server without starting a database or LSP.
//! Run from the workspace with `cargo run --locked -p banshee-embedded --example embedded_server`.

use std::sync::Arc;

use banshee_completion::{
    ColumnInfo, CompletionRequest, CompletionResult, JsonbField, JsonbFieldType, JsonbSchema,
    MemorySchemaProvider, SchemaProvider, TableInfo, complete,
};
use banshee_format::{FormatConfig, TextEdit, edits::format_parsed_edits};
use banshee_hir as hir;
use banshee_syntax::ast::{AstNode, SelectStmt};
use banshee_syntax::{Parse, SourceIndex, SyntaxNode};

/// The host keeps its catalog across document revisions.
struct Catalog(MemorySchemaProvider);

impl Catalog {
    fn new() -> Self {
        let name = JsonbSchema::new().with_field(JsonbField::new("family", JsonbFieldType::String));
        let resource = JsonbSchema::new()
            .with_field(JsonbField::new("name", JsonbFieldType::Array).with_nested(name));
        let schema = Some("clinical".to_owned());
        Self(
            MemorySchemaProvider::new()
                .add_table(TableInfo::new("patient").with_schema("clinical"))
                .add_columns(
                    schema.clone(),
                    "patient",
                    vec![ColumnInfo::new("resource", "jsonb")],
                )
                .add_jsonb_schema(schema, "patient", "resource", resource),
        )
    }
}

// Expose the same table and column metadata to the analyzer.
impl hir::SchemaProvider for Catalog {
    fn lookup_table(&self, schema: Option<&str>, name: &str) -> Option<hir::TableInfo> {
        // This console requires a schema-qualified table.
        let schema = schema?;
        let table = self.0.table(Some(schema), name)?;
        Some(hir::TableInfo {
            schema: table.schema,
            name: table.name,
            table_type: hir::TableType::Table,
        })
    }

    fn lookup_columns(&self, schema: Option<&str>, table: &str) -> Vec<hir::ColumnInfo> {
        self.0
            .columns(schema, table)
            .into_iter()
            .map(|column| hir::ColumnInfo {
                name: column.name,
                data_type: match column.data_type.as_str() {
                    "jsonb" => hir::DataType::Jsonb,
                    _ => hir::DataType::Unknown,
                },
                nullable: column.nullable,
                ordinal: column.ordinal,
            })
            .collect()
    }
}

/// Console style suggestion only. The host enforces actual execution limits separately.
struct PreviewRule;

impl hir::LintRulePack for PreviewRule {
    fn apply(&self, root: &SyntaxNode, analyzer: &mut hir::Analyzer<'_>) {
        for select in root.children().cloned().filter_map(SelectStmt::cast) {
            if let Some(from) = select.from_clause()
                && select.limit_clause().is_none()
            {
                analyzer.warning(
                    "Consider LIMIT for a console preview",
                    Some(from.syntax().text_range()),
                );
            }
        }
    }
}

/// Replace both fields together after every edit.
struct Document<'a> {
    source: SourceIndex<'a>,
    parse: Parse,
}

impl<'a> Document<'a> {
    fn new(sql: &'a str) -> Self {
        Self {
            source: SourceIndex::new(sql),
            parse: banshee_parser::parse(sql),
        }
    }

    fn suggestions(
        &self,
        catalog: &Catalog,
        line: usize,
        utf16: usize,
    ) -> Option<CompletionResult> {
        let byte = self.source.utf16_offset(line, utf16)?;
        let request = CompletionRequest::new(self.source.text(), byte.try_into().ok()?)
            .with_parse(&self.parse)
            .with_schema_provider(&catalog.0);
        Some(complete(request))
    }

    fn review(&self, catalog: &Catalog) -> hir::Analysis {
        let options = hir::AnalysisOptions::new()
            .with_builtin_lint_packs([hir::BuiltinLintPack::Core])
            .with_external_lint_pack(Arc::new(PreviewRule));
        hir::analyze_query_with_options(&self.parse, catalog, &options)
    }

    fn edits(&self) -> Vec<TextEdit> {
        format_parsed_edits(
            self.source.text(),
            &self.parse,
            &FormatConfig::sqlstyle(),
            None,
        )
    }
}

const SQL: &str = "/* 😀 */ select p.resource->'name'->0->>'fa' from clinical.patient as p;";

const CURSOR: usize = 43; // UTF-16 column after fa on line zero.

fn main() -> Result<(), &'static str> {
    let catalog = Catalog::new();
    let doc = Document::new(SQL);
    let result = doc
        .suggestions(&catalog, 0, CURSOR)
        .ok_or("invalid cursor")?;
    for item in result.items {
        println!("suggestion: {}", item.label);
    }
    for diagnostic in doc.review(&catalog).diagnostics {
        if let Some(range) = diagnostic.range {
            let at = doc.source.position(range.start().into());
            println!("{}:{} {}", at.line, at.utf16_column, diagnostic.message);
        }
    }
    println!("format edits: {}", doc.edits().len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projected_jsonb_retains_the_catalog_column_in_completion_data() {
        let sql = "WITH q AS (SELECT resource AS doc FROM clinical.patient) SELECT doc->'name'->0->>'fa' FROM q";
        let doc = Document::new(sql);
        let cursor = sql.find("' FROM q").unwrap();
        let result = doc.suggestions(&Catalog::new(), 0, cursor).unwrap();
        assert!(matches!(&result.items[0].data,
            banshee_completion::CompletionData::JsonbPath { base_column, path }
            if base_column == "resource" && path == &["name", "0", "family"]));
    }

    #[test]
    fn same_revision_supplies_completion_lint_and_edits() {
        let catalog = Catalog::new();
        let doc = Document::new(SQL);
        assert!(doc.parse.errors().is_empty());
        assert!(doc.suggestions(&catalog, 0, 4).is_none()); // inside the emoji
        let before = "/* 😀 */ select p.resource->'name'->0->>'fa";
        assert_eq!(doc.source.utf16_offset(0, CURSOR), Some(before.len()));
        let items = doc.suggestions(&catalog, 0, CURSOR).unwrap().items;
        assert_eq!(items[0].label, "family");
        let diagnostics = doc.review(&catalog).diagnostics;
        assert_eq!(diagnostics.len(), 2, "{diagnostics:?}");
        assert!(
            diagnostics
                .iter()
                .any(|d| d.message.contains("console preview"))
        );
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code == Some(hir::RuleCode::Al03))
        );
        let mut formatted = SQL.to_owned();
        for edit in doc.edits().into_iter().rev() {
            formatted.replace_range(std::ops::Range::<usize>::from(edit.range), &edit.new_text);
        }
        assert!(formatted.contains("SELECT"), "{formatted}");
        assert!(banshee_parser::parse(&formatted).errors().is_empty());
        let limited = Document::new(
            "SELECT p.resource FROM clinical.patient AS p ORDER BY p.resource LIMIT 25;",
        );
        let diagnostics = limited.review(&catalog).diagnostics;
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }
}
