//! Completion latency with a pre-parsed document. Run the cursor-position
//! cases with `cargo bench -p banshee --bench complete -- complete_cached_document`.

use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use text_size::TextSize;

fn bench_completion(c: &mut Criterion) {
    let sql = "SELECT id, name FROM users WHERE ";
    let parse = banshee_parser::parse(sql);

    let offset_select = TextSize::new("SELECT ".len() as u32);
    let offset_from = TextSize::new("SELECT id, name FROM ".len() as u32);
    let offset_where = TextSize::new(sql.len() as u32);

    c.bench_function("complete_select_list", |b| {
        b.iter(|| {
            let request = banshee_completion::CompletionRequest::new(black_box(sql), offset_select)
                .with_parse(&parse);
            let _ = banshee_completion::complete(request);
        })
    });

    c.bench_function("complete_from", |b| {
        b.iter(|| {
            let request = banshee_completion::CompletionRequest::new(black_box(sql), offset_from)
                .with_parse(&parse);
            let _ = banshee_completion::complete(request);
        })
    });

    c.bench_function("complete_where", |b| {
        b.iter(|| {
            let request = banshee_completion::CompletionRequest::new(black_box(sql), offset_where)
                .with_parse(&parse);
            let _ = banshee_completion::complete(request);
        })
    });
}

/// Isolate completion on a previously parsed document. Each query should
/// resolve to the same local output regardless of where it appears.
fn bench_cached_document(c: &mut Criterion) {
    let mut group = c.benchmark_group("complete_cached_document");
    let unrelated = "SELECT t.id, t.memo FROM timeline t WHERE t.status = 'done';\n";
    let query = "WITH q AS (SELECT id AS event_id FROM events) SELECT q. FROM q;";
    for (name, before, after) in [
        ("single", 0, 0),
        ("start", 0, 1000),
        ("middle", 500, 500),
        ("end", 1000, 0),
    ] {
        let sql = format!(
            "{}{query}{}",
            unrelated.repeat(before),
            unrelated.repeat(after)
        );
        let offset =
            TextSize::new((unrelated.len() * before + query.find(" FROM q").unwrap()) as u32);
        let parse = banshee_parser::parse(&sql);
        let request = || {
            banshee_completion::CompletionRequest::new(black_box(&sql), black_box(offset))
                .with_parse(black_box(&parse))
        };
        assert_eq!(
            banshee_completion::complete(request()).items[0].label,
            "event_id"
        );
        group.bench_function(name, |b| b.iter(|| banshee_completion::complete(request())));
    }
    group.finish();
}

criterion_group!(benches, bench_completion, bench_cached_document);
criterion_main!(benches);
