#![cfg(feature = "cli")]

use std::io::Write;
use std::process::{Command, Output, Stdio};

fn run(dir: &tempfile::TempDir, args: &[&str], sql: &str) -> anyhow::Result<Output> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_banshee"))
        .current_dir(dir.path())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(sql.as_bytes())?;
    Ok(child.wait_with_output()?)
}

fn project() -> anyhow::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    std::fs::write(
        dir.path().join("banshee.toml"),
        "[lint]\nexclude = ['CP01']\n",
    )?;
    let subdir = dir.path().join("nested project");
    std::fs::create_dir(&subdir)?;
    std::fs::write(
        subdir.join("banshee.toml"),
        "[lint]\nselect = ['CP01']\n[completion]\nmax-items = 1\n",
    )?;
    Ok(dir)
}

#[test]
fn unsaved_file_uses_nearest_policy_unless_overridden() -> anyhow::Result<()> {
    let dir = project()?;
    let filename = "nested project/new directory/query.sql";
    let args = [
        "lint",
        "--format",
        "json",
        "--stdin-filename",
        filename,
        "-",
    ];
    let output = run(&dir, &args, "select 1;")?;
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let result: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(result["file"], filename);
    assert_eq!(result["diagnostics"][0]["code"], "CP01");

    let overridden = run(
        &dir,
        &[&args[..], &["--config", "banshee.toml"]].concat(),
        "select 1;",
    )?;
    assert!(overridden.status.success(), "{overridden:?}");

    let complete = run(
        &dir,
        &[
            "complete",
            "--format",
            "json",
            "--offset",
            "7",
            "--stdin-filename",
            filename,
        ],
        "SELECT ",
    )?;
    assert!(complete.status.success(), "{complete:?}");
    let result: serde_json::Value = serde_json::from_slice(&complete.stdout)?;
    assert_eq!(result["file"], filename);
    assert_eq!(result["items"].as_array().unwrap().len(), 1);
    assert_eq!(result["is_incomplete"], true);
    assert!(!dir.path().join("nested project/new directory").exists());
    Ok(())
}

#[test]
fn stdin_fixes_never_open_or_write_the_reported_path() -> anyhow::Result<()> {
    let dir = project()?;
    let filename = "nested project/query.sql";
    let original = "SELECT 'saved';";
    let path = dir.path().join(filename);
    std::fs::write(&path, original)?;
    let output = run(&dir, &["fix", "--stdin-filename", filename], "select 1;")?;
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"SELECT 1;");

    let diff = run(
        &dir,
        &["fix", "--diff", "--stdin-filename", filename, "-"],
        "select 1;",
    )?;
    assert_eq!(diff.status.code(), Some(1), "{diff:?}");
    assert!(String::from_utf8(diff.stdout)?.contains(filename));

    for args in [
        vec!["fix", "--write", "--stdin-filename", filename],
        vec!["fix", "--stdin-filename", filename, filename],
        vec!["lint", "--stdin-filename", filename, filename],
        vec![
            "complete",
            "--offset",
            "0",
            "--stdin-filename",
            filename,
            filename,
        ],
    ] {
        let output = run(&dir, &args, "")?;
        assert_eq!(output.status.code(), Some(2), "{args:?} {output:?}");
        assert!(String::from_utf8(output.stderr)?.contains("--stdin-filename"));
    }
    assert_eq!(std::fs::read_to_string(path)?, original);
    Ok(())
}

#[test]
fn github_annotations_keep_unusual_file_names_in_one_property() -> anyhow::Result<()> {
    let dir = project()?;
    let filename = "nested project/draft,50%:a.sql";
    let output = run(
        &dir,
        &["lint", "--format", "github", "--stdin-filename", filename],
        "select 1;",
    )?;
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let annotation = String::from_utf8(output.stdout)?;
    assert!(
        annotation.contains("file=nested project/draft%2C50%25%3Aa.sql,line=1,col=1::CP01"),
        "{annotation}"
    );
    Ok(())
}

#[test]
fn parse_json_round_trips_control_characters_as_one_line() -> anyhow::Result<()> {
    let dir = project()?;
    let literal = "'🐘\u{01}\u{08}\u{0c}\u{1f}\\\"\t\r\n'";
    let sql = format!("SELECT {literal};");
    let output = run(&dir, &["parse", "--format", "json", "-"], &sql)?;
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout.iter().filter(|&&b| b == b'\n').count(), 1);
    let tree: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let mut nodes = vec![&tree];
    while let Some(node) = nodes.pop() {
        if node["text"] == literal {
            assert_eq!(node["start"], 7);
            assert_eq!(node["end"], 7 + literal.len());
            return Ok(());
        }
        if let Some(children) = node["children"].as_array() {
            nodes.extend(children);
        }
    }
    anyhow::bail!("missing SQL literal in parse tree")
}
