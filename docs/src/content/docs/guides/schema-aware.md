---
title: Schema-aware features
description: Live Postgres introspection drives completion and reference checks.
sidebar:
  order: 4
---

With `[database]` configured and a `db`-feature build, banshee introspects
`information_schema` and `pg_catalog` for tables, columns, primary keys and
function signatures. It also samples JSONB columns to infer their shape. The
result is cached at `.banshee/schema-cache.json` until its TTL expires or the
configured connection or schema changes.

The cached schema drives:

- column / table completion,
- JSONB key completion (`resource->'…'`),
- function completion and editor signature help for overloads,
- `RF01` / `RF02` reference checks and "did you mean?" suggestions,
- `AM04`'s `SELECT *` expansion.

## Work from a local snapshot

```sh
banshee --offline lint --format json query.sql
banshee --offline lsp
```

The global `--offline` flag prevents live introspection even with a `db`
build. The CLI and language server read the local snapshot only if its
fingerprint matches the configured connection and schema. They accept an
expired snapshot, so reference checks can lag behind database changes.
Without a matching snapshot, schema-dependent checks and suggestions are
unavailable. The plain JSON cache also works in builds without the `db`
feature.

`--offline` controls database access. Commands such as `fix` and
`schema clear` can still change local files. Use `fix --diff` for a preview.

## Refresh the cache

Run `banshee schema refresh` after changing functions to update the cache.
Signature help selects an overload using argument counts and names. It
displays default expressions when the connected role has access to them.
