# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); this project tracks
the latest stable Rust toolchain.

## Unreleased

- Parse PostgreSQL string functions with `POSITION(needle IN haystack)`,
  `SUBSTRING(value FOR length [FROM start])` and comma-separated arguments
  to `TRIM` and `OVERLAY`.

- Accept quantified operators such as `name ILIKE ANY (patterns)`,
  `name NOT LIKE ALL (SELECT pattern FROM filters)` and `payload @> SOME (filters)`.

- Parse `AT LOCAL` time zone conversions, including chains with `AT TIME ZONE`,
  and preserve PostgreSQL precedence in all three formatter presets.

- Recognize typed literals with integer precision, length and scale, including
  `timestamp(3) with time zone '2025-01-01 00:00+01'` and `numeric(10, 2) '12.35'`.
  This prevents spurious CTE diagnostics on timestamp literals.

- Parse PostgreSQL `IS [NOT] DOCUMENT` and `IS [NOT] NORMALIZED`, including
  the optional NFC, NFD, NFKC and NFKD forms. Embedded consumers can detect
  these predicates with `IsExpr::is_document()` and `IsExpr::is_normalized()`.

- Parse `BETWEEN SYMMETRIC` and `BETWEEN ASYMMETRIC`, expose
  `BetweenExpr::is_symmetric()` and retain the original range modifiers in
  both formatter styles.
- Parse PostgreSQL SQL/JSON predicates such as `payload IS NOT JSON OBJECT
  WITH UNIQUE KEYS` and expose `IsExpr::is_json()` for embedded consumers.

## 0.2.11 — 2026-12-13

- Complete JSONB keys in extraction functions, JSONPath expressions, CTEs,
  derived tables and RETURNING projections using the active query scope.
- Expose ranked completion results with optional Serde support and share
  indexed source coordinates across the CLI, LSP and embedded libraries.
- Track transaction boundaries, lock timing and earlier DDL when checking
  migrations. Reuse parsed statements and migration history in batch linting.
- Include related source locations in diagnostics and fix policy in lint JSON.
- Support offline sessions and virtual SQL paths for unsaved buffers.
  Preserve control characters when streaming parse trees as JSON.

## 0.2.10 — 2026-11-18

- Reject incomplete expressions in required clauses before formatting or
  reporting a successful `format --check`.
- Match PostgreSQL expression binding for unary signs, symbolic operators,
  and predicates.
- Warn about `UPDATE` and `DELETE` with literal always-true filters.
- Support PostgreSQL numeric literals with base prefixes, digit separators,
  and trailing decimal points. Reject malformed numbers and positional
  parameters.
- Parse PostgreSQL symbolic operators, qualified `OPERATOR(...)` references,
  and `ORDER BY ... USING`.
- Preserve Unicode strings and identifiers with an explicit `UESCAPE` clause.
- Use one input for stdout formatting. Batch formatting uses `--write` or
  `--check`.
- Add `format --stdin-filename` for editor buffers that need file-relative
  configuration and diagnostics.
- Limit editor range formatting to the top-level statements touched by the
  selection and validate the resulting document before returning edits.
- Format valid selected statements in editor buffers with syntax errors in
  neighbouring statements when their boundaries are clear.
- Reuse each open document's parse when formatting the file or a selection.
  For templated documents, parse the original text on demand to distinguish
  native SQL operators from placeholders.
- Embed the language server in a Rust host through a per-client session with
  URI-based settings and host-provided schema data.
- Accept incremental LSP document changes, including ordered batches of UTF-16
  ranges, and recover unsynchronized documents from a full text snapshot.
- Preserve hand-formatted statements with `-- fmt: off`, `-- fmt: on`, and
  `-- fmt: skip` in CLI and editor formatting.
- Format SQL with configured placeholders in the CLI and editor while preserving
  parameter spelling and original document offsets.
- Reject missing SELECT expressions and statement separators, and parse
  `BEGIN ATOMIC` blocks inside their SQL function or procedure.
- Preserve lint suppression lines through formatting, including when removing
  ordinary comments.
- Prefer native SQL consistently across formatting, linting, and fixes.
  Distinguish bare question-mark parameters from PostgreSQL operators by
  expression position.
- Run `format --check` when the GitHub Action is configured for formatting.
- Preserve the spelling of function names and call-like forms such as
  `array(...)` across formatter presets and capitalization fixes.
- Apply capitalization fixes by default. Require `fix --unsafe-fixes` to
  include structural rewrites. Apply each fix as a unit and validate the
  resulting SQL before writing the batch.
- Reuse document syntax and line positions across LSP requests. Publish
  diagnostics with their document version and clear them when the file closes.
- Fix LSP highlighting for Unicode and multiline SQL tokens, and preserve
  formatting edits that touch CRLF line endings.
- Use the same built-in catalog for function completion and offline signature
  help. Track the active argument inside nested calls and conditional
  expressions, and respect schema-qualified function names.
- Use the configured placeholder style and lint settings in the language
  server. Map diagnostics, quick fixes, and highlights to the original SQL.
- Respect PostgreSQL quotes and comments when finding placeholders, and
  preserve adjacent placeholders when mapping edits back to the source.
- Cache PostgreSQL function arguments and overloads and show them in editor
  signature help, including for functions used in `FROM`. Refresh the schema
  cache to load the new metadata.
- Validate editor quick fixes with the same SQL and placeholder checks as the
  CLI. Use document revisions for supported clients and validate deferred
  edits when the editor requests them.
- Discover the nearest `banshee.toml` and its schema cache for each local
  document in the language server. An explicit `--config` applies to the
  entire session.
- Honor completion settings in the CLI and editor, rank candidates before
  applying the item limit, and report incomplete lists to LSP clients.
- Suggest tables after a schema qualifier in a `FROM` clause, including
  quoted schemas.
- Keep leading-comma layouts stable around subscripts and JSON access.
  Check repeated formatting and PostgreSQL parse trees across separator,
  comment, and line-ending variations.

## 0.2.9 — 2026-11-18

- Guard formatter output for all three presets. Preserve SQL tokens, comments,
  statement separators and the contents of literals. Use conservative layout
  when a preset's printer cannot preserve the input.
- Report formatting errors before the CLI emits output or rewrites any file.
  Library callers can use `try_format` to handle these errors.
- Compare original and formatted SQL against PostgreSQL in regression tests.

## 0.2.8 — 2026-11-04

- Known issue: formatting in this release can change query meaning or produce
  invalid PostgreSQL while reporting success. See [issue #1](https://github.com/octofhir/banshee/issues/1).

- Resolve column references of an enclosing query inside a correlated subquery
  (`EXISTS (SELECT 1 FROM t WHERE t.code = outer.code)`): the HIR scope of a
  subquery now chains to the scopes of the statements around it, so the outer
  alias is no longer reported as an unknown table (RF01).

## 0.2.7 — 2026-11-04

- Add a parser-only library configuration with `default-features = false`;
  retain default CLI installation and make `db` include its CLI requirements.
- Keep CLI-dependent examples and benchmarks behind the CLI feature, and remove
  the schema crate's unused direct Tokio dependency.
- Update private keyword generation, terminal diagnostics, LSP transport/types,
  directory lookup and benchmark dependencies to current stable versions.
- Retain the public CST and SQLx type versions for patch compatibility.

## [0.2.6] - 2026-11-03

### Fixed

- **Typed literals.** `DATE '2024-01-01'`, `timestamp with time zone '…'`,
  `INTERVAL '1' DAY TO HOUR`, `double precision '1.5'` and PostgreSQL's
  `name 'string'` form parse, as a cast of the string to the type (a
  `CAST_EXPR` whose first child is the `TYPE_NAME`); both formatters keep the
  type before the string.
- **Multi-word type names when formatting.** `timestamp with time zone`,
  `double precision`, `timestamp(3) with time zone` keep their spaces (they
  were printed run together, e.g. `TIMESTAMPWITH TIMEZONE`).

## [0.2.5] - 2026-11-01

### Fixed

- **Column definition lists in FROM.** `jsonb_to_recordset(x) AS t(a int, b text)`
  and `json_to_record(x) AS (a int)` parse: a column alias of a function in
  FROM may carry a type, as PostgreSQL allows for functions returning `record`.

## [0.2.4] - 2026-10-23

### Fixed

- **Completion at the end of the text.** With the cursor at the end of the
  document (the usual case while typing), completion now resolves the clause
  being written instead of falling back to bare keywords:
  - columns after `WHERE `, `WHERE na`, `ORDER BY ` and `UPDATE t SET `;
  - tables after `UPDATE ` and `INSERT INTO `;
  - columns of the `FROM` tables in a select list typed before `FROM`.

## [0.2.3] - 2026-06-16

### Fixed

- **No more panic on multi-byte SQL.** `lint`/`parse` no longer panic when an
  error snippet is truncated mid-character (e.g. Cyrillic string literals);
  truncation now snaps to a UTF-8 char boundary.

### Added

- **Wider PostgreSQL grammar coverage**, verified against `libpg_query`:
  - Unreserved keywords usable as identifiers (PostgreSQL's `ColId`), so
    `type`, `value`, `source`, etc. can name columns and objects.
  - `REPLACE(...)` and the niladic special functions `CURRENT_DATE`,
    `CURRENT_TIME`, `CURRENT_TIMESTAMP`, `CURRENT_USER`, `SESSION_USER`,
    `LOCALTIME`, `LOCALTIMESTAMP` (with optional precision) as expressions.
  - `INSERT … OVERRIDING { SYSTEM | USER } VALUE`.
  - `ALTER TYPE … ADD VALUE / RENAME / OWNER`.
  - `UNIQUE NULLS [NOT] DISTINCT` in table and column constraints.

### Changed

- **Capitalisation lints (CP01/CP02) are role-aware.** Contextual keywords that
  banshee lexes as identifiers (`EACH`, `BEFORE`, `EXECUTE`, `ENUM`, `VALUE`, …)
  are no longer mis-flagged as identifiers, and keyword-spelled identifiers used
  as qualified-name components (e.g. `table.type`) are no longer flagged as
  keywords. Backed by the full PostgreSQL keyword list.

## [0.2.2] - 2026-06-15

### Changed

- **Fewer false positives in the breaking gate.** `lint --breaking` no longer
  flags: `ADD COLUMN NOT NULL` on a table created in the same migration or on a
  `GENERATED` column (identity/stored) — MG04; `DROP COLUMN`/`DROP TABLE` of an
  object created in the same migration (e.g. temp scaffolding) — MG05/MG16;
  `RENAME CONSTRAINT`, which is not visible to clients — MG07.
- **Schema-aware MG06.** `ALTER COLUMN … TYPE` now reads the column's type
  history across the whole migration set (`collect_migration_columns`) and skips
  provable safe widenings (`int → bigint`, `real → double precision`,
  `varchar(n) → text`/`varchar(m≥n)`). Narrowings and unprovable changes are
  still flagged; a column retyped more than once is always flagged. Wired into
  `lint`/`fix` via `AnalysisOptions::migration_columns`.

## [0.2.1] - 2026-06-15

### Added

- **Migration pack completed to full squawk parity** (MG25–MG30): MG25 `REINDEX`
  without `CONCURRENTLY`, MG26 `VACUUM FULL`/`CLUSTER` table rewrite (prefer an
  online repack), MG27 lock-taking migration without a `statement_timeout`/
  `lock_timeout`, MG28 `CREATE DOMAIN` with a constraint, MG29 `ALTER DOMAIN ADD
  CONSTRAINT`, MG30 `DETACH PARTITION` without `CONCURRENTLY` — 30 migration
  codes. Adds `REINDEX`, `CLUSTER`, `CREATE DOMAIN`, and `ALTER DOMAIN` parsing
  (the non-reserved words stay usable as identifiers).

## [0.2.0] - 2026-06-15

### Added

- **Inline suppression** (`banshee_hir`): `-- noqa` comments suppress diagnostics
  per line or across `disable=`/`enable=` ranges (codes, alphabetic group
  prefixes, or `all`); applied in the engine so the CLI and LSP both honour it.
- **Lint rules**: AL01/AL02 (explicit `AS` aliasing, fixable), AM03 (consistent
  `ORDER BY` directions), CV08 (prefer `LEFT JOIN`), CV10 (`LIKE` without a
  wildcard, fixable), ST07 (avoid `NATURAL JOIN`), ST08 (`DISTINCT ON` without
  `ORDER BY`), SF03 (`INSERT` without a column list), RF06 (unnecessary
  identifier quotes, fixable), AL04 (duplicate table alias), AL08 (duplicate
  column alias), AM01 (`DISTINCT` redundant with `GROUP BY`), CV04
  (`count(1)`/`count(0)` → `count(*)`, fixable), AM07 (set-operation branch
  column-count mismatch), CV11 (inconsistent `::`/`CAST` style), CV09
  (configurable blocked words) — 34 lint codes total.
- **Configurable rules**: per-rule options in `banshee.toml` (`[lint.rules.<CODE>]`)
  now reach the engine. `CV04` takes `prefer = star|1|0`, `CV11` takes
  `prefer = consistent|shorthand|functional`, `CV09` takes a `blocked` word
  list, `CP01`/`CP02` take `policy = upper|lower`, and `AM02` takes
  `prefer = all|distinct`.
- **Lint rule** CV13: `IN` with a single value is equivalent to `=` (fixable) —
  35 lint codes total.
- **Migration-safety lint pack** (`MG`, squawk-class): MG01 `CREATE INDEX`
  without `CONCURRENTLY` (fixable), MG02 `ADD CONSTRAINT` (FK/CHECK) without
  `NOT VALID` (fixable), MG03 `ADD COLUMN` with a volatile `DEFAULT`, MG04
  `ADD COLUMN NOT NULL` without a `DEFAULT`, MG05 `DROP COLUMN`, MG06
  `ALTER COLUMN … TYPE`, MG07 `RENAME`, MG08 `TRUNCATE … CASCADE`, MG09 prefer
  `text` over `char(n)`/`varchar(n)` (fixable), MG10 prefer `timestamptz` over
  `timestamp` (fixable), MG11 prefer `bigint` for primary keys, MG12
  `DROP INDEX` without `CONCURRENTLY` (fixable), MG13 `ADD PRIMARY KEY`/`UNIQUE`
  built under a lock, MG14 `ALTER COLUMN … SET NOT NULL`, MG15 prefer
  `GENERATED … AS IDENTITY` over `serial`, MG16 `DROP TABLE`. MG01/MG12 are
  suppressed inside an explicit transaction block, where `CONCURRENTLY` is not
  valid.
- **Full squawk parity** in the migration pack: MG17 `ALTER COLUMN … DROP
  NOT NULL`, MG18 `DROP DATABASE`, MG19 `CREATE INDEX CONCURRENTLY` inside a
  transaction, MG20 uncommitted transaction, MG21 transaction nesting, MG22
  non-idempotent statement (missing `IF [NOT] EXISTS`), MG23 unqualified
  `CREATE TABLE` name, MG24 over-long identifier — 24 migration codes.
- **Backward-incompatibility gate**: `banshee lint --breaking <path>` lints a
  whole migrations directory with the full rule set but fails only on
  backward-incompatible changes (MG04/MG05/MG06/MG07/MG08/MG16/MG17/MG18, raised
  to errors); all other findings stay advisory, so one run both reports the pack
  and gates the merge. The run fails on any error-severity finding, so rules
  promoted to `error` in config gate alongside it. Legacy files are skipped with
  the new `[lint] exclude-paths` glob list.
- **DDL typed AST and analysis** (`banshee_syntax`, `banshee_hir`): typed accessors
  for the DDL and command statements; analysis resolves tables and columns
  defined by `CREATE TABLE`/`CREATE VIEW` in the same source and no longer
  reports a migration's own DDL targets as missing.
- **CLI**: `banshee rules` gains `--format json` and `--group <category|prefix>`;
  `banshee lint` gains `--statistics` (per-rule count breakdown).
- **Placeholder templating** (`banshee_templater`): substitute `:name`, `?` and
  `%(name)s` placeholders (configurable via `[templater] style`) so app SQL
  parses and lints; diagnostics map back to the source and fixes that would
  edit a placeholder are dropped. Native `$1`/`$name` and placeholders in
  strings/comments are left untouched.
- **Rule registry** (`banshee_hir`): a `Rule` trait with a `builtin_rules()`
  registry replaces hardcoded dispatch; diagnostics are emitted in source order.
- **Declarative rule fixtures**: `tests/rule_cases/*.yaml` drive pass/fail/fix
  assertions per rule code.
- **Distribution**: rolling pre-release of the `banshee` binary (built with the
  `db` feature) for Linux/macOS/Windows on every push to `main`.

- **Configuration** (`banshee_config`): unified `banshee.toml` schema covering the
  formatter, linter, completion and database connection, with walk-up
  discovery and an env-var-based connection string.
- **Lint engine** (`banshee_hir`): 16 rules across aliasing (AL03, AL05),
  ambiguity (AM02, AM04, AM05, AM09), structure (ST01, ST03, ST05), safety
  (SF01, SF02), JSONB (JB01), convention (CV01, CV05, CV06), capitalisation
  (CP01, CP02) and references (RF01, RF02, RF03). Nine are auto-fixable.
  Diagnostics carry a typed `RuleCode`, an optional `help` line, and fixes.
- **Schema introspection** (`banshee_schema`): live Postgres introspection behind
  the `db` feature (tables, columns, primary keys, functions, and sampled JSONB
  column shapes), cached to `.banshee/schema-cache.json`; a sync, serde-only
  provider reads the cache without async dependencies.
- **Language server** (`banshee_lsp`): diagnostics with quick-fix code actions,
  completion (including JSONB key completion), hover, document & range
  formatting, document symbols, semantic tokens, and signature help.
- **CLI** (`banshee`): `format`, `lint`, `fix`, `parse`, `rules`, `explain`,
  `complete`, `schema`, `init`, and `lsp` subcommands. rustc-style diagnostic
  rendering with "did you mean?" hints; `--format human|json|github|sarif`;
  `NO_COLOR`/`--no-color`, `--quiet`, and parallel multi-file processing.
- **Editor**: a local VS Code extension under `editors/code` that runs
  `banshee lsp`.
- **CI**: GitHub Actions running fmt, clippy (`-D warnings`) and the test suite,
  plus a `db`-feature job.

### Fixed

- Parser no longer panics on the `!=` operator (a `NE` static-text mismatch).
- pgFormatter engine preserved parentheses (`count(*)`) and implicit-alias
  spacing (`users a`).
- Reference checks (RF\*) are suppressed without a live schema, so offline
  linting produces no false positives.
