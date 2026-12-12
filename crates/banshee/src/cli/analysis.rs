//! CLI analysis for `lint` and `fix` using the shared configuration pipeline.

use banshee_config::BansheeConfig;
use banshee_hir::{Diagnostic, SchemaProvider, collect_migration_columns};
use rayon::prelude::*;

use super::io::InputFile;

/// The result of analyzing one source file.
pub struct Analyzed {
    /// Lint findings and syntax errors surviving rule selection.
    pub diagnostics: Vec<Diagnostic>,
    pub has_parse_errors: bool,
}

/// Reuse the configured parses for both migration history and diagnostics.
/// Indexed parallel iterators preserve input order through both stages so
/// history, reporting and write validation all agree on file order.
pub fn map_files<T: Send>(
    inputs: &[InputFile],
    config: &BansheeConfig,
    provider: Option<&dyn SchemaProvider>,
    finish: impl Fn(&InputFile, Analyzed) -> T + Sync,
) -> Vec<T> {
    let parsed: Vec<_> = inputs
        .par_iter()
        .map(|input| config.templater.parse(&input.text))
        .collect();
    let columns = if config.lint.is_rule_enabled("MG06") {
        let roots: Vec<_> = parsed.iter().map(|(parse, _)| parse.syntax()).collect();
        collect_migration_columns(&roots)
    } else {
        Default::default()
    };
    let prepared = config.lint.prepare(columns);
    inputs
        .par_iter()
        .zip(parsed.into_par_iter())
        .map(|(input, (parse, templated))| {
            let analysis = prepared.analyze(&parse, provider, templated.as_ref());
            finish(
                input,
                Analyzed {
                    diagnostics: analysis.diagnostics,
                    has_parse_errors: !parse.errors().is_empty(),
                },
            )
        })
        .collect()
}
