//! Findings for database writes that run outside their transaction.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::serde_path;

/// A Prisma or Drizzle write in the callback of an interactive transaction
/// that uses the client which opened the transaction. The write normally runs
/// on another connection, so a rollback does not undo it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WriteOutsideTransaction {
    /// The file that contains the write.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// The write as the code names it, such as `prisma.payment.create`.
    pub callee: String,
    /// The client that opened the transaction, such as `prisma`.
    pub outer_client: String,
    /// The callback parameter that holds the transaction client, such as `tx`.
    /// Absent when the parameter is a destructuring pattern, or when another
    /// binding hides its name at the write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transaction_client: Option<String>,
    /// 1-based line number of the call that opens the transaction.
    pub transaction_line: u32,
    /// 1-based line number of the write.
    pub line: u32,
    /// 0-based byte column offset of the write.
    pub col: u32,
}

impl WriteOutsideTransaction {
    /// The same write on the transaction client, such as `tx.payment.create`.
    /// `None` when the write cannot name that client.
    #[must_use]
    pub fn replacement(&self) -> Option<String> {
        let method = self.callee.strip_prefix(self.outer_client.as_str())?;
        Some(format!("{}{method}", self.transaction_client.as_deref()?))
    }

    /// One sentence for the formats that show a finding without its context.
    #[must_use]
    pub fn message(&self) -> String {
        let fact = format!(
            "`{}` runs outside the transaction from line {}",
            self.callee, self.transaction_line
        );
        match self.replacement() {
            Some(replacement) => format!("{fact}; use `{replacement}`"),
            None => format!("{fact}; call the write on the transaction client"),
        }
    }
}
