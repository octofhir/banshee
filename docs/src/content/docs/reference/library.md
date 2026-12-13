---
title: Library (crates)
description: Embed banshee's engine — the workspace crates and their stable surface.
---

The engine is split into focused crates. Select the ones your host needs.

| Crate | Purpose |
|-------|---------|
| `banshee_lexer` | Tokenizer |
| `banshee_parser` | Recovering parser → lossless CST |
| `banshee_syntax` | Syntax kinds, AST, `Parse`, byte and UTF-16 positions |
| `banshee_hir` | Name resolution, scopes, lint rules |
| `banshee_completion` | Completion engine and provider traits |
| `banshee_format` | Formatter (two engines) and edit diffing |
| `banshee_config` | `banshee.toml` schema (serde) |
| `banshee_schema` | Schema snapshot, `.banshee/` cache, live introspection |
| `banshee_lsp` | Language server |
| `banshee` | Facade crate and CLI |

```rust
let parse = banshee_parser::parse("SELECT id, name FROM users");
assert!(parse.errors().is_empty());

let formatted = banshee_format::format_sqlstyle("select id,name from users");
println!("{formatted}");
```

Use `banshee_format::try_format` or `banshee_format::pg_format::try_format`
to handle formatting errors. The helpers that return `String` return the
original SQL when formatting fails.

## Embedding the engine

Try the [embedded SQL console](https://github.com/octofhir/banshee/blob/main/examples/embedded/main.rs)
from a checkout with these commands.

```sh
cargo run --locked -p banshee-embedded --example embedded_server
cargo tree --locked -p banshee-embedded --edges normal,build,dev
```

The example shares a parsed document across JSONB completion, a custom
`LintRulePack` and formatting edits. A UTF-16 cursor after `fa` maps to the SQL
byte offset for completion. The host supplies the shape of
`clinical.patient.resource` and receives `family` as a suggestion. The preview
rule is an editor hint. The example never executes the query.

The example package is local to the workspace. Its five direct dependencies
are `banshee_parser`, `banshee_syntax`, `banshee_hir`, `banshee_completion` and
`banshee_format`. It needs no CLI, language server, database or async runtime.

banshee is built to be driven by other tools without a fork. `banshee_hir`
exposes a committed extension contract:

- `SchemaProvider` — supply schema (tables, columns, JSONB shape) from any
  source, e.g. a FHIR `StructureDefinition` instead of live introspection.
- `LintRulePack` — add domain-specific lint rules.
- `AnalysisOptions` / `BuiltinLintPack` — select built-in packs and inject
  external packs via `external_lint_packs`.
- `analyze_query_with_options` — the entry point that takes both.

`banshee_completion` likewise exposes its `SchemaProvider` / `FunctionProvider`
traits. These will not change incompatibly within a minor version.

## Lint a batch of migration files

For a server reviewing a set of files, prepare the lint rules and column
history once. This API is available in the current checkout.

```rust
let config = banshee_config::BansheeConfig::default();
let migrations = [
    "CREATE TABLE events (id INT);",
    "ALTER TABLE events ALTER COLUMN id TYPE BIGINT;",
];
let docs = migrations.map(|source| config.templater.parse(source));
let roots: Vec<_> = docs.iter().map(|(parse, _)| parse.syntax()).collect();
let columns = banshee_hir::collect_migration_columns(&roots);
let batch = config.lint.prepare(columns);

for (parse, source_map) in &docs {
    let report = batch.analyze(parse, None, source_map.as_ref());
    println!("{} diagnostics", report.diagnostics.len());
}
```

Keep the documents in execution order when collecting history. This lets MG06
recognize the earlier integer declaration. For unrelated queries pass
`banshee_hir::MigrationColumns::new()` instead. Workers can share a
`PreparedLint` by reference. Each call accepts its own optional schema
provider and reports diagnostics in the original source's byte offsets.
Rebuild the history when a migration changes.

## Map offsets in an editor or server

`banshee_syntax::SourceIndex` accepts a borrowed string or owns a `String`.
The parser-only facade re-exports it as `banshee::SourceIndex` with
`default-features = false`. It needs neither an LSP session nor a database.

```rust
let sql = "SELECT '😀' FROM users";
let index = banshee_syntax::SourceIndex::new(sql);
let byte = sql.find("FROM").unwrap();
let cursor = index.position(byte);
assert_eq!((cursor.line, cursor.scalar_column, cursor.utf16_column), (0, 11, 12));
assert_eq!(index.utf16_offset(0, 12), Some(byte));
```

Build one index per revision. Positions are zero-based. LF, CRLF and CR
each count as a line break. To display a CLI location, add one to the line
and scalar column. For LSP use the UTF-16 column directly. A split surrogate
pair or missing line returns `None` on reverse lookup. A column beyond
the line clamps to its end.

## Complete query-local columns

Use the full SQL document even when the projection is unfinished. For example,
put the cursor after ``p.`` in this query.

```sql
WITH people AS (
  SELECT u.id AS user_id, upper(u.name) AS display_name FROM app.users AS u
)
SELECT p. FROM people AS p;
```

The candidates are ``display_name`` and ``user_id``. A local CTE takes priority
over a catalog table named ``people``. You can still request physical columns
using ``FROM public.people AS p``. Names can also come from a subquery's
projection, an explicit column list or a data-changing CTE's ``RETURNING``.

Only visible relations supply unqualified columns. A non-recursive CTE can
reference earlier siblings. The engine skips unnamed computed expressions
and does not expand ``*`` in a local projection.

## Complete JSONB fields from a host schema

The standalone `banshee_completion` crate uses the parser without pulling in
the HIR linter. An editor or agent can provide its own field descriptions through
`banshee_completion::SchemaProvider::jsonb_schema`. No database connection
or LSP process is required.

```sql
SELECT p.resource->'name'->0->>'fa' FROM clinical.patient AS p;
```

With the cursor after `fa`, completion looks up `clinical.patient.resource`
and suggests `family` if the host describes it as a field of a `name` array
element. The equivalent path `p.resource #>> '{name,0,fa}'` uses the same
schema. Pass the full SQL document and the cursor's UTF-8 byte offset to
`CompletionRequest::new`. Use `.with_parse(&parse)` to reuse an existing tree
and `.with_schema_provider(&provider)` to supply the schema.

Qualify the column in joins. Banshee infers a table for a bare JSONB column
only when the current statement has a single relation. The alias and cursor
handling described here requires a build from the current checkout.
[See the tested Rust example](https://github.com/octofhir/banshee/blob/main/crates/banshee_completion/src/complete.rs).

### JSONB through a local projection

A direct column keeps its host-provided shape through a CTE, a derived
table or a DML `RETURNING` list, including renames. Put the cursor after
`fa` in this example.

```sql
WITH people AS (
  SELECT p.resource AS doc FROM clinical.patient AS p
)
SELECT q.doc->'name'->0->>'fa' FROM people AS q;
```

Completion looks up `clinical.patient.resource`. The returned
`CompletionData::JsonbPath` retains `resource` as its base column. The same
lookup works for `q.doc @? '$.name[*].fa'`. The engine skips shape inference
for ambiguous references, computed outputs, set operations and wildcard
projections. It stops after 32 relation lookups, including the catalog table.

### Complete extraction function keys

In `jsonb_extract_path` and `jsonb_extract_path_text`, each path segment
is a separate SQL string. With the cursor after `fa`, this query suggests
`family` using the same catalog shape as the operator form.

```sql
SELECT jsonb_extract_path_text(p.resource, 'name', '0', 'fa')
FROM clinical.patient AS p;
```

Use the item's `insert_text` when present. It doubles apostrophes for SQL
and leaves the surrounding quotes in place. Earlier keys must be ordinary
string literals. Dynamic keys and computed source values do not establish
a catalog path.

### JSONPath in operators and functions

The same provider can complete a path inside an ordinary SQL string. In both
queries, place the cursor after `fa` to request the `family` key.

```sql
SELECT p.id FROM clinical.patient AS p WHERE p.resource @? '$.name[*].fa';
SELECT jsonb_path_query(p.resource, '$.name[0].fa') FROM clinical.patient AS p;
```

The engine binds a direct column on the left of `@?` or `@@`, or in the first
argument of a built-in `jsonb_path_*` call. It follows member names, array
indices, `[*]`, `[last]` and a simple filter such as `$.name[*] ? (@.fa`.
For the first query, `CompletionData::JsonbPath` returns `resource` as the
base column and `["name", "*", "family"]` as the path.

Use the item's `insert_text` when present. For example, a key named
`event type` needs double quotes in JSONPath. More complex expressions,
including computed base values and recursive descent, may only receive
syntax suggestions. This completion is available in the current checkout.
[PostgreSQL JSON functions and operators](https://www.postgresql.org/docs/current/functions-json.html)

## Serialize completions in an embedded host

With the optional `serde` feature on `banshee_completion`, the host can
serialize `CompletionResult` directly. The default crate stays independent
of Serde, the CLI and LSP. This feature is available on the current branch.

```rust
let result = banshee_completion::complete(request);
let json = serde_json::to_string(&result)?;
```

The result contains `context`, `items` and `is_incomplete`, as in
[`banshee complete --format json`](/banshee/guides/offline-review/#complete-a-query-without-a-catalog).
The CLI adds `file` and `offset`. Context and item data use a `kind` field
with snake case values. Consumers should tolerate additional kinds and fields.

## Stability

Pre-1.0: the public API may change between minor versions. The intended surface
is what each crate re-exports from its `lib.rs`, plus the extension contract
above.
