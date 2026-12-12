//! LOCK syntax, projection and recovery checked against PostgreSQL's parser.
use banshee_parser::parse;
use banshee_syntax::ast::{AstNode, SourceFile, Stmt, TableLockMode, TableLockOptions};

#[test]
fn postgres_and_banshee_accept_each_table_lock_mode() {
    use TableLockMode::*;
    for (clause, mode) in [
        ("", AccessExclusive),
        ("IN ACCESS SHARE MODE", AccessShare),
        ("IN ROW SHARE MODE", RowShare),
        ("IN ROW EXCLUSIVE MODE", RowExclusive),
        ("IN SHARE UPDATE EXCLUSIVE MODE", ShareUpdateExclusive),
        ("IN SHARE MODE", Share),
        ("IN SHARE ROW EXCLUSIVE MODE", ShareRowExclusive),
        ("IN EXCLUSIVE MODE", Exclusive),
        ("in access /* reason */ exclusive mode", AccessExclusive),
    ] {
        for nowait in [false, true] {
            let tail = if nowait { "NOWAIT" } else { "" };
            let sql = format!(
                r#"LOCK TABLE ONLY warehouse.app."Events", queue *, ONLY (logs) {clause} {tail};"#
            );
            assert!(pg_parse::parse(&sql).is_ok(), "{sql}");
            let parsed = parse(&sql);
            assert!(parsed.errors().is_empty(), "{sql}: {:?}", parsed.errors());
            let root = SourceFile::cast(parsed.syntax()).unwrap();
            assert_eq!(root.syntax().text().to_string(), sql);
            let Stmt::Transaction(lock) = root.statements().next().unwrap() else {
                panic!("missing transaction-scoped lock in {sql}");
            };
            assert_eq!(
                lock.table_lock(),
                Some(TableLockOptions { mode, nowait }),
                "{sql}"
            );
            let first = lock.locked_tables().next().unwrap();
            assert_eq!(first.catalog().unwrap().text(), "warehouse");
            assert_eq!(first.schema().unwrap().text(), "app");
            let tables: Vec<_> = lock
                .locked_tables()
                .map(|name| name.name().unwrap().text().to_string())
                .collect();
            assert_eq!(tables, ["\"Events\"", "queue", "logs"]);
        }
    }
}

#[test]
fn lock_targets_can_be_unquoted_keywords_and_may_omit_table() {
    let sql = "BEGIN; LOCK type, value NOWAIT; COMMIT;";
    assert!(pg_parse::parse(sql).is_ok());
    let parsed = parse(sql);
    assert!(parsed.errors().is_empty(), "{:?}", parsed.errors());
    let root = SourceFile::cast(parsed.syntax()).unwrap();
    let locks: Vec<_> = root
        .statements()
        .filter_map(|statement| match statement {
            Stmt::Transaction(stmt) => stmt.table_lock(),
            _ => None,
        })
        .collect();
    assert_eq!(
        locks,
        [TableLockOptions {
            mode: TableLockMode::AccessExclusive,
            nowait: true
        }]
    );
}

#[test]
fn invalid_locks_recover_at_the_next_statement() {
    for sql in [
        "LOCK TABLE;",
        "LOCK TABLE ONLY t *;",
        "LOCK t IN EXCLUSIVE;",
        "LOCK t IN UPDATE EXCLUSIVE MODE;",
        "LOCK t IN ROW EXCLUSIVE MODE NOWAIT NOWAIT;",
        "LOCK t IN SHARE UPDATE EXCLUSIVE MODE NOWAIT extra;",
        "LOCK t, ;",
        "LOCK t NOWAIT IN SHARE MODE;",
    ] {
        assert!(pg_parse::parse(sql).is_err(), "PostgreSQL accepted {sql}");
        let parsed = parse(&format!("{sql} SELECT 1;"));
        assert!(!parsed.errors().is_empty(), "{sql}");
        let root = SourceFile::cast(parsed.syntax()).unwrap();
        assert!(
            matches!(root.statements().last(), Some(Stmt::Select(_))),
            "{sql}"
        );
    }
}
