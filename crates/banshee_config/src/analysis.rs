//! Configure analysis and project findings back onto source documents.

use std::sync::Arc;

use banshee_hir::{
    AnalysisOptions, BuiltinLintPack, Diagnostic, MigrationColumns, NullSchemaProvider,
    SchemaProvider, Scope, Severity, analyze_query_with_options,
};
use banshee_syntax::Parse;

use crate::{LintSettings, SeverityLevel, Templated};

/// Results shared by CLI and editor analysis.
pub struct ConfiguredAnalysis {
    /// The resolution scope of the parsed input, in parser coordinates.
    pub scope: Arc<Scope>,
    /// Findings and fixes in the original document's coordinates.
    pub diagnostics: Vec<Diagnostic>,
}

/// Configured rules and migration history shared across a batch of documents.
///
/// Build with [`LintSettings::prepare`]. Each analysis has its own scope and
/// source map. The prepared settings can be shared across worker threads.
pub struct PreparedLint<'a> {
    settings: &'a LintSettings,
    options: AnalysisOptions,
}

impl LintSettings {
    /// Analyzes a parsed document with the configured rules and severity overrides.
    ///
    /// If the input was rendered from a template, pass its source map so
    /// diagnostics and fixes use the original coordinates.
    pub fn analyze(
        &self,
        parse: &Parse,
        provider: Option<&dyn SchemaProvider>,
        migration_columns: MigrationColumns,
        templated: Option<&Templated>,
    ) -> ConfiguredAnalysis {
        self.prepare(migration_columns)
            .analyze(parse, provider, templated)
    }

    /// Prepares a reusable analysis for documents with the same migration history.
    ///
    /// Pass `MigrationColumns::new()` for unrelated queries. For migrations
    /// use [`banshee_hir::collect_migration_columns`] in execution order.
    pub fn prepare(&self, migration_columns: MigrationColumns) -> PreparedLint<'_> {
        let mut packs = vec![
            BuiltinLintPack::Core,
            BuiltinLintPack::Jsonb,
            BuiltinLintPack::Convention,
            BuiltinLintPack::Migration,
        ];
        if self.is_rule_enabled("CP01") || self.is_rule_enabled("CP02") {
            packs.push(BuiltinLintPack::Capitalisation);
        }
        let mut options = AnalysisOptions::new().with_builtin_lint_packs(packs);
        options.rule_options = self.rule_options();
        options.migration_columns = migration_columns;
        PreparedLint {
            settings: self,
            options,
        }
    }
}

impl PreparedLint<'_> {
    /// Analyzes a document using the prepared settings. Pass the matching
    /// source map from [`crate::TemplaterSettings::parse`] for templated SQL.
    pub fn analyze(
        &self,
        parse: &Parse,
        provider: Option<&dyn SchemaProvider>,
        templated: Option<&Templated>,
    ) -> ConfiguredAnalysis {
        let schema_aware = provider.is_some();
        let mut analysis = analyze_query_with_options(
            parse,
            provider.unwrap_or(&NullSchemaProvider),
            &self.options,
        );

        analysis
            .diagnostics
            .retain_mut(|diagnostic| match diagnostic.code {
                None => schema_aware,
                Some(code) if code.is_reference() && !schema_aware => false,
                Some(code) => {
                    match self.settings.severity_for(code.as_str()) {
                        Some(SeverityLevel::Error) => diagnostic.severity = Severity::Error,
                        Some(SeverityLevel::Warning) => diagnostic.severity = Severity::Warning,
                        Some(SeverityLevel::Info) => diagnostic.severity = Severity::Info,
                        Some(SeverityLevel::Off) | None => {}
                    }
                    self.settings.is_rule_enabled(code.as_str())
                }
            });
        analysis.diagnostics.extend(
            parse
                .errors()
                .iter()
                .map(|err| Diagnostic::error(err.message.clone()).with_range(err.range)),
        );
        if let Some(templated) = templated {
            for diagnostic in &mut analysis.diagnostics {
                project_diagnostic(diagnostic, templated);
            }
        }
        ConfiguredAnalysis {
            scope: analysis.scope,
            diagnostics: analysis.diagnostics,
        }
    }
}

fn project_diagnostic(diagnostic: &mut Diagnostic, templated: &Templated) {
    diagnostic.range = diagnostic.range.map(|range| templated.map_range(range));
    for related in &mut diagnostic.related {
        related.range = related.range.map(|range| templated.map_range(range));
    }
    diagnostic.fixes.retain_mut(|fix| {
        fix.edits.iter_mut().all(|edit| {
            let Some(range) = templated.map_edit_range(edit.range) else {
                return false;
            };
            edit.range = range;
            true
        })
    });
}

#[cfg(test)]
mod tests {
    use banshee_hir::{Fix, TextEdit};
    use text_size::TextRange;

    use super::*;

    #[test]
    fn prepared_lint_shares_history_but_keeps_source_maps_per_document() {
        fn assert_shareable<T: Send + Sync>() {}
        assert_shareable::<PreparedLint<'_>>();

        let config = crate::BansheeConfig::from_toml(
            r#"
                [templater]
                style = 'colon'
                [lint]
                select = ['MG06', 'CP01']
                [lint.rules.CP01]
                severity = 'info'
            "#,
        )
        .unwrap();
        let base = banshee_parser::parse("CREATE TABLE logs (a INT, b BIGINT);");
        let first = "SELECT :long_name; select 1; ALTER TABLE logs ALTER COLUMN a TYPE BIGINT;";
        let second = "SELECT 2; select 3; ALTER TABLE logs ALTER COLUMN b TYPE INT;";
        let (a, template) = config.templater.parse(first);
        assert!(template.is_some());
        let b = banshee_parser::parse(second);
        let columns =
            banshee_hir::collect_migration_columns(&[base.syntax(), a.syntax(), b.syntax()]);
        let batch = config.lint.prepare(columns);
        for (source, parsed, map, expected) in
            [(first, &a, template.as_ref(), 1), (second, &b, None, 2)]
        {
            let result = batch.analyze(parsed, None, map);
            assert_eq!(
                result.diagnostics.len(),
                expected,
                "{:?}",
                result.diagnostics
            );
            let case = result
                .diagnostics
                .iter()
                .find(|d| d.code.is_some_and(|code| code.as_str() == "CP01"))
                .unwrap();
            assert_eq!(case.severity, Severity::Info);
            assert_eq!(
                &source[std::ops::Range::<usize>::from(case.range.unwrap())],
                "select"
            );
            if expected == 2 {
                assert!(
                    result
                        .diagnostics
                        .iter()
                        .any(|d| d.code.is_some_and(|code| code.as_str() == "MG06"))
                );
            }
        }
    }

    #[test]
    fn project_fixes_atomically_and_preserve_adjacent_placeholders() {
        let source = "select :first,:second";
        let templated = banshee_templater::render(source, crate::PlaceholderStyle::Colon);
        let comma = TextRange::new(8.into(), 9.into());
        let parameter = TextRange::new(9.into(), 10.into());
        let mut diagnostic = Diagnostic::warning("test")
            .with_range(comma)
            .with_fix(Fix::new("space", vec![TextEdit::replace(comma, ", ")]))
            .with_fix(Fix::new(
                "two edits",
                vec![
                    TextEdit::replace(comma, ", "),
                    TextEdit::replace(parameter, "2"),
                ],
            ));
        project_diagnostic(&mut diagnostic, &templated);
        assert_eq!(diagnostic.fixes.len(), 1);
        let edit = &diagnostic.fixes[0].edits[0];
        assert_eq!(diagnostic.range, Some(edit.range));
        let mut fixed = source.to_owned();
        fixed.replace_range(std::ops::Range::<usize>::from(edit.range), &edit.new_text);
        assert_eq!(fixed, "select :first, :second");
    }
}
