---
title: Offline SQL review for coding agents
description: Get migration diagnostics and completion from local SQL files over the CLI or LSP.
sidebar:
  order: 8
---

A coding agent can check generated SQL before proposing a migration. Pass
`--offline` to prevent database connections, including in builds with live
introspection. A [matching local snapshot](/banshee/guides/schema-aware/#work-from-a-local-snapshot)
can supply schema information even after expiry. For reproducible results
without a schema, use a config without a database connection. These examples
use the current checkout.

## Review a proposed migration

```sh
printf '%s\n' 'select 1; CREATE INDEX idx ON users(id);' | banshee --offline lint --format json -
```

Read stdout one JSON object per line, including files with no findings. Each
object contains `file` and `diagnostics`. Use the following fields to review each finding.

| Field | How to use it |
| --- | --- |
| `code`, `severity`, `message`, `help` | Show the finding and optional guidance. Syntax errors can have a null code. |
| `line`, `col` | Display a one-based location. Columns count Unicode scalar values. |
| `byte_range` | Highlight the half-open UTF-8 span `[start, end)` in the original input. A null range means no source span. |
| `related` | Each entry has a `message` and a nullable `byte_range` in the same file. An empty array means no related information. |
| `fixable`, `fix` | If a fix exists, `fix.title` describes the first candidate and `fix.requires_unsafe_fixes` says whether it requires explicit opt-in. Otherwise `fix` is null. |

In this example, `CP01` proposes uppercasing `select`. `MG01` proposes adding
`CONCURRENTLY`, which changes how the index is built and cannot run inside a
transaction block. Run the two previews against the same directory to see how
the opt-in changes the proposed edits. Both leave files untouched.

```sh
banshee --offline fix --diff migrations/
banshee --offline fix --diff --unsafe-fixes migrations/
```

Keep the second preview for human review. A diagnostic span is **not an edit**.
Whole-file validation, parse errors and conflicting edits can prevent a candidate
from being applied. Re-run the linter after editing.

Use `banshee --offline lint --breaking --format json migrations/` to gate on errors and
still get advisory findings. Read the report even when the exit code is zero.
In both modes `1` means findings blocked the check and `2` means the tool failed.
[Migration policy](/banshee/guides/backward-compatible-migrations/)

## Check an unsaved buffer

Use a virtual filename for generated SQL or an editor buffer with pending
changes. Run from the project root to use its local schema cache.

```sh
printf '%s\n' 'select 1;' | banshee --offline lint --format json --stdin-filename app/draft.sql -
printf '%s\n' 'select 1;' | banshee --offline fix --stdin-filename app/draft.sql -
printf '%s' 'SELECT ' | banshee --offline complete --format json --offset 7 --stdin-filename app/draft.sql -
```

These commands look for `banshee.toml` starting in `app/`. The JSON reports
name `app/draft.sql`, even if the file does not exist. The second command
prints edited SQL without overwriting a saved copy.

## Review an index drop

```sql
DROP INDEX IF EXISTS idx_a, idx_b;
DROP INDEX IF EXISTS idx_c CASCADE;
```

[MG12](/banshee/rules/mg12/) flags the table lock in each statement without
offering a concurrent rewrite. PostgreSQL accepts only one index and no
`CASCADE` for [a concurrent drop](https://www.postgresql.org/docs/current/sql-dropindex.html).
Before accepting a suggested fix on a single index, check constraints,
partitioning and any transaction wrapper supplied by your migration runner.

[MG19](/banshee/rules/mg19/) flags `CREATE INDEX CONCURRENTLY` and
`DROP INDEX CONCURRENTLY` inside an explicit transaction. Its related
location points to the transaction start, including a chained transaction.

## Check the wait before a lock

A timeout set after the statement cannot limit its wait. In this example,
[MG27](/banshee/rules/mg27/) highlights the index build. The previous
transaction's local setting expired at commit.

```sql
BEGIN;
SET LOCAL lock_timeout = '5s';
ALTER TABLE users ADD COLUMN photo bytea;
COMMIT;
CREATE INDEX CONCURRENTLY users_name_idx ON users(name);
```

Choose a session timeout before a concurrent index build if needed. Leave
the build outside the transaction. The rule checks the first uncovered
`ALTER TABLE`, `CREATE INDEX` or waiting `ACCESS EXCLUSIVE` table lock in
file order. It follows `SET`, `SET LOCAL`, `RESET`, explicit transactions
and savepoints. Server defaults, dynamically
computed values and external transaction wrappers remain unknown.
[PostgreSQL SET](https://www.postgresql.org/docs/current/sql-set.html)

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

To show both statements in a review, highlight the warning's `byte_range`
on the `SELECT` and follow `related[0].byte_range` back to the `ALTER TABLE`.
The SARIF report exposes the same link in `relatedLocations` and counts
columns in Unicode code points.

This check follows explicit transactions within one file. It tracks savepoints
and resets the lock state at transaction boundaries, including `AND CHAIN`.
It infers selected DDL locks from syntax. It cannot see implicit transactions
created by migration runners, locks taken inside functions, or actual wait times.
See PostgreSQL's [table lock modes](https://www.postgresql.org/docs/current/explicit-locking.html)
and [ALTER TABLE lock requirements](https://www.postgresql.org/docs/current/sql-altertable.html).

### Explicit table locks

```sql
BEGIN;
LOCK TABLE users NOWAIT;
SELECT count(*) FROM logs;
COMMIT;
```

PostgreSQL defaults to `ACCESS EXCLUSIVE` when `LOCK TABLE` omits its mode.
In this example, `NOWAIT` prevents a wait to acquire the lock, so MG27 stays
silent. If the lock succeeds, the transaction holds it during the count.
MG31 highlights the `SELECT` and links back to `LOCK TABLE`. Choosing a
different mode such as `EXCLUSIVE` changes which operations can proceed.
Review the [PostgreSQL LOCK reference](https://www.postgresql.org/docs/current/sql-lock.html)
before changing the mode.

## Complete a query without a catalog

```sh
printf '%s\n' 'WITH p AS (SELECT 1 AS city_id, 2 AS patient_id) SELECT p. FROM p;' \
  | banshee --offline complete --format json --offset 58 -
```

The cursor is immediately after `p.`. Banshee derives the two output columns
`city_id` and `patient_id` from the common table expression. Read one JSON
object from stdout. The `file` and `offset` refer to the original input, even
when the templater rewrites placeholders. Offsets count UTF-8 bytes from zero.

- `context.kind` is `column_ref` and `context.table` is `p` here.
- `items` holds ranked suggestions. For display, use `label`, `kind` and
  optional `detail`. Use `insert_text` when present and `label` otherwise.
  For this query, `items[0].data.table` identifies the CTE.
- `is_incomplete` is true if the limit trimmed the list. Increase `--limit`
  or use `--limit 0` to request all matches.

An empty `items` array is a successful response. An invalid offset exits
with code `2` and writes an error to stderr.

For an editor or persistent agent session, send
`textDocument/completion` to `banshee --offline lsp` using the negotiated LSP position
encoding. [Session setup](/banshee/guides/editors/)
