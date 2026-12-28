use std::path::Path;

use fallow_types::discover::FileId;
use fallow_types::extract::{CheckedCreate, FlagPatterns, OrmClient};
use fallow_types::shared_state::ExtractionMode;

use crate::ParseNeeds;

fn creates(source: &str) -> Vec<CheckedCreate> {
    crate::module_parse::parse_source_without_bom(
        FileId(0),
        Path::new("src/create.ts"),
        source,
        0,
        false,
        &crate::module_parse::ExtractionOptions {
            flag_patterns: &FlagPatterns::default(),
            mode: ExtractionMode::Standard,
            needs: ParseNeeds::empty().with(ParseNeeds::CHECKED_CREATES),
            observer: None,
        },
    )
    .checked_creates
    .map_or_else(Vec::new, Vec::from)
}

/// The compared fields of each create in a function with this body.
fn fields(body: &str) -> Vec<Vec<String>> {
    creates(&format!(
        "export async function run(db, tx, input, email, teamId) {{\n{body}\n}}\n"
    ))
    .into_iter()
    .map(|create| create.fields)
    .collect()
}

#[test]
fn a_prisma_check_gives_its_fields_and_lines() {
    let found = creates(
        "export async function invite(prisma, email, teamId) {
  const existing = await prisma.invite.findFirst({
    where: { email, teamId, revokedAt: null },
  });
  if (existing) throw new Error('exists');
  return prisma.invite.create({
    data: { id: createId(), email, teamId, role: 'member', note: null },
  });
}
",
    );
    assert_eq!(found.len(), 1, "{found:?}");
    let create = &found[0];
    assert_eq!(create.client, OrmClient::Prisma);
    assert_eq!(create.model, "invite");
    assert_eq!(create.fields, ["email", "teamId"]);
    assert_eq!(create.null_fields, ["revokedAt"]);
    assert_eq!((create.check_line, create.line, create.col), (2, 6, 9));
    let others: Vec<(&str, bool)> = create
        .other_fields
        .iter()
        .map(|field| (field.name.as_str(), field.is_repeated))
        .collect();
    assert_eq!(others, [("id", false), ("role", true), ("note", false)]);
}

#[test]
fn each_guard_on_the_read_is_followed() {
    let create = "await db.invite.create({ data: { email } });";
    let read = "const found = await db.invite.findFirst({ where: { email } });";
    let bodies = [
        format!("{read} if (!found) {{ {create} }}"),
        format!("{read} if (found === null) {{ {create} }}"),
        format!("{read} if (found) {{ return found; }} else {{ {create} }}"),
        format!("{read} if (found?.id) return; {create}"),
        format!("{read} return found ?? db.invite.create({{ data: {{ email }} }});"),
        format!("{read} return found ? found : db.invite.create({{ data: {{ email }} }});"),
        format!("if (await db.invite.count({{ where: {{ email }} }}) > 0) return; {create}"),
        format!(
            "const rows = await db.invite.findMany({{ where: {{ email }} }}); if (rows.length === 0) {create}"
        ),
        format!(
            "const rows = await db.invite.findMany({{ where: {{ email }} }}); if (!rows[0]) {create}"
        ),
        format!(
            "const [found] = await Promise.all([db.invite.findFirst({{ where: {{ email }} }}), other()]); if (!found) {create}"
        ),
    ];
    for body in bodies {
        assert_eq!(fields(&body), [["email"]], "{body}");
    }
}

#[test]
fn a_drizzle_check_is_read_from_both_query_forms() {
    let insert = "await db.insert(invites).values({ email: input.email, teamId });";
    let bodies = [
        format!(
            "const [found] = await db.select().from(invites).where(and(eq(invites.email, input.email), eq(invites.teamId, teamId))).limit(1); if (!found) {{ {insert} }}"
        ),
        format!(
            "const found = await db.query.invites.findFirst({{ where: (row, {{ and, eq }}) => and(eq(row.email, input.email), eq(row.teamId, teamId)) }}); if (found) return; {insert}"
        ),
    ];
    for body in bodies {
        assert_eq!(fields(&body), [["email", "teamId"]], "{body}");
    }

    let insert = "await db.insert(invites).values({ email });";
    let read = "from(invites).where(eq(invites.email, email))";
    let bodies = [
        format!("const [found] = await db.selectDistinct().{read}; if (!found) {insert}"),
        format!("const found = db.select().{read}.get(); if (!found) {insert}"),
        format!(
            "const found = await db.select().{read}.then((rows) => rows[0] ?? null); if (!found) {insert}"
        ),
        format!(
            "const [row] = await db.select({{ total: count() }}).{read}; if (row.total === 0) {insert}"
        ),
    ];
    for body in bodies {
        assert_eq!(fields(&body), [["email"]], "{body}");
    }
}

/// A project can put the transaction or the lock at the top of the module.
#[test]
fn a_lock_around_a_function_at_the_top_of_a_module_is_seen() {
    let body = "async (tx) => { const found = await tx.user.findFirst({ where: { email } }); if (found) return found; return tx.user.create({ data: { email } }); }";
    let count = |source: &str| creates(source).len();
    assert_eq!(
        count(&format!("export const run = db.$transaction({body});")),
        1
    );
    assert_eq!(
        count(&format!(
            "export const run = db.$transaction({body}, {{ isolationLevel: 'Serializable' }});"
        )),
        0
    );
}

#[test]
fn a_create_that_is_not_a_uniqueness_check_gives_no_fact() {
    let create = "await db.invite.create({ data: { email } });";
    let bodies = [
        // No guard, or a guard on the wrong outcome.
        format!("const found = await db.invite.findFirst({{ where: {{ email }} }}); {create}"),
        format!("const found = await db.invite.findFirst({{ where: {{ email }} }}); if (found) {{ {create} }}"),
        // Another table, or another value.
        format!("const found = await db.user.findFirst({{ where: {{ email }} }}); if (!found) {create}"),
        format!("const found = await db.invite.findFirst({{ where: {{ email: input.old }} }}); if (!found) {create}"),
        // A range, a choice, or no compared value.
        format!("const found = await db.invite.findFirst({{ where: {{ email, at: {{ gt: 1 }} }} }}); if (!found) {create}"),
        format!("const found = await db.invite.findFirst({{ where: {{ OR: [{{ email }}] }} }}); if (!found) {create}"),
        format!("const found = await db.invite.findFirst({{ where: {{ usedAt: null }} }}); if (!found) {create}"),
        // The read expects more than one row.
        format!("const found = await db.invite.findFirst({{ where: {{ email }}, orderBy: {{ at: 'desc' }} }}); if (!found) {create}"),
        // One read for many creates.
        format!("const found = await db.invite.findFirst({{ where: {{ email }} }}); if (!found) {{ for (const row of input) {{ {create} }} }}"),
        // The guard does not tell that no row exists.
        format!("const found = db.invite.findFirst({{ where: {{ email }} }}); if (!found) {create}"),
        format!("const found = await db.invite.findMany({{ where: {{ email }} }}); if (!found) {create}"),
        format!("const found = await db.invite.findFirst({{ where: {{ email }} }}).then((row) => !row); if (!found) {create}"),
        format!("const found = await db.invite.findFirst({{ where: {{ email }} }}); return async (found) => {{ if (!found) {create} }};"),
        "const [row] = await db.select({ total: count() }).from(invites).where(eq(invites.email, email)); if (!row) await db.insert(invites).values({ email });".to_owned(),
        // Another mechanism prevents the duplicate.
        format!("await mutex.runExclusive(async () => {{ const found = await db.invite.findFirst({{ where: {{ email }} }}); if (!found) {create} }});"),
        format!("await withLock(email, async () => {{ const found = await db.invite.findFirst({{ where: {{ email }} }}); if (!found) {create} }});"),
        "const [found] = await db.select().from(invites).where(eq(invites.email, email)); if (!found) await db.insert(invites).values({ email }).onConflictDoNothing();".to_owned(),
        "const [found] = await tx.select().from(invites).where(eq(invites.email, email)).for('update'); if (!found) await tx.insert(invites).values({ email });".to_owned(),
    ];
    for body in bodies {
        assert!(fields(&body).is_empty(), "{body}");
    }
}
