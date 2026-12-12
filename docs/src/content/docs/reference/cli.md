---
title: CLI reference
description: Every banshee subcommand and flag.
---

```text
banshee format [--write|--check] [files…|-]
banshee lint   [--format human|json|github|sarif] [--statistics] [--breaking] [files…|-]
banshee fix    [--diff] [--unsafe-fixes] [files…|-]
banshee parse  [--format tree|json] [files…|-]
banshee complete --offset BYTE [--limit N] [--format human|json] [file|-]
banshee rules  [--format human|json] [--group <category|prefix>]
banshee explain <CODE>
banshee init
banshee lsp
```

Inputs are files, directories (walked for `*.sql`), or stdin (`-`).

For `format`, `lint`, `fix` and `complete`, pass `--stdin-filename PATH` with
stdin to use the nearest config above the file's directory. The path may be
unsaved. It labels reports and diffs. SQL is always read from stdin and
`fix` returns edited SQL on stdout. Combining a virtual filename with file
inputs or `--write` is an error. An explicit `--config` takes precedence.
As with plain stdin, `lint.exclude-paths` only filters on-disk inputs.

## Global flags

- `--config <FILE>` — use this `banshee.toml` instead of discovery.
- `--offline` — disable PostgreSQL connections for this invocation. A matching
  cached schema can be used after expiry. Without one, analysis proceeds
  without schema information. `schema refresh` exits with code `2` in this mode.
- `--no-color` — disable colored output (also honored via `NO_COLOR`).

## Commands

- **`format`** — print formatted SQL from one input. Use `--write` to rewrite
  files in place or `--check` to check files without writing. `--check` exits
  `1` if a file needs formatting. A formatting error exits `2` before any SQL
  is printed or files are rewritten.
- **`lint`** — report findings. `--format` selects `human` / `json` / `github`
  (PR annotations) / `sarif` (code scanning). The [JSON format](/banshee/guides/offline-review/)
  emits one object per input file on a separate line. `--statistics` prints a
  per-rule count breakdown in human mode. `--breaking` raises incompatible
  changes to errors and fails on any error, including syntax errors. See
  [backward-compatible migrations](/banshee/guides/backward-compatible-migrations/).
- **`fix`** — apply capitalization fixes. `--unsafe-fixes` includes rewrites
  that can change behavior, and `--diff` previews the selected fixes.
- **`parse`** — print the concrete syntax tree (`--format tree|json`).
- **`complete`** — print suggestions for one file or stdin at a UTF-8 byte
  offset. The cursor must lie on a character boundary, including the end of
  the input. `--limit` overrides the configured maximum and accepts `0` for
  an unlimited list. [JSON output](/banshee/guides/offline-review/#complete-a-query-without-a-catalog)
  includes the context, ranked suggestions and a truncation flag.
- **`rules`** — list lint rules; `--group` filters by category or prefix.
- **`explain <CODE>`** — print a rule's rationale and a before/after example.
- **`init`** — scaffold a `banshee.toml`.
- **`lsp`** — run the language server over stdio.

## Exit codes

`0` clean · `1` findings or unformatted input · `2` error.
