//! Creates that check for an existing row that no unique constraint enforces.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::serde_path;

/// A create that runs only when a read finds no row with the same values,
/// while no unique constraint covers the compared fields. Two runs at the
/// same time can both find no row and both create it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MissingUniqueConstraint {
    /// File with the create call.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// 1-based line of the create call.
    pub line: u32,
    /// 0-based byte column of the create call.
    pub col: u32,
    /// 1-based line of the read that looks for the row.
    pub check_line: u32,
    /// Name of the model in the schema: the Prisma model, or the variable of
    /// the Drizzle table.
    pub model: String,
    /// Name of the table in the database.
    pub table: String,
    /// The fields that the read compares and the create writes, by their name
    /// in the code.
    pub fields: Vec<String>,
    /// The fields that the read compares with `null`, for example `deletedAt`.
    /// A unique constraint does not compare `NULL`, so only a partial unique
    /// index covers this condition.
    pub null_fields: Vec<String>,
    /// Schema file that declares the model.
    #[serde(serialize_with = "serde_path::serialize")]
    pub schema_path: PathBuf,
    /// 1-based line of the model in `schema_path`.
    pub schema_line: u32,
}

impl MissingUniqueConstraint {
    /// The message of the finding. It names the model, the compared fields and
    /// the result of two runs at the same time.
    #[must_use]
    pub fn message(&self) -> String {
        let noun = if self.fields.len() == 1 {
            "this field"
        } else {
            "these fields"
        };
        let condition = if self.null_fields.is_empty() {
            String::new()
        } else {
            format!(" where {} is null", self.null_fields.join(", "))
        };
        format!(
            "{} is created after a check on {}{condition}, but no unique constraint covers {noun}, so parallel requests can create duplicates",
            self.model,
            self.fields.join(", ")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(fields: &[&str], null_fields: &[&str]) -> MissingUniqueConstraint {
        MissingUniqueConstraint {
            path: PathBuf::from("src/subscribe.ts"),
            line: 8,
            col: 9,
            check_line: 4,
            model: "Subscription".to_owned(),
            table: "subscriptions".to_owned(),
            fields: fields.iter().map(|field| (*field).to_owned()).collect(),
            null_fields: null_fields
                .iter()
                .map(|field| (*field).to_owned())
                .collect(),
            schema_path: PathBuf::from("prisma/schema.prisma"),
            schema_line: 12,
        }
    }

    #[test]
    fn message_names_the_model_and_the_fields() {
        assert_eq!(
            finding(&["userId", "planId"], &[]).message(),
            "Subscription is created after a check on userId, planId, but no unique constraint covers these fields, so parallel requests can create duplicates"
        );
        assert_eq!(
            finding(&["email"], &["deletedAt"]).message(),
            "Subscription is created after a check on email where deletedAt is null, but no unique constraint covers this field, so parallel requests can create duplicates"
        );
    }
}
