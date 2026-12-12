//! `banshee parse` — dump the concrete syntax tree for debugging.

use std::io::Write;
use std::path::PathBuf;

use anyhow::Result;
use banshee_syntax::{NodeOrToken, SyntaxNode};
use clap::{Args, ValueEnum};

use super::io::gather_inputs;
use super::{Cli, exit};

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeFormat {
    /// Indented, human-readable tree (the parser's debug form).
    Tree,
    /// Nested JSON of nodes and tokens.
    Json,
}

#[derive(Args, Debug)]
pub struct ParseArgs {
    /// Files to parse. Use `-` or omit to read stdin.
    paths: Vec<PathBuf>,

    /// Output format.
    #[arg(long, value_enum, default_value_t = TreeFormat::Tree)]
    format: TreeFormat,
}

pub fn run(args: &ParseArgs, _cli: &Cli) -> Result<u8> {
    let inputs = gather_inputs(&args.paths)?;

    let mut had_errors = false;
    for input in &inputs {
        let parse = banshee_parser::parse(&input.text);
        let root = parse.syntax();

        match args.format {
            TreeFormat::Tree => print!("{root:#?}"),
            TreeFormat::Json => {
                let mut out = std::io::BufWriter::new(std::io::stdout().lock());
                write_node_json(&root, &mut out)?;
                writeln!(out)?;
                out.flush()?;
            }
        }

        let position = input.positions();
        for err in parse.errors() {
            had_errors = true;
            let (line, col) = position(u32::from(err.range.start()));
            eprintln!(
                "{}:{}:{}: parse error: {}",
                input.label, line, col, err.message
            );
        }
    }

    Ok(if had_errors { exit::FINDINGS } else { exit::OK })
}

fn begin_node(node: &SyntaxNode, out: &mut impl Write) -> Result<()> {
    let range = node.text_range();
    write!(
        out,
        r#"{{"kind":"{:?}","start":{},"end":{},"children":["#,
        node.kind(),
        u32::from(range.start()),
        u32::from(range.end()),
    )?;
    Ok(())
}

/// Stream the tree in source order. An explicit stack keeps deeply nested
/// expressions off the call stack and avoids buffering a second full document.
fn write_node_json(root: &SyntaxNode, out: &mut impl Write) -> Result<()> {
    begin_node(root, out)?;
    let mut stack = vec![root.children_with_tokens().enumerate()];
    while let Some(children) = stack.last_mut() {
        let Some((index, child)) = children.next() else {
            out.write_all(b"]}")?;
            stack.pop();
            continue;
        };
        if index != 0 {
            out.write_all(b",")?;
        }
        match child {
            NodeOrToken::Node(node) => {
                begin_node(node, out)?;
                stack.push(node.children_with_tokens().enumerate());
            }
            NodeOrToken::Token(token) => {
                let range = token.text_range();
                write!(
                    out,
                    r#"{{"kind":"{:?}","start":{},"end":{},"text":"#,
                    token.kind(),
                    u32::from(range.start()),
                    u32::from(range.end()),
                )?;
                serde_json::to_writer(&mut *out, token.text())?;
                out.write_all(b"}")?;
            }
        }
    }
    Ok(())
}
