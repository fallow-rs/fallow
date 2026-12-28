//! Writes through the outer database client in a transaction callback.

use fallow_types::extract::{ModuleInfo, OuterClientWriteFact, SemanticFact};

use crate::tests::{parse_at_path, parse_ts};

fn writes(info: &ModuleInfo) -> Vec<&OuterClientWriteFact> {
    info.semantic_facts
        .iter()
        .filter_map(|fact| match fact {
            SemanticFact::OuterClientWrite(write) => Some(&**write),
            _ => None,
        })
        .collect()
}

fn callees(source: &str) -> Vec<String> {
    writes(&parse_ts(source))
        .into_iter()
        .map(|write| write.callee.clone())
        .collect()
}

#[test]
fn reports_each_supported_write_shape() {
    for (source, expected) in [
        (
            "prisma.$transaction(async (tx) => { await prisma.payment.create({}); });",
            "prisma.payment.create",
        ),
        (
            "prisma.$transaction(async (tx) => { await prisma.$executeRaw`DELETE FROM a`; });",
            "prisma.$executeRaw",
        ),
        (
            "prisma.$transaction(async function (tx) { await prisma.$executeRawUnsafe('x'); });",
            "prisma.$executeRawUnsafe",
        ),
        (
            "class A { run() { return this.db.$transaction(async (tx) => { \
             await this.db.user.deleteMany(); }); } }",
            "this.db.user.deleteMany",
        ),
        (
            "class A { #db; run() { return this.#db.$transaction(async (tx) => { \
             await this.#db.user.upsert({}); }); } }",
            "this.#db.user.upsert",
        ),
        (
            "db.transaction(async (tx) => { await db.insert(users).values(row); });",
            "db.insert",
        ),
        (
            "db.transaction(async (tx) => { await db.update(users).set(row).where(id); });",
            "db.update",
        ),
        (
            "db.transaction(async (tx) => { if (stale) { await db.delete(users).where(id); } });",
            "db.delete",
        ),
        // The callback parameter can have any name.
        (
            "db.transaction(async (trx) => { await db.insert(users).values(row); });",
            "db.insert",
        ),
        // A builder runs through `return`, `Promise.all` and `.execute()` too.
        (
            "db.transaction(async (tx) => { return db.insert(users).values(row).returning(); });",
            "db.insert",
        ),
        (
            "db.transaction(async (tx) => db.delete(users).where(id));",
            "db.delete",
        ),
        (
            "db.transaction(async (tx) => { \
             await Promise.all([tx.delete(a).where(id), db.update(b).set(row)]); });",
            "db.update",
        ),
        (
            "db.transaction(async (tx) => { void db.insert(users).values(row).execute(); });",
            "db.insert",
        ),
        // An awaited builder is its own statement, not a part of the outer one.
        (
            "db.transaction(async (tx) => { await tx.insert(a).values(\
             await db.insert(b).values(row)); });",
            "db.insert",
        ),
    ] {
        assert_eq!(callees(source), [expected], "{source}");
    }
}

#[test]
fn names_the_clients_and_the_transaction() {
    let source =
        "await prisma.$transaction(async (trx) => {\n  await prisma.payment.create({});\n});";
    let info = parse_ts(source);
    let [write] = writes(&info)[..] else {
        panic!("one write expected");
    };
    assert_eq!(write.outer_client, "prisma");
    assert_eq!(write.transaction_client.as_deref(), Some("trx"));
    assert!(source[write.span_start as usize..].starts_with("prisma.payment"));
    assert!(source[write.transaction_start as usize..].starts_with("prisma.$transaction"));

    let destructured =
        parse_ts("prisma.$transaction(async ({ order }) => { await prisma.payment.create({}); });");
    assert_eq!(writes(&destructured)[0].transaction_client, None);

    let hidden = parse_ts(
        "prisma.$transaction(async (tx) => { for (const tx of rows) { \
         await prisma.payment.create({ data: tx }); } });",
    );
    assert_eq!(writes(&hidden)[0].transaction_client, None);
}

#[test]
fn keeps_offsets_of_a_component_script() {
    let source = "<template><p /></template>\n<script setup lang=\"ts\">\n\
                  db.transaction(async (tx) => { await db.insert(a).values(b); });\n</script>";
    let info = parse_at_path("Form.vue", source);
    let [write] = writes(&info)[..] else {
        panic!("one write expected");
    };
    assert!(source[write.span_start as usize..].starts_with("db.insert(a)"));
    assert!(source[write.transaction_start as usize..].starts_with("db.transaction("));
}

/// Each source has the shape of a write through the outer client, with one
/// difference that makes the outer client correct or the target unknown.
#[test]
fn stays_silent_when_the_outer_client_can_be_correct() {
    for (reason, source) in [
        (
            "the write uses the transaction client",
            "prisma.$transaction(async (tx) => { await tx.payment.create({}); });",
        ),
        (
            "the parameter shadows the outer client",
            "prisma.$transaction(async (prisma) => { await prisma.payment.create({}); });",
        ),
        (
            "a local binding shadows the outer client",
            "prisma.$transaction(async (tx) => { const prisma = tx; await prisma.a.create({}); });",
        ),
        (
            "the write uses another client",
            "prisma.$transaction(async (tx) => { await audit.payment.create({}); });",
        ),
        (
            "the callback has no parameter",
            "prisma.$transaction(async () => { await prisma.payment.create({}); });",
        ),
        (
            "the transaction is an array of queries",
            "prisma.$transaction([prisma.payment.create({})]);",
        ),
        (
            "the call is a read",
            "prisma.$transaction(async (tx) => { await prisma.payment.findMany(); });",
        ),
        (
            "a synchronous driver has one connection",
            "db.transaction((tx) => { db.insert(users).values(row).run(); });",
        ),
        (
            "the outer client is a transaction client",
            "db.transaction(async (a) => { await a.transaction(async (b) => { \
             await a.insert(users).values(row); }); });",
        ),
        (
            "the client of a savepoint is a transaction client",
            "db.transaction(async (a) => { await a.transaction(async (b) => { \
             await b.transaction(async (c) => { await b.insert(users).values(row); }); }); });",
        ),
        (
            "the name of the outer client says that it is a transaction client",
            "function f(tx) { return tx.transaction(async (inner) => { \
             await tx.insert(users).values(row); }); }",
        ),
        (
            "a nested function can run after the transaction",
            "db.transaction(async (tx) => { after(() => db.insert(users).values(row)); });",
        ),
        (
            "a write in a catch clause records the failure",
            "db.transaction(async (tx) => { try { await run(tx); } catch { \
             await db.insert(failures).values(row); } });",
        ),
        (
            "a write before a throw records the failure",
            "db.transaction(async (tx) => { if (bad) { await db.insert(failures).values(row); \
             throw new Error('bad'); } });",
        ),
        (
            "the write receives the transaction client",
            "prisma.$transaction(async (tx) => { await prisma.payment.create({ data, tx }); });",
        ),
        (
            "the transaction client runs the builder",
            "db.transaction(async (tx) => { \
             await tx.with(tx.$with('a').as(db.insert(users).values(row))).select(); });",
        ),
        (
            "the code reads the text of the statement and does not run it",
            "db.transaction(async (tx) => { return db.update(users).set(row).toSQL(); });",
        ),
        (
            "the transaction client can run a stored builder",
            "db.transaction(async (tx) => { const added = db.insert(users).values(row); \
             await tx.with(tx.$with('a').as(added)).select(); });",
        ),
        (
            "another object has a method with the same name",
            "store.transaction(async (tx) => { await store.update({ a: 1 }).set(b); await store.delete(key); });",
        ),
    ] {
        assert_eq!(callees(source), Vec::<String>::new(), "{reason}: {source}");
    }
}
