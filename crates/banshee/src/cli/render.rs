//! Diagnostic rendering for human and SARIF output.
//!
//! Uses `annotate-snippets` (the renderer the Rust compiler itself uses) to
//! print each finding with a `severity[CODE]:` header, the offending source
//! line, and a caret underline.

use std::io::IsTerminal;

use annotate_snippets::{AnnotationKind, Group, Level, Renderer, Snippet};
use banshee_hir::{Diagnostic, Severity};

use serde_json::{Value, json};
use text_size::TextRange;

use super::io::InputFile;
use super::rules_cmd;

fn level_of<'a>(severity: Severity) -> Level<'a> {
    match severity {
        Severity::Error => Level::ERROR,
        Severity::Warning => Level::WARNING,
        Severity::Info => Level::INFO,
        Severity::Hint => Level::NOTE,
        _ => Level::WARNING,
    }
}

/// Whether colored output should be used: a TTY, `NO_COLOR` unset, and not
/// explicitly disabled by the caller.
pub fn use_color(force_no_color: bool) -> bool {
    if force_no_color || std::env::var_os("NO_COLOR").is_some() {
        return false;
    }
    std::io::stdout().is_terminal()
}

/// Renders all diagnostics for one source file as a single string.
#[must_use]
pub fn render(origin: &str, source: &str, diagnostics: &[Diagnostic], color: bool) -> String {
    let renderer = if color {
        Renderer::styled()
    } else {
        Renderer::plain()
    };

    let mut out = String::new();
    for diag in diagnostics {
        let level = level_of(diag.severity);
        let (start, end) = diag
            .range
            .map(|r| (u32::from(r.start()) as usize, u32::from(r.end()) as usize))
            .unwrap_or((0, 0));
        // Clamp to the source bounds so a stale range never panics the renderer.
        let start = start.min(source.len());
        let end = end.min(source.len()).max(start);

        // Primary span carries no label: the message is already on the title
        // line, so repeating it under the caret is noise. Secondary (related)
        // spans below DO carry labels, since they add new information.
        let mut snippet = Snippet::source(source)
            .path(origin)
            .fold(true)
            .annotation(AnnotationKind::Primary.span(start..end));

        // Render related info that points into the same source as secondary
        // caret spans (rustc-style "note: ... defined here"). Related entries
        // without a range fall through to a footer below.
        for rel in &diag.related {
            if let Some(r) = rel.range {
                let rs = (u32::from(r.start()) as usize).min(source.len());
                let re = (u32::from(r.end()) as usize).min(source.len()).max(rs);
                snippet =
                    snippet.annotation(AnnotationKind::Context.span(rs..re).label(&rel.message));
            }
        }

        let mut title = level.primary_title(diag.message.as_str());
        if let Some(code) = diag.code {
            title = title.id(code.as_str());
        }
        let mut message = title.element(snippet);

        if let Some(help) = &diag.help {
            message = message.element(Level::HELP.message(help.as_str()));
        }

        // Related info without a span becomes a plain note line.
        for rel in diag.related.iter().filter(|rel| rel.range.is_none()) {
            message = message.element(Level::NOTE.message(rel.message.as_str()));
        }

        let fix_text;
        if let Some(fix) = diag.fixes.first() {
            let preview = if banshee_config::fixes::is_safe_fix(diag.code) {
                "banshee fix --diff"
            } else {
                "banshee fix --diff --unsafe-fixes"
            };
            fix_text = format!("{} — preview with `{preview}`", fix.title);
            message = message.element(Level::NOTE.message(fix_text.as_str()));
        }

        out.push_str(&renderer.render(&[message]).to_string());
        out.push('\n');
    }

    // rustc-style trailer: list each distinct rule code once and point at
    // `banshee explain` for the first, instead of repeating a hint per finding.
    let mut codes: Vec<&'static str> = Vec::new();
    for diag in diagnostics {
        if let Some(code) = diag.code {
            let code = code.as_str();
            if !codes.contains(&code) {
                codes.push(code);
            }
        }
    }
    if let Some(first) = codes.first() {
        let summary = format!(
            "Some lints have detailed explanations: {}.\nFor more information, try `banshee explain {}`.",
            codes.join(", "),
            first
        );
        let report = [Group::with_title(Level::NOTE.primary_title(&summary))];
        out.push_str(&renderer.render(&report).to_string());
        out.push('\n');
    }

    out
}

/// Renders all findings as a single SARIF 2.1.0 document.
pub fn render_sarif(files: &[(&InputFile, Vec<Diagnostic>)]) -> String {
    let rules: Vec<_> = rules_cmd::RULES
        .iter()
        .map(|r| json!({"id": r.code, "shortDescription": {"text": r.summary}}))
        .collect();

    let mut results = Vec::new();
    for (input, diags) in files {
        let position = input.positions();
        let location = |range: TextRange| {
            let (sl, sc) = position(u32::from(range.start()));
            let (el, ec) = position(u32::from(range.end()));
            json!({
                "artifactLocation": {"uri": input.label},
                "region": {"startLine": sl, "startColumn": sc, "endLine": el, "endColumn": ec},
            })
        };
        for d in diags {
            let level = match d.severity {
                Severity::Error => "error",
                Severity::Info | Severity::Hint => "note",
                _ => "warning",
            };
            let text = match &d.help {
                Some(h) => format!("{} (help: {h})", d.message),
                None => d.message.clone(),
            };
            let related: Vec<_> = d
                .related
                .iter()
                .filter_map(|info| {
                    Some(json!({
                        "physicalLocation": location(info.range?),
                        "message": {"text": info.message},
                    }))
                })
                .collect();
            let mut result = json!({
                "ruleId": d.code.map(|c| c.as_str()).unwrap_or("syntax"),
                "level": level,
                "message": {"text": text},
                "locations": [{"physicalLocation": location(d.range.unwrap_or_default())}],
            });
            if !related.is_empty() {
                result["relatedLocations"] = Value::Array(related);
            }
            results.push(result);
        }
    }

    json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [{
            "tool": {"driver": {"name": "banshee", "rules": rules}},
            "columnKind": "unicodeCodePoints",
            "results": results,
        }],
    })
    .to_string()
}
