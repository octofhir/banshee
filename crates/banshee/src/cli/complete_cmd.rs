//! `banshee complete` — human and machine-readable completions at a cursor.

use std::path::PathBuf;

use anyhow::{Result, bail};
use banshee_completion::{CompletionRequest, CompletionResult};
use clap::{Args, ValueEnum};
use serde::Serialize;
use text_size::TextSize;

use super::io;
use super::{Cli, exit};

#[derive(Args, Debug)]
pub struct CompleteArgs {
    /// File to complete in. Use `-` or omit to read stdin.
    path: Option<PathBuf>,

    /// Use this file's location for config discovery and diagnostics with stdin.
    #[arg(long, value_name = "PATH")]
    stdin_filename: Option<PathBuf>,

    /// Output format.
    #[arg(long, value_enum, default_value_t = CompleteFormat::Human)]
    format: CompleteFormat,

    /// Byte offset of the cursor.
    #[arg(long)]
    offset: u32,

    /// Override completion.max-items (0 = unlimited).
    #[arg(long)]
    limit: Option<usize>,
}

#[derive(ValueEnum, Clone, Copy, Debug)]
enum CompleteFormat {
    Human,
    Json,
}

#[derive(Serialize)]
struct Report<'a> {
    file: &'a str,
    offset: u32,
    #[serde(flatten)]
    result: &'a CompletionResult,
}

pub fn run(args: &CompleteArgs, cli: &Cli) -> Result<u8> {
    let paths = args.path.as_slice();
    if !io::reads_stdin(paths) && args.path.as_ref().is_some_and(|p| p.is_dir()) {
        bail!("complete expects a single file or stdin");
    }
    let (config, inputs) = io::configured_inputs(cli, paths, args.stdin_filename.as_deref())?;
    let [input] = inputs.as_slice() else {
        bail!("complete expects a single file or stdin");
    };
    if !input.text.is_char_boundary(args.offset as usize) {
        bail!(
            "offset {} must be a UTF-8 character boundary in 0..={}",
            args.offset,
            input.text.len()
        );
    }

    let provider = super::schema::resolve(&config, cli.offline)?;

    let templated = config.templater.render(&input.text);
    let offset = TextSize::from(args.offset);
    let (source, offset) = templated
        .as_ref()
        .map_or((input.text.as_str(), offset), |t| {
            (t.text(), t.rendered_offset(offset))
        });
    let settings = &config.completion;
    let mut request = CompletionRequest::new(source, offset)
        .with_keywords(settings.keywords)
        .with_functions(settings.functions)
        .with_limit(args.limit.unwrap_or(settings.max_items));
    if let Some(p) = &provider {
        request = request.with_schema_provider(p).with_function_provider(p);
    }
    let result = banshee_completion::complete(request);

    if matches!(args.format, CompleteFormat::Json) {
        let report = Report {
            file: &input.label,
            offset: args.offset,
            result: &result,
        };
        println!("{}", serde_json::to_string(&report)?);
        return Ok(exit::OK);
    }

    if result.items.is_empty() {
        println!("(no completions at offset {})", args.offset);
        return Ok(exit::OK);
    }

    for item in result.items {
        let detail = item.detail.as_deref().unwrap_or("");
        println!("{:<24} {:?}  {}", item.label, item.kind, detail);
    }
    Ok(exit::OK)
}
