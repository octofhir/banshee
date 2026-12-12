---
title: Offline SQL review for coding agents
description: Get migration diagnostics and completion from local SQL files over the CLI or LSP.
sidebar:
  order: 8
---

A coding agent can check generated SQL before proposing a migration. Start in a
workspace without a database configuration or schema cache. Use the CLI for
one-off reviews and LSP for completions as the query changes. No SQL is
executed in these examples.

## Review a proposed migration

```sh
printf '%s\n' 'select 1; CREATE INDEX idx ON users(id);' | banshee lint --format json -
```

Read stdout one JSON object per line, including files with no findings. Each
object contains `file` and `diagnostics`. Use the following fields to review each finding.

| Field | How to use it |
| --- | --- |
| `code`, `severity`, `message`, `help` | Show the finding and optional guidance. Syntax errors can have a null code. |
| `line`, `col` | Display a one-based location. Columns count Unicode scalar values. |
| `byte_range` | Highlight the half-open UTF-8 span `[start, end)` in the original input. A null range means no source span. |
| `fixable`, `fix` | If a fix exists, `fix.title` describes the first candidate and `fix.requires_unsafe_fixes` says whether it requires explicit opt-in. Otherwise `fix` is null. |

In this example, `CP01` proposes uppercasing `select`. `MG01` proposes adding
`CONCURRENTLY`, which changes how the index is built and cannot run inside a
transaction block. Run the two previews against the same directory to see how
the opt-in changes the proposed edits. Both leave files untouched.

```sh
banshee fix --diff migrations/
banshee fix --diff --unsafe-fixes migrations/
```

Keep the second preview for human review. A diagnostic span is **not an edit**.
Whole-file validation, parse errors and conflicting edits can prevent a candidate
from being applied. Re-run the linter after editing.

Use `banshee lint --breaking --format json migrations/` to gate on errors and
still get advisory findings. Read the report even when the exit code is zero.
In both modes `1` means findings blocked the check and `2` means the tool failed.
[Migration policy](/banshee/guides/backward-compatible-migrations/)

## Review work after a lock

```sql
BEGIN;
ALTER TABLE users ADD COLUMN photo bytea;
SELECT count(*) FROM logs;
COMMIT;
```

[MG31](/banshee/rules/mg31/) highlights the `SELECT` because the earlier
`ALTER TABLE` can keep other sessions from reading or writing `users` while the
count runs. If the count is independent, run it after the commit. Banshee
leaves that decision to you because splitting transactions can change results.

This check follows explicit transactions within one file. It tracks savepoints
and resets the lock state at transaction boundaries, including `AND CHAIN`.
It infers selected DDL locks from syntax. It cannot see implicit transactions
created by migration runners, locks taken inside functions, or actual wait times.
See PostgreSQL's [table lock modes](https://www.postgresql.org/docs/current/explicit-locking.html)
and [ALTER TABLE lock requirements](https://www.postgresql.org/docs/current/sql-altertable.html).

## Complete a query without a catalog

```sh
printf '%s\n' 'WITH p AS (SELECT 1 AS city_id, 2 AS patient_id) SELECT p. FROM p;' \
  | banshee complete --offset 58 -
```

The cursor is immediately after `p.`. Banshee derives the two output columns
`city_id` and `patient_id` from the common table expression. The CLI takes UTF-8
byte offsets. For an editor or persistent agent session, send
`textDocument/completion` to `banshee lsp` using the negotiated LSP position
encoding. [Session setup](/banshee/guides/editors/)

## Check the trade-offs on your own SQL

These are observations from the macOS arm64 releases of
[Banshee 0.2.10](https://github.com/octofhir/banshee/releases/tag/v0.2.10) and
[Postgres Language Server 0.28.2](https://github.com/supabase-community/postgres-language-server/releases/tag/0.28.2).
The diagnostic fields above and MG31 require a build from this checkout. The table
compares rule behavior on individual files under the default lint selections.

| SQL | Banshee | Postgres Language Server |
| --- | --- | --- |
| `ALTER TABLE users RENAME COLUMN name TO full_name;` | Flags the rename (MG07). | Silent by default. Enabling `renamingColumn` reports it. |
| `CREATE TABLE staging (id bigint, name text); ALTER TABLE staging DROP COLUMN name;` | Skips MG05 for a table created in the same file. Other warnings remain. | Flags the drop (`banDropColumn`). |
| `BEGIN; ALTER TABLE users DROP COLUMN photo; SELECT 1; COMMIT;` | Reports the drop and missing timeout. | Also flags statements running under the exclusive lock. |
| `SELECT u. FROM users AS u; ALTER TABLE users DROP COLUMN photo;` | Reports a syntax error and the later drop. | Reports both too. |

Save one row at a time as `migration.sql` in a clean directory. Run both
commands even if the first exits with a nonzero status.

```sh
banshee lint --format json migration.sql
postgres-language-server check --disable-db --reporter=json migration.sql
```

Compare diagnostic codes. The default exit policies differ for warnings.
To repeat the rename check with the rule enabled, add
`{"linter":{"rules":{"renamingColumn":"warn"}}}` to a new
`postgres-language-server.jsonc` and rerun the second command.

For the LSP example, open the CTE above and request completion after the dot
with database connections disabled (`db.disableConnection` in
[Postgres Language Server settings](https://pg-language-server.com/0.28.2/schema.json)).
Banshee returned both columns. Postgres Language Server skipped completion
without a connection. These checks do not measure performance or completion
against a live database.
