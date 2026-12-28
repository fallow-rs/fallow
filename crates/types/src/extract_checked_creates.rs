//! Create calls that depend on a read of the same table, for the
//! `missing-unique-constraint` rule.

/// The ORM of a database call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub enum OrmClient {
    /// The Prisma client.
    Prisma,
    /// A Drizzle query builder.
    Drizzle,
}

/// One create call that runs only when a read of the same table found no row
/// with the same values.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct CheckedCreate {
    /// The ORM of both calls.
    pub client: OrmClient,
    /// The model property of the Prisma client, or the variable of the
    /// Drizzle table.
    pub model: String,
    /// The fields that the read compares and the create writes, in the order
    /// of the read.
    pub fields: Vec<String>,
    /// The fields that the read compares with `null`, as in
    /// `deletedAt: null`.
    pub null_fields: Vec<String>,
    /// The other fields that the create writes.
    pub other_fields: Vec<WrittenField>,
    /// 1-based line of the create call.
    pub line: u32,
    /// 0-based byte column of the create call.
    pub col: u32,
    /// 1-based line of the read.
    pub check_line: u32,
}

/// One field in the data of a create.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct WrittenField {
    /// The name of the field in the code.
    pub name: String,
    /// Whether a repeat of the same request writes an equal value again, as
    /// for `email: input.email`. `false` for `id: createId()`, and for
    /// `null`, because a unique constraint does not compare it.
    pub is_repeated: bool,
}
