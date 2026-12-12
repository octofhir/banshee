//! Migration lint time on a previously parsed script.
//! Run with `cargo bench -p banshee --bench lint`.

use banshee_hir::{
    AnalysisOptions, BuiltinLintPack, NullSchemaProvider, analyze_query_with_options,
};
use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use std::hint::black_box;

fn bench_index_migrations(c: &mut Criterion) {
    let mut group = c.benchmark_group("migration_index_pairs");
    let options = AnalysisOptions::new().with_builtin_lint_packs([BuiltinLintPack::Migration]);
    for count in [100usize, 500, 1000, 2000] {
        let pair = "CREATE INDEX idx ON t (a); DROP INDEX idx;\n";
        let sql = format!("BEGIN;\n{}COMMIT;", pair.repeat(count));
        let parsed = banshee_parser::parse(&sql);
        assert!(parsed.errors().is_empty());
        group.throughput(Throughput::Elements((2 * count + 2) as u64));
        group.bench_with_input(BenchmarkId::from_parameter(count), &parsed, |b, parsed| {
            b.iter(|| analyze_query_with_options(black_box(parsed), &NullSchemaProvider, &options))
        });
    }
    group.finish();
}

criterion_group!(benches, bench_index_migrations);
criterion_main!(benches);
